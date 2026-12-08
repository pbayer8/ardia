import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { root, shared, worktree, clone, linked, guardOf, verdict, agentDir, quietEnv, rustGit, gitResult, write, commitFile, rustFixture, passingChecks, push, blockMessage, launch, commonOf, meadowScene, meadowCopy, fakeMeadow, brokenFixture, verdictIn, fixtureWithNewerChecksOnMain, stackedFixture, pushBase, startLayer, guardsOff, prePushRun, guardVerdictIn } from "./guard-git-fixtures.mjs";

test("destructive commands stay blocked in the shared checkout and its subfolders", () => {
  for (const command of [
    "git checkout -- README.md",
    "git switch main",
    "git restore README.md",
    "git stash",
    "git reset --hard HEAD",
    "git clean -fd",
    "echo hi && git switch main",
  ]) {
    assert.equal(verdict(command), "blocked", command);
    assert.equal(verdict(command, join(shared, "apps")), "blocked", command);
  }
});

test("safe forms pass in the shared checkout", () => {
  for (const command of ["git checkout -b topic", "git restore --staged README.md", "git status", "git show HEAD:README.md"]) {
    assert.equal(verdict(command), "allowed", command);
  }
});

test("a linked worktree and a separate clone may switch, reset, stash and clean", () => {
  for (const command of ["git switch main", "git checkout -- a.txt", "git reset --hard HEAD", "git stash", "git clean -fd", "git restore a.txt"]) {
    assert.equal(verdict(command, worktree), "allowed", `worktree: ${command}`);
    assert.equal(verdict(command, clone), "allowed", `clone: ${command}`);
  }
});

test("the directory a command moves to decides, by cd or git -C", () => {
  assert.equal(verdict(`cd ${worktree} && git switch main`), "allowed");
  assert.equal(verdict(`cd "${clone}" && git reset --hard HEAD`), "allowed");
  assert.equal(verdict(`git -C ${worktree} switch main`), "allowed");
  assert.equal(verdict(`git -C ${shared} switch main`, worktree), "blocked");
  assert.equal(verdict(`cd ${shared} && git stash`, clone), "blocked");
  assert.equal(verdict(`cd ${worktree} && cd ../shared && git clean -fd`, clone), "blocked");
  assert.equal(verdict(`cd ${worktree} && git switch main; cd ${shared} && git stash`), "blocked");
});

test("relative paths resolve from where the command already is", () => {
  assert.equal(verdict("cd ../shared/apps && git stash", worktree), "blocked");
  assert.equal(verdict("cd ../worktree && git switch main", shared), "allowed");
  assert.equal(verdict("git -C ../clone reset --hard HEAD", shared), "allowed");
  assert.equal(verdict("cd apps && cd .. && git stash", shared), "blocked");
  assert.equal(verdict("cd .. && cd shared && git clean -fd", clone), "blocked");
});

test("a subshell's cd ends with the subshell", () => {
  assert.equal(verdict(`(cd ${worktree} && git switch main)`), "allowed");
  assert.equal(verdict(`(cd ${worktree}); git switch main`), "blocked");
  assert.equal(verdict(`echo $(cd ${worktree}) && git stash`), "blocked");
  assert.equal(verdict(`cd ${worktree} && (cd ${shared}) && git stash`), "allowed");
  assert.equal(verdict(`(cd ${worktree} && echo ")" && git switch main)`), "allowed");
  assert.equal(verdict(`cd ${worktree} && (cd ${shared} && git stash)`), "blocked");
});

test("pushd, popd and cd - follow the directory stack", () => {
  assert.equal(verdict(`pushd ${worktree} && git switch main`), "allowed");
  assert.equal(verdict(`pushd ${worktree} && popd && git switch main`), "blocked");
  assert.equal(verdict(`cd ${worktree} && pushd ${shared} && popd && git stash`), "allowed");
  assert.equal(verdict(`pushd ${worktree} && pushd ${clone} && pushd && git stash`), "allowed");
  assert.equal(verdict(`pushd ${worktree} >/dev/null; popd >/dev/null; git clean -fd`), "blocked");
  assert.equal(verdict(`cd ${worktree} && cd - && git stash`), "blocked");
  assert.equal(verdict(`cd ${shared} && cd - && git stash`, clone), "allowed");
});

test("quoted text that only shows a git command is not a git command", () => {
  for (const command of [
    'echo "git checkout -- x"',
    "echo 'git switch main'",
    'printf "%s\\n" "run git stash, then git reset --hard"',
    'gh pr comment 1 --body "please git clean -fd first"',
    "git log --grep='git reset --hard'",
    'git commit -m "undo with git checkout -- file"',
  ]) {
    assert.equal(verdict(command), "allowed", command);
  }
});

test("command substitutions are commands, quoted or not", () => {
  assert.equal(verdict('echo "$(git stash)"'), "blocked");
  assert.equal(verdict("x=$(git switch main)"), "blocked");
  assert.equal(verdict("echo `git clean -fd`"), "blocked");
  assert.equal(verdict('echo "`git reset --hard`"'), "blocked");
  assert.equal(verdict(`echo "$(cd ${worktree} && git switch main)"`), "allowed");
  assert.equal(verdict(`cd ${worktree} && echo "$(git stash)"`), "allowed");
  assert.equal(verdict(`echo "$(cd ${worktree})" && git stash`), "blocked");
});

test("a cd that may fail keeps the old directory in play", () => {
  assert.equal(verdict(`cd ${worktree}; git switch main`), "blocked");
  assert.equal(verdict(`cd ${worktree}\ngit switch main`), "blocked");
  assert.equal(verdict(`cd ${worktree} || git stash`), "blocked");
  assert.equal(verdict(`cd ${worktree} && git switch main`), "allowed");
  assert.equal(verdict(`cd ${shared}; git stash`, clone), "blocked");
  assert.equal(verdict(`cd ${root}/missing; git stash`, clone), "allowed");
  assert.equal(verdict(`cd ${worktree} | cat && git stash`), "blocked");
  assert.equal(verdict(`cd ${worktree} || exit 1; git switch main`), "allowed");
  assert.equal(verdict(`cd ${worktree} || return; git switch main`), "allowed");
  assert.equal(verdict(`cd ${worktree} || echo failed; git switch main`), "blocked");
  assert.equal(verdict(`cd ${clone} || git stash`, worktree), "allowed");
  assert.equal(verdict(`pushd ${worktree}; git stash`), "blocked");
});

test("an && chain that stops early falls through to the next list in the old directory", () => {
  const missing = join(root, "missing-directory");
  assert.equal(verdict(`cd ${missing} && true; git stash`), "blocked");
  assert.equal(verdict(`cd ${worktree} && true; git stash`), "blocked");
  assert.equal(verdict(`cd ${worktree} && echo moved && git stash`), "allowed");
  assert.equal(verdict(`cd ${worktree} && git stash`), "allowed");
  assert.equal(verdict(`cd ${worktree} || exit 1; git stash`), "allowed");
  assert.equal(verdict(`cd ${worktree} && true || exit 1; git stash`), "allowed");
  assert.equal(verdict(`cd ${missing} && cd ${worktree}; git stash`), "blocked");
  assert.equal(verdict(`cd ${worktree} && false; git stash`), "blocked");
  assert.equal(verdict(`cd ${worktree} && { echo hi; } && git stash`), "allowed");
  assert.equal(verdict(`cd ${worktree} && git show --stat x | head -3 && git stash`), "allowed");
  assert.equal(verdict(`cd ${missing} && git show --stat x | head -3 && git stash`, worktree), "allowed");
  assert.equal(verdict(`cd ${worktree} && git log | head -1; git stash`), "blocked");
});

