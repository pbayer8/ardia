# Git, Worktrees, PRs, and Review Loop

## Opt-In Local Guards

`scripts/agent/guard-git` (shared-checkout and push guard), `scripts/agent/guard-kill` (pattern-kill guard), and the `.git/hooks/pre-push` hook that runs `guard-git --pre-push` are **off by default**, so contributors can push freely and let CI run the checks. They exist for maintainers running many agents on one Mac.

- **Turn on** for one clone (all its worktrees): `scripts/agent/guard-launch --enable` (sets `git config ardia.agentGuards true` and installs the pre-push hook). For every clone: `git config --global ardia.agentGuards true`. `ARDIA_AGENT_GUARDS=1` turns them on for one session; `ARDIA_AGENT_GUARDS=0` never turns off an opted-in config.
- **Turn off**: `scripts/agent/guard-launch --disable` (unsets this clone's `ardia.agentGuards` and removes the pre-push hook only if the guard wrote it).
- **Agent hooks**: the repo registers no Claude Code hooks. To run the guards before an agent's shell commands, add a `PreToolUse` `Bash` hook running `"$CLAUDE_PROJECT_DIR"/scripts/agent/guard-launch guard-git` (and `guard-kill`) to `.claude/settings.local.json` or `~/.claude/settings.json`, or the equivalent in your harness. The guards still do nothing until the clone opts in.
- `guard-git --change-base` (used by `scripts/gpui-checks.sh` to measure a stacked branch) answers whether or not the guards are on.
- An older worktree whose checkout predates the opt-in may still run its own `guard-launch --install` (from `scripts/agent/worktree-setup`) and write the pre-push hook again. That hook runs `origin/main`'s `guard-git`, which does nothing while the guards are off, so pushes through it pass once `origin/main` is fetched.

## Worktrees and Dependencies

- **Use a git worktree** for isolated feature or PR work so you can branch, reset, and stash freely without colliding with other sessions. In the shared root checkout, the opt-in `scripts/agent/guard-git` blocks `checkout`, `switch`, `restore`, `stash`, `reset --hard`, and `clean` (undo your own hunks by editing instead).
- **Set up `node_modules` with `scripts/agent/worktree-setup <dir>`**, never `cp -Rc` (cloning `node_modules` writes ~93k inodes and spikes `fseventsd`). The script links workspace dependencies from a shared read-only cache under `~/ardia-scratch/deps.noindex/` in ~0.1 s and gives `apps/phone` its own real install so Xcode/CocoaPods resolve real paths.
- **Running JS commands in linked worktrees**: `pnpm <script>` triggers `verifyDepsBeforeRun` (blocked in linked worktrees by `.pnpmfile.cjs`). Read the underlying command from `package.json` and run it directly (`node --test ...`, `node_modules/.bin/tsrs -p .`). To change dependencies or patches, run `worktree-setup --undo`, run `scripts/agent/locked pod -- pnpm install`, then `--replace`.
- **Never `git reset --hard` over uncommitted edits**: commit (WIP) or stash with a tag first; always commit and push as separate commands, and check `git status` after a hook refusal.

## Staging, Committing, and Pushing

- **Stage only your own hunks**: never commit another agent's edits. Never use `git apply --unidiff-zero` (it misplaces hunks). In a shared checkout, never run `git commit -m ... -- <paths>` (it takes the whole working-tree file) — verify `git diff --cached --stat` lists only your files and run a bare `git commit -m ...`. For a file shared with uncommitted edits, stage a blob via `git hash-object -w` + `git update-index --cacheinfo 100644,<blob>,<path>`.
- **No attribution lines**: commit messages and PR descriptions carry no `Co-Authored-By: Claude...`, `Generated with ...`, or session-link lines.
- **Never truncate `git push`**: run `git push` bare (or `2>&1 | tee <log>`), never piped through `tail` or `head` — truncation hides the push guard's `Blocked: ...` reason. A bare `! [remote rejected] ... (failed)` is usually transient GitHub / rate-limit noise; re-push once.
- **Push guard (`scripts/agent/guard-git`, opt-in; CI runs the same checks on every PR)**:
  - Blocks Rust pushes until `scripts/gpui-checks.sh --touched fmt lint clippy test` has passed for the exact Rust diff against the merge base with `origin/main` (or CI's `Agent check` via `scripts/agent/run --ci`).
  - Blocks stale generated copies (`GENERATED_COPIES` in `guard-git`: meadow shaders, phone shared bundles).
  - Blocks house-convention violations (`node apps/browser/src/conventions.test.mjs --report --commit <sha> --only <files>`). Run `node apps/browser/src/conventions.test.mjs` before pushing.
- **Per-agent `CARGO_TARGET_DIR`**: put it inside the checkout's git-ignored `target/<name>` (never a sibling like `target-<name>/` that CI snapshot uploads could include).
- **Stacked PRs**:
  - Run `git config branch.<branch>.ardiaBase <base-branch>` so the push guard measures against the base branch rather than `origin/main`.
  - When the base PR squash-merges, retarget first (`gh pr edit <n> --base main`) *before* force-pushing the rebase. Pushing while the PR still targets a merged base starts no `pull_request` workflows (if it happens, `gh pr close` + `gh pr reopen` recovers without an empty commit).

## Build Slots, Locks, and Background Jobs

- **Use `scripts/agent/run`** (`--check` before push, `--ci` to offload) for every cargo build, test, clippy, and app build: each Mac provides two half-core build slots and a quarter-core check slot (`scripts/agent/locked cargo --who`), automatically offloading to CI if no slot opens within 60 s, the Mac is on battery, or free disk is under 30 GB.
- **Never wait open-ended**:
  - Bound waits under the shell timeout with `scripts/agent/await --pid <pid> -- <test>` instead of `until ...; do sleep; done`.
  - Bound commands that spawn helpers (`cargo test`, `swift test`, `xcodebuild test`) with `scripts/agent/deadline --timeout <s> -- <cmd>`.
  - Run detached on remote builders (`nohup ... > log 2>&1 < /dev/null &`) so SSH disconnect never orphans `lockf`.
  - Stop a seemingly dead background job by task ID before starting a replacement — it may just be queued on a lock and will later edit the tree underneath you. Never put tree edits (`patch`, `cp`, `sed`) inside a job queued behind a lock.
  - Record and kill only your own PIDs (the opt-in `scripts/agent/guard-kill` blocks `pkill` by pattern).

## Issues, Vouching, PR Media, and Landing

- **Issues first**: every PR must close an issue (`Closes #N` in the PR body); check assignee and linked PRs before claiming (`gh issue edit <n> --add-assignee @me`, or `/take` and `/drop` for external contributors).
- **Outside PR rules**: team (`.github/TEAM.td`), vouched (`.github/VOUCHED.td`), and collaborators may send features; everyone else sends bug fixes (one problem per PR, closing a `bug` issue, max 3 open). `.github/vouch/vouch.cjs` labels PRs (`vouch:trusted|unvouched|denounced`, `ready|incomplete`); `/recheck` re-runs it. Outside PRs labelled `incomplete`, `needs-rebase`, or `vouch:unvouched` go stale after 7 quiet days and close after 7 more (`keep-open` holds one).
- **Visual proof is enforced**: a PR that changes UI files (`crates/ardia-ui/src`, `crates/ardia-theme/src`, `apps/browser/src/components`, `apps/phone` app source, `apps/site/src`; tests excluded) fails the Land gate until its description embeds or links a video or before and after screenshots. A maintainer adds `visual-proof-waived` for a change nothing on screen shows. The exact rules are in [Landing](landing.md#visual-proof).
- **Uploading before/after images and videos to PRs from CLI**: attach them with gh 2.106+ (`gh pr create|edit|comment --attach <path>`, up to 50 files per command). Reference each file in the body as `![label](./file.png)`; gh uploads it to `github.com/user-attachments` and rewrites the reference, and the Land gate's visual-proof check accepts those URLs. A video only plays inline when its `./clip.mp4` reference sits alone on its own line, with a bold label above it; inside a sentence, a list or a table it renders as a bare link. To add media to an existing PR, save its current body first (`gh pr view <n> --json body -q .body > body.md`), add the new references, and pass the file back with `--body-file body.md`, so earlier attachments survive. Visual proof belongs in the PR body: the Land gate reads only the description, so media attached to a comment (`gh pr comment --attach`) doesn't count as proof. Never push `media/*` branches or link `raw.githubusercontent.com` media: those branches pile up on origin and their images break once they are deleted. On a machine whose gh lacks `--attach`, hand the files to someone who can attach them.
- **GitHub API budget & landing**: all agents on a machine share one 5,000 REST calls/hour token (when exhausted, `gh auth status` misleadingly reports an invalid token — check `gh api rate_limit` first). Never poll GitHub in tight loops:
  - Read PR state from the `pr-board` branch via `scripts/agent/land --watch <pr> --deadline 3600` (uses zero API quota) or `scripts/agent/ci-status --run <id> --wait` for one run.
  - Label a PR `land` (`scripts/agent/land <pr>`) only when it is truly ready (CI green, every bot/human review thread resolved, review rounds complete, real-input proof done).
  - Auto-merge stays off: once the Land gate is green (Greptile reviewed, conflict-free, no `hold` label), merge by hand with `gh pr merge <pr> --squash`. Never use `gh pr merge --auto` on a clean PR (it merges immediately, bypassing holds).

## Every Bug Gets Three Questions

For every bug fix, answer in the PR description (and ask reviewers the same):
1. Why did it happen?
2. Why did no test, check, or review catch it?
3. Where else does the same kind of bug sit? Search for siblings and reproduce each. Fix a sibling in this PR only when it shares the fixed code path; file every other one as its own issue and PR, so the fix under review stays the size of its bug.

## Second-Opinion Reviews (Optional, Risky Logic Only)

A second-opinion review is opt-in and only for risky logic (races, lifetimes, crashes, security, migrations, sync, engine) — not UI, copy, theme, layout, or screenshot PRs.

- **`sol-loop` is Opus-only.** Only Claude Opus is allowed to run `sol-loop`. Non-Opus models (Gemini, Codex/GPT, Sonnet, Haiku, etc.) must not run `sol-loop` or spin up Sol review loops.
- Stay on the provider, model, and harness the user chose. Never spin up another provider's or model's agent for a review unless the user explicitly asks for one; when they do, use the provider and model they name.
- Start each round as a fresh review with the full brief rather than a follow-up message, keep command outputs small (log to files, read tails), and ask for suspected crash paths as code findings (line + input) rather than crash demonstrations.
- Give full context every round: what changed, how it was verified, and which earlier findings were fixed or rejected with reasons. Round 1 asks for all findings ranked by severity; later rounds check only fixes.
- Reproduce each finding before fixing; stop once approved or only nits remain (file nits as follow-up issues). If a design keeps springing new blockers across rounds, replace or simplify the design rather than patching it again.
- **Cap: 5 rounds.** Stop early once approved or only nits remain; never run a 6th round — anything still open after round 5 goes to the owner. The same cap and rules apply to `sol-loop`, CodeRabbit, and Greptile threads.
- **Threat model.** In scope: network, catalog and archive attackers, hostile remote servers, web pages, other extensions, real crashes, data loss, and cross-platform breakage. Out of scope, declined in one line unless the user asks: same-user local filesystem TOCTOU (a process already running as the user can edit `~/.zshrc`), extension-ID collisions (IDs derive from publisher signing keys), millisecond races in developer tools, and locks, caches, state machines, step budgets, or test-only counters for a hypothetical edge case with no user-visible failure.
- **A finding never widens scope.** Accept a finding only when the intended case is wrong or your change broke a caller. Hardening for other paths, platforms, or theoretical states (extra retry budgets, timeouts, caches, mirrored state, journals) is a nit: decline it in one line and file a follow-up issue if it is real. Prefer deleting or narrowing code over adding a lock, cache, retry, or option.
- **Cut before you grow.** A review round that would add lines first removes code the finding makes unnecessary, and its new tests go into the existing test file for that area, at most one focused test per accepted finding, never a new test file per round.
- **Watch the diff size.** Compare `git diff --shortstat <base>` against the first reviewed diff after every round. Past ~3× its first reviewed size, stop: simplify the design or split the extra work into its own issue before asking for another review. (Dec 2026 audit: 20 of 27 large PRs had grown 3–35× through review rounds, e.g. #6767's 177-line hotkey fix merged at 2,255 lines.)