test("a subshell's exit never moves the outer shell", () => {
  assert.equal(verdict(`(cd ${worktree} || exit 1); git stash`), "blocked");
  assert.equal(verdict(`(cd ${worktree} || exit 1); git stash`, worktree), "allowed");
  assert.equal(verdict(`(cd ${worktree} || exit 1) && git stash`, clone), "allowed");
  assert.equal(verdict(`cd ${worktree} || exit 1; (git stash)`), "allowed");
  assert.equal(verdict("exit 1 | cat; git stash"), "blocked");
  assert.equal(verdict("cat | exit 1; git stash"), "blocked");
  assert.equal(verdict("exit 1 & git stash"), "blocked");
  assert.equal(verdict(`cd ${worktree} || exit 1 & git stash`), "blocked");
  assert.equal(verdict(`cat | cd ${worktree} && git stash`), "blocked");
});

test("a fresh clone made in the same command may switch at once", () => {
  const fresh = join(root, "fresh");
  assert.equal(verdict(`git clone --depth 1 x ${fresh} && cd ${fresh} && git switch -c topic`), "allowed");
});

test("text that only mentions a command is judged by where it would run", () => {
  assert.equal(verdict(`cd ${clone} && python3 - <<'EOF'\nprint("git checkout -- <file>")\nEOF`), "allowed");
  assert.equal(verdict(`python3 - <<'EOF'\nprint("x")\ngit checkout -- file\nEOF`), "blocked");
});

test("the shared checkout is the one the guard lives in, whatever CLAUDE_PROJECT_DIR says", () => {
  assert.equal(verdict("git switch main", shared, { project: null }), "blocked");
  assert.equal(verdict("git switch main", root, { project: null }), "allowed");
  assert.equal(verdict(`cd ${shared} && git stash`, root, { project: null }), "blocked");
  assert.equal(verdict("git switch main", shared, { project: clone }), "blocked");
  assert.equal(verdict("git switch main", clone, { project: clone }), "allowed");
  assert.equal(verdict("git switch main", worktree, { project: root }), "allowed");
  assert.equal(verdict("git switch main", shared, { guard: linked, project: null }), "blocked");
  assert.equal(verdict("git switch main", worktree, { guard: linked, project: null }), "allowed");
});

test("a session started in a worktree still guards the shared checkout and frees its own", () => {
  assert.equal(verdict("git switch main", worktree, { guard: guardOf(worktree), project: worktree }), "allowed");
  assert.equal(verdict("git switch main", shared, { guard: guardOf(worktree), project: worktree }), "blocked");
});

test("outside any repository nothing is blocked", () => {
  assert.equal(verdict("git stash", root), "allowed");
});

test("pushes outside a repository with gpui-checks are never judged", () => {
  assert.equal(push(clone, "git push"), "allowed");
});

test("the launcher runs origin/main's guard, not the checkout's own copy", () => {
  const { tree, origin } = rustFixture();
  const guardPath = join(tree, "scripts", "agent", "guard-git");
  rustGit(tree, "switch", "-q", "main");
  writeFileSync(guardPath, '#!/bin/sh\necho "newest guard" >&2\nexit 2\n');
  rustGit(tree, "commit", "-q", "-am", "newer guard");
  rustGit(tree, "push", "-q", "origin", "main");
  rustGit(tree, "switch", "-q", "topic");
  assert.notEqual(readFileSync(guardPath, "utf8"), '#!/bin/sh\necho "newest guard" >&2\nexit 2\n');
  const newest = launch(tree, ["guard-git"]);
  assert.equal(newest.status, 2);
  assert.match(newest.stderr, /newest guard/);
  rustGit(tree, "update-ref", "-d", "refs/remotes/origin/main");
  const fallback = launch(tree, ["guard-git"], { command: "git status" });
  assert.equal(fallback.status, 0, fallback.stderr);
  assert.ok(existsSync(origin));
});

test("the launcher's cached guard still knows which checkout is shared", () => {
  const { base, tree } = rustFixture();
  const side = join(base, "side");
  rustGit(tree, "worktree", "add", "-q", "-b", "side", side, "origin/main");
  assert.equal(launch(tree, ["guard-git"], { command: "git stash" }).status, 2);
  assert.equal(launch(side, ["guard-git"], { command: "git stash" }).status, 0);
  assert.equal(launch(side, ["guard-git"], { command: `cd ${tree} && git stash` }).status, 2);
  const store = join(commonOf(tree), "ardia-guard");
  assert.ok(execFileSync("ls", [store], { encoding: "utf8" }).split("\n").some((name) => name.startsWith("guard-git-")));
});

test("the launcher installs a pre-push hook that every worktree's plain git push runs", () => {
  const { base, tree } = rustFixture();
  const side = join(base, "side");
  rustGit(tree, "worktree", "add", "-q", "-b", "side", side, "origin/main");
  assert.equal(launch(tree, ["--install"]).status, 0);
  const common = commonOf(tree);
  assert.ok(existsSync(join(common, "hooks", "pre-push")));
  assert.ok(existsSync(join(common, "ardia-guard", "guard-launch")));

  commitFile(side, "docs/notes.md", "notes\n");
  assert.equal(gitResult(side, ["push", "-q", "origin", "side"]).status, 0);

  commitFile(side, "crates/ardia-ui/src/lib.rs", "pub fn unchecked() {}\n");
  const blocked = gitResult(side, ["push", "-q", "origin", "side"]);
  assert.notEqual(blocked.status, 0);
  assert.match(blocked.stderr, /Blocked: this push carries Rust changes/);
  assert.notEqual(rustGit(side, "rev-parse", "HEAD"), rustGit(side, "rev-parse", "origin/side"));

  const skipped = gitResult(side, ["push", "-q", "origin", "side"], { ARDIA_SKIP_PUSH_CHECKS: "1" });
  assert.equal(skipped.status, 0, skipped.stderr);
  assert.match(readFileSync(join(common, "ardia-skipped-push-checks.log"), "utf8"), /\tgit push origin\n$/);

  assert.equal(gitResult(side, ["push", "-q", "origin", "HEAD:refs/heads/agent-check/snapshot"]).status, 0);
  assert.equal(push(side, "git push origin HEAD:refs/heads/agent-check/snapshot"), "allowed");

  commitFile(side, "crates/ardia-ui/src/lib.rs", "pub fn checked() {}\n");
  assert.notEqual(gitResult(side, ["push", "-q", "origin", "HEAD:refs/heads/checked"]).status, 0);
  passingChecks(side);
  const allowed = gitResult(side, ["push", "-q", "origin", "HEAD:refs/heads/checked"]);
  assert.equal(allowed.status, 0, allowed.stderr);
  assert.equal(gitResult(side, ["push", "-q", "origin", "--delete", "checked"]).status, 0);
});

test("the launcher leaves a pre-push hook it didn't write, and a core.hooksPath, alone", () => {
  const { tree } = rustFixture();
  const hook = join(commonOf(tree), "hooks", "pre-push");
  mkdirSync(dirname(hook), { recursive: true });
  writeFileSync(hook, "#!/bin/sh\nexit 0\n");
  launch(tree, ["--install"]);
  assert.equal(readFileSync(hook, "utf8"), "#!/bin/sh\nexit 0\n");

  const other = rustFixture();
  rustGit(other.tree, "config", "core.hooksPath", ".githooks");
  launch(other.tree, ["--install"]);
  assert.equal(existsSync(join(commonOf(other.tree), "hooks", "pre-push")), false);
});

const meadow = join(root, "meadow");
const meadowTree = join(meadow, "tree");
const meadowOrigin = join(meadow, "origin.git");

function meadowGenerate() {
  execFileSync("node", ["packages/shaders/scripts/meadow.mjs"], { cwd: meadowTree });
}

function meadowCommit(message) {
  rustGit(meadowTree, "add", "-A", "apps", "packages");
  rustGit(meadowTree, "commit", "-q", "-m", message);
}

function meadowVerdict(command = "git push", extraEnv = {}) {
  const result = spawnSync("python3", [guardOf(shared)], { input: JSON.stringify({ tool_input: { command }, cwd: meadowTree }), encoding: "utf8", env: quietEnv(extraEnv) });
  return { verdict: result.status === 2 ? "blocked" : result.status === 0 ? "allowed" : `status ${result.status}: ${result.stderr}`, message: result.stderr };
}

mkdirSync(join(meadowTree, "packages", "shaders", "scripts"), { recursive: true });
mkdirSync(join(meadowTree, "apps", "site", "src", "scripts", "meadow"), { recursive: true });
mkdirSync(join(meadowTree, "node_modules", "esbuild"), { recursive: true });
writeFileSync(join(meadowTree, ".gitignore"), "node_modules\n");
writeFileSync(join(meadowTree, "packages", "shaders", "scripts", "meadow.mjs"), fakeMeadow);
writeFileSync(join(meadowTree, meadowScene), "export const dawn = 1;\n");
meadowGenerate();
execFileSync("git", ["init", "-q", "--bare", "-b", "main", meadowOrigin], { env: quietEnv() });
rustGit(meadowTree, "init", "-q", "-b", "main");
rustGit(meadowTree, "add", ".");
rustGit(meadowTree, "commit", "-q", "-m", "init");
rustGit(meadowTree, "remote", "add", "origin", meadowOrigin);
rustGit(meadowTree, "push", "-q", "-u", "origin", "main");
rustGit(meadowTree, "switch", "-q", "-c", "site");

test("a push that changes the site's meadow without regenerating its copies is refused with the command that fixes it", () => {
  writeFileSync(join(meadowTree, meadowScene), "export const dawn = 2;\n");
  meadowCommit("site: new dawn");
  for (const command of ["git push", "git push -u origin site", "git push origin HEAD:main"]) {
    assert.equal(meadowVerdict(command).verdict, "blocked", command);
  }
  const { message } = meadowVerdict();
  assert.equal(message.trim().split("\n").length, 1);
  assert.match(message, /packages\/shaders\/assets\/meadow and packages\/shaders\/windows\/meadow\/page\.ts/);
  assert.match(message, /apps\/site\/src\/scripts\/meadow\/scene\.ts/);
  assert.match(message, /`node packages\/shaders\/scripts\/meadow\.mjs`/);
});

test("a regenerated copy in a working tree the push does not carry still leaves the push refused", () => {
  meadowGenerate();
  assert.equal(meadowVerdict().verdict, "blocked");
});

test("a push that regenerates the meadow's copies with the change is allowed", () => {
  meadowCommit("meadow: regenerate");
  assert.equal(meadowVerdict().verdict, "allowed");
  assert.equal(meadowVerdict("git push origin HEAD:main").verdict, "allowed");
});

test("a hand edit of a generated meadow copy is refused", () => {
  writeFileSync(join(meadowTree, meadowCopy), "edited by hand\n");
  meadowCommit("meadow: hand edit");
  assert.equal(meadowVerdict().verdict, "blocked");
  rustGit(meadowTree, "revert", "--no-edit", "HEAD");
  assert.equal(meadowVerdict().verdict, "allowed");
});

test("a meadow change with no node_modules says how to install them", () => {
  writeFileSync(join(meadowTree, meadowScene), "export const dawn = 3;\n");
  meadowGenerate();
  meadowCommit("site: dawn 3");
  rmSync(join(meadowTree, "node_modules"), { recursive: true, force: true });
  const { verdict, message } = meadowVerdict();
  assert.equal(verdict, "blocked");
  assert.match(message, /needs the esbuild package/);
  assert.match(message, /scripts\/agent\/worktree-setup/);
  mkdirSync(join(meadowTree, "node_modules", "esbuild"), { recursive: true });
  assert.equal(meadowVerdict().verdict, "allowed");
});

test("only the session environment skips the meadow check, and the skip is logged once", () => {
  writeFileSync(join(meadowTree, meadowScene), "export const dawn = 4;\n");
  meadowCommit("site: dawn 4");
  assert.equal(meadowVerdict("ARDIA_SKIP_PUSH_CHECKS=1 git push").verdict, "blocked");
  assert.equal(meadowVerdict("git push", { ARDIA_SKIP_PUSH_CHECKS: "1" }).verdict, "allowed");
  const log = join(rustGit(meadowTree, "rev-parse", "--path-format=absolute", "--git-common-dir"), "ardia-skipped-push-checks.log");
  assert.equal(readFileSync(log, "utf8").split("\n").filter(Boolean).length, 1);
});

test("meadow changes that came from origin/main are not the pusher's", () => {
  rustGit(meadowTree, "push", "-q", "origin", "HEAD:main");
  rustGit(meadowTree, "fetch", "-q", "origin");
  rustGit(meadowTree, "switch", "-q", "-c", "after-main", "origin/main");
  writeFileSync(join(meadowTree, "README.md"), "docs\n");
  rustGit(meadowTree, "add", "README.md");
  rustGit(meadowTree, "commit", "-q", "-m", "docs");
  assert.equal(meadowVerdict().verdict, "allowed");
});

const conventions = join(root, "conventions");
const conventionsTree = join(conventions, "tree");
const conventionsOrigin = join(conventions, "origin.git");
const checkerSources = join(agentDir, "..", "..", "apps", "browser");
const helloFile = "apps/browser/src/state/hello/hello.ts";

function conventionsCommit(path, text, message = path) {
  write(conventionsTree, path, text);
  rustGit(conventionsTree, "add", "-A");
  rustGit(conventionsTree, "commit", "-q", "-m", message);
}

function conventionsVerdict(command = "git push", extraEnv = {}) {
  const result = spawnSync("python3", [guardOf(shared)], { input: JSON.stringify({ tool_input: { command }, cwd: conventionsTree }), encoding: "utf8", env: quietEnv(extraEnv) });
  return { verdict: result.status === 2 ? "blocked" : result.status === 0 ? "allowed" : `status ${result.status}: ${result.stderr}`, message: result.stderr };
}

function conventionsPrePush() {
  const head = rustGit(conventionsTree, "rev-parse", "HEAD");
  return spawnSync("python3", [guardOf(shared), "--pre-push", "origin"], {
    cwd: conventionsTree,
    input: `refs/heads/topic ${head} refs/heads/topic ${"0".repeat(40)}\n`,
    encoding: "utf8",
    env: quietEnv(),
  });
}

write(conventionsTree, "apps/browser/src/conventions.test.mjs", readFileSync(join(checkerSources, "src", "conventions.test.mjs"), "utf8"));
for (const name of ["houseRules.mjs", "scanners.mjs"]) {
  write(conventionsTree, `apps/browser/scripts/conventions/${name}`, readFileSync(join(checkerSources, "scripts", "conventions", name), "utf8"));
}
write(conventionsTree, "apps/browser/src/conventions-baseline.json", `${JSON.stringify({ "bare-sleep": { "scripts/old-wait.sh": 1 } })}\n`);
write(conventionsTree, "packages/ardiacore/src/engine/generated/manifest.json", '{"modules":{}}\n');
write(conventionsTree, "scripts/old-wait.sh", "#!/bin/sh\nsleep 5\n");
write(conventionsTree, helloFile, "export const hello = 1;\n");
execFileSync("git", ["init", "-q", "--bare", "-b", "main", conventionsOrigin], { env: quietEnv() });
rustGit(conventionsTree, "init", "-q", "-b", "main");
rustGit(conventionsTree, "add", ".");
rustGit(conventionsTree, "commit", "-q", "-m", "init");
rustGit(conventionsTree, "remote", "add", "origin", conventionsOrigin);
rustGit(conventionsTree, "push", "-q", "-u", "origin", "main");
rustGit(conventionsTree, "switch", "-q", "-c", "topic");

test("a push that adds a stray comment is refused with the convention, the file and how to see it", () => {
  conventionsCommit(helloFile, "export const hello = 1;\n// a note for later\nexport const more = 2;\n");
  for (const command of ["git push", "git push -u origin topic", "git push origin HEAD:main"]) {
    assert.equal(conventionsVerdict(command).verdict, "blocked", command);
  }
  const { message } = conventionsVerdict();
  assert.equal(message.trim().split("\n").length, 1);
  assert.match(message, /a new comments violation in apps\/browser\/src\/state\/hello\/hello\.ts \(1\)/);
  assert.match(message, /--show apps\/browser\/src\/state\/hello\/hello\.ts/);
});

test("plain git push is refused the same way by the pre-push hook", () => {
  const result = conventionsPrePush();
  assert.equal(result.status, 1);
  assert.match(result.stderr, /comments violation in apps\/browser\/src\/state\/hello\/hello\.ts/);
});

test("a push that removes the comment again is allowed", () => {
  conventionsCommit(helloFile, "export const hello = 1;\nexport const more = 2;\n");
  assert.equal(conventionsVerdict().verdict, "allowed");
  assert.equal(conventionsPrePush().status, 0);
});

test("a bare sleep in a script the push adds is refused", () => {
  conventionsCommit("scripts/wait-for-it.sh", "#!/bin/sh\nsleep 3\n");
  const { verdict, message } = conventionsVerdict();
  assert.equal(verdict, "blocked");
  assert.match(message, /a new bare-sleep violation in scripts\/wait-for-it\.sh/);
  rustGit(conventionsTree, "revert", "--no-edit", "HEAD");
  assert.equal(conventionsVerdict().verdict, "allowed");
});

test("fixing a baselined violation without lowering its entry is refused, naming the command that lowers it", () => {
  conventionsCommit("scripts/old-wait.sh", "#!/bin/sh\necho ready\n");
  const { verdict, message } = conventionsVerdict();
  assert.equal(verdict, "blocked");
  assert.match(message, /scripts\/old-wait\.sh now has fewer bare-sleep violations/);
  assert.match(message, /--write-baseline/);
  conventionsCommit("apps/browser/src/conventions-baseline.json", "{}\n");
  assert.equal(conventionsVerdict().verdict, "allowed");
});

test("a baseline edit is checked against every file, not only the ones the push changes", () => {
  rustGit(conventionsTree, "switch", "-q", "-c", "lowered", "origin/main");
  conventionsCommit("apps/browser/src/conventions-baseline.json", "{}\n");
  const { verdict, message } = conventionsVerdict();
  assert.equal(verdict, "blocked");
  assert.match(message, /a new bare-sleep violation in scripts\/old-wait\.sh/);
});

test("a violation the push did not bring is not the pusher's", () => {
  rustGit(conventionsTree, "switch", "-q", "-c", "unrelated", "origin/main");
  conventionsCommit("README.md", "notes\n");
  assert.equal(conventionsVerdict().verdict, "allowed");
});

test("only the session environment skips the conventions check", () => {
  rustGit(conventionsTree, "switch", "-q", "-c", "skipped", "origin/main");
  conventionsCommit(helloFile, "export const hello = 1;\n// skipped note\n");
  assert.equal(conventionsVerdict("ARDIA_SKIP_PUSH_CHECKS=1 git push").verdict, "blocked");
  assert.equal(conventionsVerdict("git push", { ARDIA_SKIP_PUSH_CHECKS: "1" }).verdict, "allowed");
});

test("a copy check reads the pushed commit from an archive, never the working tree", () => {
  rustGit(meadowTree, "switch", "-q", "-c", "archived", "origin/main");
  writeFileSync(join(meadowTree, meadowScene), "export const dawn = 5;\n");
  meadowGenerate();
  meadowCommit("site: dawn 5 with its copy");
  const log = join(meadow, "cwd.log");
  assert.equal(meadowVerdict("git push", { FAKE_MEADOW_LOG: log }).verdict, "allowed");
  const ran = readFileSync(log, "utf8").trim().split("\n");
  assert.equal(ran.length, 1);
  assert.ok(!ran[0].startsWith(meadowTree) && !ran[0].startsWith(realpathSync(meadowTree)), ran[0]);
  assert.equal(existsSync(ran[0]), false, "the archive is removed after the check");
});

test("a Rust check that cannot start refuses a Rust push and leaves the other checks running", () => {
  const tree = brokenFixture();
  write(tree, meadowScene, "export const dawn = 2;\n");
  rustGit(tree, "commit", "-q", "-am", "stale meadow");
  const stale = verdictIn(tree);
  assert.equal(stale.verdict, "blocked");
  assert.match(stale.message, /meadow copies/);
  rustGit(tree, "reset", "-q", "--hard", "origin/main");
  write(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  rustGit(tree, "commit", "-q", "-am", "rust");
  const rust = verdictIn(tree);
  assert.equal(rust.verdict, "blocked");
  assert.equal(rust.message.trim().split("\n").length, 1);
  assert.match(rust.message, /could not run/);
  assert.match(rust.message, /chmod \+x scripts\/gpui-checks\.sh/);
  rustGit(tree, "reset", "-q", "--hard", "origin/main");
  write(tree, "README.md", "docs\n");
  rustGit(tree, "add", "README.md");
  rustGit(tree, "commit", "-q", "-m", "docs");
  assert.equal(verdictIn(tree).verdict, "allowed");
});

test("a conventions checker that cannot scope a push refuses it instead of letting it through", () => {
  rustGit(conventionsTree, "switch", "-q", "-c", "unscoped", "origin/main");
  conventionsCommit("apps/browser/src/conventions.test.mjs", 'console.log("an old checker");\n');
  const { verdict, message } = conventionsVerdict();
  assert.equal(verdict, "blocked");
  assert.match(message, /could not run/);
  assert.match(message, /git fetch origin/);
});

test("a push that deletes a check's generator while changing its inputs is refused, not skipped", () => {
  rustGit(meadowTree, "switch", "-q", "-c", "no-generator", "origin/main");
  writeFileSync(join(meadowTree, meadowScene), "export const dawn = 6;\n");
  rmSync(join(meadowTree, "packages", "shaders", "scripts", "meadow.mjs"));
  meadowCommit("site: dawn 6 without the generator");
  const { verdict, message } = meadowVerdict();
  assert.equal(verdict, "blocked");
  assert.match(message, /deletes packages\/shaders\/scripts\/meadow\.mjs/);
});

test("a push that deletes the conventions baseline while changing scanned files is refused, not skipped", () => {
  rustGit(conventionsTree, "switch", "-q", "-c", "no-baseline", "origin/main");
  rmSync(join(conventionsTree, "apps", "browser", "src", "conventions-baseline.json"));
  conventionsCommit(helloFile, "export const hello = 7;\n");
  const { verdict, message } = conventionsVerdict();
  assert.equal(verdict, "blocked");
  assert.match(message, /deletes apps\/browser\/src\/conventions-baseline\.json/);
});

test("a push from a checkout git cannot resolve is refused, in both hooks", () => {
  const broken = join(root, "unresolvable");
  mkdirSync(broken, { recursive: true });
  writeFileSync(join(broken, ".git"), `gitdir: ${join(root, "missing-git-dir")}\n`);
  const claude = verdictIn(broken);
  assert.equal(claude.verdict, "blocked");
  assert.match(claude.message, /could not resolve/);
  const prePush = spawnSync("python3", [guardOf(shared), "--pre-push", "origin"], { cwd: broken, input: `refs/heads/x ${"1".repeat(40)} refs/heads/x ${"0".repeat(40)}\n`, encoding: "utf8", env: quietEnv() });
  assert.equal(prePush.status, 1);
  const nowhere = join(root, "not-a-repository");
  mkdirSync(nowhere, { recursive: true });
  assert.equal(verdictIn(nowhere).verdict, "allowed");
});

test("a diff git cannot compute refuses the push instead of reading as no changes", () => {
  const tree = brokenFixture("unreadable");
  write(tree, "apps/site/src/scripts/meadow/extra/scene.ts", "export const deep = 1;\n");
  rustGit(tree, "add", "-A");
  rustGit(tree, "commit", "-q", "-m", "deep scene");
  const subtree = rustGit(tree, "rev-parse", "HEAD:apps/site/src/scripts/meadow/extra");
  rmSync(join(tree, ".git", "objects", subtree.slice(0, 2), subtree.slice(2)));
  const { verdict, message } = verdictIn(tree);
  assert.equal(verdict, "blocked");
  assert.match(message, /could not judge/);
});

test("a changed file whose name git quotes is still checked", () => {
  rustGit(conventionsTree, "switch", "-q", "-c", "quoted", "origin/main");
  conventionsCommit("apps/browser/src/state/hello/h\u00e9llo.ts", "export const a = 1;\n// an accented note\n");
  const { verdict, message } = conventionsVerdict();
  assert.equal(verdict, "blocked");
  assert.match(message, /comments violation in apps\/browser\/src\/state\/hello\/h\u00e9llo\.ts/);
});

test("a LICENSE that changes which files are scanned gets the full scan", () => {
  rustGit(conventionsTree, "switch", "-q", "-c", "vendored", "origin/main");
  conventionsCommit("scripts/LICENSE", "MIT\n");
  const { verdict, message } = conventionsVerdict();
  assert.equal(verdict, "blocked");
  assert.match(message, /scripts\/old-wait\.sh now has fewer bare-sleep violations/);
});

test("fixture commits work where the developer signs every commit", () => {
  const config = join(root, "signing.gitconfig");
  writeFileSync(config, "[commit]\n\tgpgSign = true\n[tag]\n\tgpgSign = true\n[gpg]\n\tprogram = false\n");
  const before = process.env.GIT_CONFIG_GLOBAL;
  process.env.GIT_CONFIG_GLOBAL = config;
  try {
    const tree = brokenFixture("signed");
    assert.match(rustGit(tree, "rev-parse", "HEAD"), /^[0-9a-f]{40}$/);
  } finally {
    if (before === undefined) delete process.env.GIT_CONFIG_GLOBAL;
    else process.env.GIT_CONFIG_GLOBAL = before;
  }
});

test("the conventions baseline is judged by the checker of the same revision", () => {
  rustGit(conventionsTree, "switch", "-q", "-c", "paired", "origin/main");
  const older = rustGit(conventionsTree, "rev-parse", "HEAD");
  rustGit(conventionsTree, "switch", "-q", "-c", "stricter-main", "origin/main");
  const checker = join(conventionsTree, "apps", "browser", "src", "conventions.test.mjs");
  writeFileSync(checker, readFileSync(checker, "utf8").replace("const SIZE_CAP = { js: 400, native: 600 };", "const SIZE_CAP = { js: 1, native: 600 };"));
  rustGit(conventionsTree, "commit", "-q", "-am", "main: a stricter size rule");
  rustGit(conventionsTree, "push", "-q", "origin", "HEAD:main");
  rustGit(conventionsTree, "fetch", "-q", "origin");
  rustGit(conventionsTree, "switch", "-q", "paired");
  assert.equal(rustGit(conventionsTree, "rev-parse", "HEAD"), older);
  conventionsCommit(helloFile, "export const hello = 1;\nexport const two = 2;\n");
  assert.equal(conventionsVerdict().verdict, "allowed");
});

test("a lock take chained with anything but && is blocked, for every lock", () => {
  for (const command of [
    "scripts/agent/locked pointer --take bb3; open -g -n /tmp/Ardia.app",
    "scripts/agent/locked pointer --take bb3 --wait 60 || true; cua-driver click 10 10",
    "scripts/agent/locked pointer --take bb3\ncua-driver click 10 10",
    "scripts/agent/locked pointer --take bb3 | tee take.log; cua-driver click 10 10",
    "scripts/agent/locked pointer --take bb3 & cua-driver click 10 10",
    "AC_LOCK_ROOT=/tmp/x locked chromium --take bb3; autoninja -C out/Default",
    "cd /tmp && scripts/agent/locked xcodebuild --take bb3 --ttl 30; xcodebuild build",
    "if true; then scripts/agent/locked pointer --take bb3; open -g -n /tmp/Ardia.app; fi",
    'echo "$(scripts/agent/locked pointer --take bb3; open -g -n /tmp/Ardia.app)"',
    "result=$(scripts/agent/locked pointer --take bb3; drive)",
    "! scripts/agent/locked pointer --take bb3; drive",
    "env AC_LOCKED_AS=bb3 scripts/agent/locked pointer --take bb3; drive",
    "bash -c 'scripts/agent/locked pointer --take bb3; drive'",
    "env bash -c 'scripts/agent/locked pointer --take bb3; drive'",
    "nice -n 5 bash -o pipefail -lc 'scripts/agent/locked pointer --take bb3; drive'",
    "if scripts/agent/locked pointer --take bb3; then drive; fi",
    "if\n  scripts/agent/locked pointer --take bb3\nthen\n  drive\nfi",
    "until scripts/agent/locked pointer --take bb3 --wait 30; do echo waiting; done",
    "result=$(scripts/agent/locked pointer --take bb3); drive",
    "bash --noprofile -c 'scripts/agent/locked pointer --take bb3; drive'",
    "printf '%s\\n' locked pointer --take bb3; echo done",
    "echo 'locked pointer --take bb3; drive'",
    "bash /dev/null -c 'scripts/agent/locked pointer --take bb3; drive'",
    'scripts/agent/locked "pointer" --take bb3; drive',
    "scripts/agent/locked 'pointer' --take bb3; drive",
    "scripts/agent/locked pointer \\\n  --take bb3; drive",
    'echo "$(scripts/agent/locked pointer --take bb3)" && drive',
    "$(scripts/agent/locked pointer --take bb3) drive",
    'echo "$(scripts/agent/locked pointer --take bb3)" "$(drive)"',
    "(scripts/agent/locked pointer --take bb3); drive",
    "scripts/agent/locked pointer 2>/dev/null --take bb3; drive",
    'scripts/agent/locked pointer --take bb3 >"take && log"; drive',
    "! (scripts/agent/locked pointer --take bb3) && drive",
    "! scripts/agent/locked pointer --take bb3 && drive",
    ': >"$(scripts/agent/locked pointer --take bb3; drive)"',
    "cat <(scripts/agent/locked pointer --take bb3) && drive",
    "export result=$(scripts/agent/locked pointer --take bb3) && drive",
    "local result=$(scripts/agent/locked pointer --take bb3) && drive",
    'lock=pointer; scripts/agent/locked "$lock" --take bb3; drive',
    "scripts/agent/locked ${LOCK} --take bb3; drive",
    "! true | scripts/agent/locked pointer --take bb3 && drive",
    "{ scripts/agent/locked pointer --take bb3; drive; }",
    "scripts/agent/locked pointer --take bb3; # note\ndrive",
    "tee >(scripts/agent/locked pointer --take bb3) < log && drive",
    "cat < `scripts/agent/locked pointer --take bb3; drive`",
    "scripts/agent/locked pointer --take bb3\\ #note; drive",
    "scripts/agent/locked pointer --take bb3\\\t#note; drive",
    "scripts/agent/locked pointer --take bb3\\\n#note; drive",
  ]) {
    assert.equal(verdict(command), "blocked", command);
  }
});

test("a gated take, a take on its own and the single-command form all run", () => {
  for (const command of [
    "scripts/agent/locked pointer --take bb3 && { open -g -n /tmp/Ardia.app; cua-driver click 10 10; }",
    "scripts/agent/locked pointer --take bb3 --wait 60 && cua-driver click 10 10; scripts/agent/locked pointer --release bb3",
    "scripts/agent/locked pointer --take bb3",
    "scripts/agent/locked pointer --take bb3;",
    "scripts/agent/locked pointer -- cua-driver click 10 10; echo done",
    "scripts/agent/locked pointer --release bb3; echo released",
    "scripts/agent/locked pointer -- printf '%s\\n' --take; echo done",
    'echo "$(scripts/agent/locked pointer --take bb3 && drive)"',
    "result=$(scripts/agent/locked pointer --take bb3)",
    "result=$(scripts/agent/locked pointer --take bb3) && drive",
    'result="$(scripts/agent/locked pointer --take bb3)" && drive',
    "A=1 result=$(scripts/agent/locked pointer --take bb3) && drive",
    'scripts/agent/locked pointer --take "bb3" && drive',
    "scripts/agent/locked pointer --take bb3 > take.log",
    "scripts/agent/locked pointer --take bb3 > take.log 2>&1 && drive",
    'echo "$(scripts/agent/locked pointer --take bb3)"',
    "(scripts/agent/locked pointer --take bb3) && drive",
    "(scripts/agent/locked pointer --take bb3 --wait 60)",
    "scripts/agent/locked pointer --take bb3 # note",
    "scripts/agent/locked pointer --take bb3\\\\ # note; drive",
    "scripts/agent/locked pointer --take bb3\\ #note && drive",
    "{ scripts/agent/locked pointer --take bb3; }",
    "{ scripts/agent/locked pointer --take bb3; } && drive",
    'lock=pointer; scripts/agent/locked "$lock" --take bb3 && drive',
    "scripts/agent/locked pointer 2>/dev/null --take bb3 && drive",
    'scripts/agent/locked pointer --take bb3 >"take log" && drive',
    "grep -n -- --take scripts/agent/locked; echo done",
  ]) {
    assert.equal(verdict(command), "allowed", command);
  }
  const message = spawnSync("python3", [guardOf(shared)], {
    input: JSON.stringify({ tool_input: { command: "scripts/agent/locked pointer --take bb3; drive" }, cwd: shared }),
    encoding: "utf8",
  }).stderr;
  assert.match(message, /`locked pointer --take` is followed by `;`.*scripts\/agent\/locked pointer \[--as WHO\] -- <command>/);
});

test("running an old copy of an agent script is blocked, however it is started", () => {
  const { tree, old } = fixtureWithNewerChecksOnMain();
  for (const command of [
    "scripts/gpui-checks.sh --touched fmt clippy test",
    "./scripts/gpui-checks.sh fmt",
    "GPUI_CHECKS_CI=1 scripts/gpui-checks.sh --touched fmt",
    "bash scripts/gpui-checks.sh fmt",
    "nohup taskpolicy -b scripts/gpui-checks.sh fmt",
    "/bin/bash scripts/gpui-checks.sh fmt",
    "nice -n 19 scripts/gpui-checks.sh fmt",
    "taskpolicy -c utility scripts/gpui-checks.sh fmt",
    `${old}/scripts/gpui-checks.sh fmt`,
    "cd scripts && ./gpui-checks.sh fmt",
    "nice -n 10 bash scripts/gpui-checks.sh fmt",
    "bash -lc 'scripts/gpui-checks.sh fmt'",
    `bash -c "cd ${old} && scripts/gpui-checks.sh fmt"`,
    "env bash -c scripts/gpui-checks.sh",
    "nice -n 5 bash -o pipefail -lc 'scripts/gpui-checks.sh fmt'",
    "bash --noprofile --norc -c 'scripts/gpui-checks.sh fmt'",
    "bash -c -e 'scripts/gpui-checks.sh fmt'",
    "cat scripts/gpui-checks.sh",
    "command -v scripts/gpui-checks.sh",
  ]) {
    assert.equal(verdict(command, old), "blocked", command);
  }
  assert.equal(verdict("./gpui-checks.sh fmt", join(old, "scripts")), "blocked");
  assert.equal(verdict(`cd ${old} && scripts/gpui-checks.sh fmt`, tree), "blocked");
  assert.equal(verdict("../old/scripts/gpui-checks.sh fmt", tree), "blocked");
  assert.equal(verdict("bash ../old/scripts/gpui-checks.sh fmt", tree), "blocked");
  assert.match(blockMessage(old, "scripts/gpui-checks.sh fmt"), /is an old copy of an agent script.*merge origin\/main/);
});

test("a current copy, an edited copy, a release branch and a mere mention all run", () => {
  const { base, tree, old } = fixtureWithNewerChecksOnMain();
  assert.equal(verdict("scripts/gpui-checks.sh fmt", tree), "allowed");
  assert.equal(verdict("cat scripts/gpui-checks.sh; command -v scripts/gpui-checks.sh", tree), "allowed");
  assert.equal(verdict("git status; ls scripts", old), "allowed");
  appendFileSync(join(old, "scripts", "gpui-checks.sh"), "true\n");
  assert.equal(verdict("scripts/gpui-checks.sh fmt", old), "allowed");
  const release = join(base, "release");
  rustGit(tree, "worktree", "add", "-q", "-b", "release/9.9.9", release, rustGit(old, "rev-parse", "HEAD"));
  assert.equal(verdict("scripts/gpui-checks.sh fmt", release), "allowed");
});

test("an old copy refuses to run by itself, outside CI", () => {
  const { tree, old } = fixtureWithNewerChecksOnMain();
  const run = (directory, extra = {}) =>
    spawnSync(join(directory, "scripts", "gpui-checks.sh"), ["--inputs"], { cwd: directory, encoding: "utf8", env: quietEnv(extra) });
  const refused = run(old);
  assert.equal(refused.status, 65);
  assert.match(refused.stderr, /scripts\/gpui-checks\.sh: this is an old copy; origin\/main has a newer one/);
  assert.equal(run(old, { CI: "true" }).status, 0);
  assert.equal(run(tree).status, 0);
});

test("an old copy is still recognised when a merge took another branch's version of the script", () => {
  const fixture = rustFixture();
  const { base, tree } = fixture;
  const initial = rustGit(tree, "rev-parse", "HEAD");
  rustGit(tree, "switch", "-q", "main");
  appendFileSync(join(tree, "scripts", "gpui-checks.sh"), ":\n");
  rustGit(tree, "commit", "-q", "-am", "version B on main");
  const onB = join(base, "on-b");
  rustGit(tree, "worktree", "add", "-q", "--detach", onB, "HEAD");
  rustGit(tree, "switch", "-q", "-c", "side", initial);
  appendFileSync(join(tree, "scripts", "gpui-checks.sh"), "true\n");
  rustGit(tree, "commit", "-q", "-am", "version C on a side branch");
  rustGit(tree, "switch", "-q", "main");
  gitResult(tree, ["merge", "-q", "--no-edit", "side"]);
  rustGit(tree, "checkout", "side", "--", "scripts/gpui-checks.sh");
  rustGit(tree, "commit", "-q", "-am", "merge side, keeping C");
  rustGit(tree, "push", "-q", "origin", "main");
  assert.equal(verdict("scripts/gpui-checks.sh fmt", onB), "blocked");
  const refused = spawnSync(join(onB, "scripts", "gpui-checks.sh"), ["--inputs"], { cwd: onB, encoding: "utf8", env: quietEnv() });
  assert.equal(refused.status, 65, refused.stderr);
});


test("an old copy is recognised when its version only ever existed as a merge resolution", () => {
  const fixture = rustFixture();
  const { base, tree } = fixture;
  const initial = rustGit(tree, "rev-parse", "HEAD");
  rustGit(tree, "switch", "-q", "main");
  appendFileSync(join(tree, "scripts", "gpui-checks.sh"), ":\n");
  rustGit(tree, "commit", "-q", "-am", "version B on main");
  rustGit(tree, "switch", "-q", "-c", "side", initial);
  appendFileSync(join(tree, "scripts", "gpui-checks.sh"), "true\n");
  rustGit(tree, "commit", "-q", "-am", "version C on a side branch");
  rustGit(tree, "switch", "-q", "main");
  gitResult(tree, ["merge", "-q", "--no-edit", "side"]);
  appendFileSync(join(tree, "scripts", "gpui-checks.sh"), "true\n");
  writeFileSync(join(tree, "scripts", "gpui-checks.sh"), readFileSync(join(tree, "scripts", "gpui-checks.sh"), "utf8").replace(/^(<<<<<<<|=======|>>>>>>>).*\n/gm, ""));
  rustGit(tree, "commit", "-q", "-am", "merge side with a resolution of its own");
  const onResolution = join(base, "on-resolution");
  rustGit(tree, "worktree", "add", "-q", "--detach", onResolution, "HEAD");
  rustGit(tree, "switch", "-q", "-c", "replacement", initial);
  appendFileSync(join(tree, "scripts", "gpui-checks.sh"), "false || true\n");
  rustGit(tree, "commit", "-q", "-am", "version F on another branch");
  rustGit(tree, "switch", "-q", "main");
  gitResult(tree, ["merge", "-q", "--no-edit", "replacement"]);
  rustGit(tree, "checkout", "replacement", "--", "scripts/gpui-checks.sh");
  rustGit(tree, "commit", "-q", "-am", "merge the replacement, keeping F");
  rustGit(tree, "push", "-q", "origin", "main");
  assert.equal(verdict("scripts/gpui-checks.sh fmt", onResolution), "blocked");
  const refused = spawnSync(join(onResolution, "scripts", "gpui-checks.sh"), ["--inputs"], { cwd: onResolution, encoding: "utf8", env: quietEnv() });
  assert.equal(refused.status, 65, refused.stderr);
});

test("guards are off by default: no hook is installed and nothing is blocked", () => {
  const { base, tree } = rustFixture();
  const side = join(base, "side");
  rustGit(tree, "worktree", "add", "-q", "-b", "side", side, "origin/main");
  const common = commonOf(tree);

  const install = launch(tree, ["--install"], { extra: guardsOff });
  assert.equal(install.status, 0, install.stderr);
  assert.equal(existsSync(join(common, "hooks", "pre-push")), false);
  assert.equal(existsSync(join(common, "ardia-guard")), false);

  assert.equal(launch(tree, ["guard-git"], { command: "git stash", extra: guardsOff }).status, 0);
  assert.equal(launch(tree, ["guard-kill"], { command: "pkill -f cargo", extra: guardsOff }).status, 0);
  assert.equal(existsSync(join(common, "hooks", "pre-push")), false);
  assert.equal(existsSync(join(common, "ardia-guard")), false);
  assert.equal(verdict("git stash", shared, { extraEnv: guardsOff }), "allowed");
  assert.equal(verdict("git stash", shared), "blocked");

  commitFile(side, "crates/ardia-ui/src/lib.rs", "pub fn unchecked_by_default() {}\n");
  assert.equal(guardVerdictIn(side, "git push", guardsOff), "allowed");
  assert.equal(guardVerdictIn(side, "git push"), "blocked");
  assert.equal(prePushRun(side, guardsOff).status, 0);
  assert.equal(prePushRun(side).status, 1);
  const pushed = gitResult(side, ["push", "-q", "origin", "side"], guardsOff);
  assert.equal(pushed.status, 0, pushed.stderr);
  assert.equal(existsSync(join(common, "hooks", "pre-push")), false);
});

test("guards are off by default for conventions and generated copies too", () => {
  rustGit(conventionsTree, "switch", "-q", "-c", "opt-in-conventions", "origin/main");
  conventionsCommit(helloFile, "export const hello = 1;\n// default-off note\n");
  assert.equal(conventionsVerdict("git push", guardsOff).verdict, "allowed");
  assert.equal(conventionsVerdict().verdict, "blocked");

  rustGit(meadowTree, "switch", "-q", "-c", "opt-in-meadow", "origin/main");
  writeFileSync(join(meadowTree, meadowScene), "export const dawn = 6;\n");
  meadowCommit("site: dawn 6 without its copy");
  assert.equal(meadowVerdict("git push", guardsOff).verdict, "allowed");
  assert.equal(meadowVerdict().verdict, "blocked");
});

test("--enable opts a clone in, installs the hook, and the guards then enforce", () => {
  const { base, tree } = rustFixture();
  const side = join(base, "side");
  rustGit(tree, "worktree", "add", "-q", "-b", "side", side, "origin/main");
  const common = commonOf(tree);

  const enabled = launch(tree, ["--enable"], { extra: guardsOff });
  assert.equal(enabled.status, 0, enabled.stderr);
  assert.match(enabled.stdout, /settings\.local\.json/);
  assert.equal(rustGit(tree, "config", "--bool", "--get", "ardia.agentGuards"), "true");
  assert.ok(existsSync(join(common, "hooks", "pre-push")));
  assert.ok(existsSync(join(common, "ardia-guard", "guard-launch")));

  assert.equal(launch(tree, ["guard-git"], { command: "git stash", extra: guardsOff }).status, 2);
  assert.equal(launch(side, ["guard-git"], { command: "git stash", extra: guardsOff }).status, 0);

  commitFile(side, "crates/ardia-ui/src/lib.rs", "pub fn unchecked_after_enable() {}\n");
  assert.equal(guardVerdictIn(side, "git push", guardsOff), "blocked");
  const blocked = gitResult(side, ["push", "-q", "origin", "side"], guardsOff);
  assert.notEqual(blocked.status, 0);
  assert.match(blocked.stderr, /Blocked: this push carries Rust changes/);
});

test("--disable opts a clone out and removes only a pre-push hook it wrote", () => {
  const { tree } = rustFixture();
  const common = commonOf(tree);
  const hook = join(common, "hooks", "pre-push");
  assert.equal(launch(tree, ["--enable"], { extra: guardsOff }).status, 0);
  assert.ok(existsSync(hook));

  const disabled = launch(tree, ["--disable"], { extra: guardsOff });
  assert.equal(disabled.status, 0, disabled.stderr);
  assert.equal(gitResult(tree, ["config", "--get", "ardia.agentGuards"]).status, 1);
  assert.equal(existsSync(hook), false);
  assert.equal(launch(tree, ["guard-git"], { command: "git stash", extra: guardsOff }).status, 0);
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn unchecked_after_disable() {}\n");
  assert.equal(gitResult(tree, ["push", "-q", "origin", "topic"], guardsOff).status, 0);

  assert.equal(launch(tree, ["--disable"], { extra: guardsOff }).status, 0);

  assert.equal(launch(tree, ["--enable"], { extra: guardsOff }).status, 0);
  const chained = `${readFileSync(hook, "utf8")}/usr/local/bin/team-hook "$@"\n`;
  writeFileSync(hook, chained);
  assert.match(chained, /ardia-guard\/guard-launch/);
  assert.equal(launch(tree, ["--disable"], { extra: guardsOff }).status, 0);
  assert.equal(readFileSync(hook, "utf8"), chained);
  rmSync(hook);

  const foreign = rustFixture();
  const foreignHook = join(commonOf(foreign.tree), "hooks", "pre-push");
  mkdirSync(dirname(foreignHook), { recursive: true });
  writeFileSync(foreignHook, "#!/bin/sh\nexit 0\n");
  rustGit(foreign.tree, "config", "--bool", "ardia.agentGuards", "true");
  assert.equal(launch(foreign.tree, ["--disable"], { extra: guardsOff }).status, 0);
  assert.equal(readFileSync(foreignHook, "utf8"), "#!/bin/sh\nexit 0\n");
  assert.equal(gitResult(foreign.tree, ["config", "--get", "ardia.agentGuards"]).status, 1);
});

test("a global ardia.agentGuards turns the guards on in every clone, and ARDIA_AGENT_GUARDS=0 cannot turn them off", () => {
  const { base, tree } = rustFixture();
  const side = join(base, "side");
  rustGit(tree, "worktree", "add", "-q", "-b", "side", side, "origin/main");
  const globalConfig = join(base, "global.gitconfig");
  writeFileSync(globalConfig, "");
  const globalEnv = { ...guardsOff, GIT_CONFIG_GLOBAL: globalConfig };
  assert.equal(launch(tree, ["guard-git"], { command: "git stash", extra: globalEnv }).status, 0);
  assert.equal(gitResult(tree, ["config", "--global", "--bool", "ardia.agentGuards", "true"], globalEnv).status, 0);
  assert.match(readFileSync(globalConfig, "utf8"), /agentGuards = true/);

  assert.equal(launch(tree, ["guard-git"], { command: "git stash", extra: globalEnv }).status, 2);
  assert.equal(launch(side, ["guard-git"], { command: `cd ${tree} && git stash`, extra: globalEnv }).status, 2);
  assert.equal(launch(tree, ["guard-git"], { command: "git stash", extra: { ...globalEnv, ARDIA_AGENT_GUARDS: "0" } }).status, 2);

  commitFile(side, "crates/ardia-ui/src/lib.rs", "pub fn unchecked_with_global_opt_in() {}\n");
  assert.equal(guardVerdictIn(side, "git push", guardsOff), "allowed");
  assert.equal(guardVerdictIn(side, "git push", globalEnv), "blocked");
  assert.equal(guardVerdictIn(side, "git push", { ...globalEnv, ARDIA_AGENT_GUARDS: "0" }), "blocked");

  rustGit(tree, "config", "--bool", "ardia.agentGuards", "true");
  assert.equal(guardVerdictIn(side, "git push", { ...guardsOff, ARDIA_AGENT_GUARDS: "0" }), "blocked");

  const hook = join(commonOf(tree), "hooks", "pre-push");
  assert.ok(existsSync(hook));
  const disabled = launch(tree, ["--disable"], { extra: globalEnv });
  assert.equal(disabled.status, 0);
  assert.match(disabled.stderr, /global ardia\.agentGuards still turns the guards on, so the pre-push hook stays/);
  assert.ok(existsSync(hook));
  assert.equal(gitResult(tree, ["config", "--local", "--get", "ardia.agentGuards"]).status, 1);
});

test("--disable that cannot write the config fails and keeps the guards and the hook", () => {
  const { tree } = rustFixture();
  const common = commonOf(tree);
  const hook = join(common, "hooks", "pre-push");
  assert.equal(launch(tree, ["--enable"], { extra: guardsOff }).status, 0);
  writeFileSync(join(common, "config.lock"), "");
  try {
    const refused = launch(tree, ["--disable"], { extra: guardsOff });
    assert.notEqual(refused.status, 0);
    assert.match(refused.stderr, /could not clear ardia\.agentGuards/);
    assert.ok(existsSync(hook));
  } finally {
    rmSync(join(common, "config.lock"), { force: true });
  }
  assert.equal(rustGit(tree, "config", "--bool", "--get", "ardia.agentGuards"), "true");
});

test("control options take no extra arguments", () => {
  const { tree } = rustFixture();
  for (const args of [["--install", "--bogus"], ["--disable", "--help"], ["--enable", "now"]]) {
    const refused = launch(tree, args, { extra: guardsOff });
    assert.equal(refused.status, 64, args.join(" "));
    assert.match(refused.stderr, /takes no arguments/);
  }
  assert.equal(gitResult(tree, ["config", "--get", "ardia.agentGuards"]).status, 1);
  assert.equal(existsSync(join(commonOf(tree), "hooks", "pre-push")), false);
});

test("a worktree-scoped ardia.agentGuards is honored by the launcher and by both guards", () => {
  const { base, tree } = rustFixture();
  const side = join(base, "side");
  rustGit(tree, "worktree", "add", "-q", "-b", "side", side, "origin/main");
  rustGit(tree, "config", "extensions.worktreeConfig", "true");
  rustGit(side, "config", "--worktree", "--bool", "ardia.agentGuards", "true");

  assert.equal(launch(side, ["guard-git"], { command: `cd ${tree} && git stash`, extra: guardsOff }).status, 2);
  assert.equal(launch(side, ["guard-kill"], { command: "pkill -f cargo", extra: guardsOff }).status, 2);
  const directKill = spawnSync("python3", [join(side, "scripts", "agent", "guard-kill")], {
    cwd: side,
    input: JSON.stringify({ tool_input: { command: "pkill -f cargo" }, cwd: side }),
    encoding: "utf8",
    env: quietEnv(guardsOff),
  });
  assert.equal(directKill.status, 2);

  assert.equal(launch(tree, ["guard-git"], { command: "git stash", extra: guardsOff }).status, 0);
  assert.equal(launch(tree, ["guard-kill"], { command: "pkill -f cargo", extra: guardsOff }).status, 0);
});

test("a hook command aimed at an opted-in checkout from outside it is still guarded", () => {
  const optedIn = rustFixture();
  const plain = rustFixture();
  rustGit(optedIn.tree, "config", "--bool", "ardia.agentGuards", "true");
  const parent = dirname(optedIn.base);
  const direct = (fixture, command) => {
    const result = spawnSync("python3", [guardOf(fixture.tree)], {
      cwd: parent,
      input: JSON.stringify({ tool_input: { command }, cwd: parent }),
      encoding: "utf8",
      env: quietEnv(guardsOff),
    });
    return result.status === 2 ? "blocked" : result.status === 0 ? "allowed" : `status ${result.status}: ${result.stderr}`;
  };
  assert.equal(direct(optedIn, `git -C ${optedIn.tree} stash`), "blocked");
  assert.equal(direct(optedIn, `cd ${optedIn.tree} && git stash`), "blocked");
  assert.equal(direct(plain, `git -C ${plain.tree} stash`), "allowed");
  assert.equal(direct(plain, `cd ${plain.tree} && git stash`), "allowed");
  assert.equal(direct(optedIn, "git status"), "allowed");
});

test("--change-base still answers when the guards are off", () => {
  const fixture = stackedFixture();
  pushBase(fixture);
  startLayer(fixture);
  const tree = fixture.layer;
  const off = spawnSync("python3", [guardOf(shared), "--change-base"], { cwd: tree, input: "", encoding: "utf8", env: quietEnv(guardsOff) });
  const on = spawnSync("python3", [guardOf(shared), "--change-base"], { cwd: tree, input: "", encoding: "utf8", env: quietEnv() });
  assert.equal(off.status, 0, off.stderr);
  assert.equal(off.stdout, on.stdout);
  assert.match(off.stdout, /^[0-9a-f]{40}\n$/);
});
