import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, chmodSync, closeSync, constants, existsSync, mkdirSync, openSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { quietEnv, rustGit, write, commitFile, rustFixture, checks, passingChecks, markerOf, push, blockMessage, mainMovesOn } from "./guard-git-fixtures.mjs";

test("a push that carries no Rust change needs no checks", () => {
  const { tree } = rustFixture();
  commitFile(tree, "docs/notes.md", "notes\n");
  assert.equal(existsSync(markerOf(tree)), false);
  for (const command of ["git push", "git push -u origin topic", "git push origin HEAD:refs/heads/topic"]) {
    assert.equal(push(tree, command), "allowed", command);
  }
});

test("a Rust push without a recorded checks run is blocked in every push form", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  for (const command of [
    "git push",
    "git push -u origin topic",
    "git push origin HEAD:main",
    "git push --force-with-lease origin HEAD:refs/heads/topic",
    "git push origin +topic",
    `git -C ${tree} push origin topic`,
    `cd ${tree} && git push`,
    "git status && git push",
  ]) {
    assert.equal(push(tree, command), "blocked", command);
  }
  for (const command of ["git push --dry-run", "git push origin --delete topic", "git push --tags", "git push origin :topic"]) {
    assert.equal(push(tree, command), "allowed", command);
  }
});

test("gpui-checks.sh refuses an unknown step before it runs any step", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn unknown_step() {}\n");
  const log = join(tree, "cargo.log");
  for (const args of [["schema"], ["--touched", "fmt", "clippy", "test", "schema"], ["--crates", "ardia-ui", "fmt", "bogus"], ["fmt", "--touched"]]) {
    const result = checks(tree, args, { log });
    assert.equal(result.status, 64, args.join(" "));
    assert.match(result.stderr, /gpui-checks: no step '[^']+' \(fmt lint check clippy test bundle attached dialogs apphost\); nothing ran/, args.join(" "));
    assert.doesNotMatch(result.stdout, /==> /, args.join(" "));
    assert.equal(existsSync(log), false, args.join(" "));
  }
});

test("touched Clippy scopes the pre-push check while workspace Clippy covers all crates", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  const log = join(tree, "cargo.log");
  assert.equal(checks(tree, ["--touched", "clippy"], { log }).status, 0);
  assert.match(readFileSync(log, "utf8"), /^cargo clippy --locked --no-deps -p ardia-ui --all-targets --/m);
  assert.equal(checks(tree, ["clippy"], { log }).status, 0);
  assert.match(readFileSync(log, "utf8"), /cargo clippy .* -p ardia-state .* -p ardia-ui /);
});

test("the block names the command to run", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  const message = blockMessage(tree);
  assert.match(message, /merge base with origin\/main/);
  assert.match(message, /scripts\/gpui-checks\.sh --touched fmt lint clippy test\b(?! schema)/);
  assert.match(message, /cargo clippy --locked --no-deps -p ardia-ui --all-targets -- -D warnings/);
  assert.match(message, /scripts\/gpui-checks\.sh --record/);
  assert.doesNotMatch(message, /predates the push record/);
});

test("a checkout whose gpui-checks.sh predates the record is told to update first", () => {
  const { tree } = rustFixture();
  writeFileSync(join(tree, "scripts", "gpui-checks.sh"), "#!/bin/sh\nexit 64\n");
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  assert.equal(push(tree), "blocked");
  assert.match(blockMessage(tree), /predates the push record: merge or rebase origin\/main first/);
});

test("a passing run of fmt, clippy and the touched crates' tests lets the push through", () => {
  const { base, tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  const log = join(base, "cargo.log");
  const result = checks(tree, ["--touched", "fmt", "clippy", "test"], { log });
  assert.equal(result.status, 0, result.stderr);
  const ran = readFileSync(log, "utf8");
  assert.match(ran, /cargo test --locked --no-run -p ardia-ui\n/);
  for (const selection of ["--lib race_lab::", "--lib -- --skip race_lab::", "--bins", "--doc"]) {
    assert.match(ran, new RegExp(`cargo test --locked --no-fail-fast -p ardia-ui ${selection}\\n`), `the touched crate's ${selection} tests run`);
  }
  assert.match(readFileSync(markerOf(tree), "utf8"), /^tested ardia-ui$/m);
  for (const command of ["git push", "git push -u origin topic", "git push origin HEAD:main", `cd ${tree} && git push`]) {
    assert.equal(push(tree, command), "allowed", command);
  }
});

test("a commit that changes no Rust keeps the recorded run valid", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  passingChecks(tree);
  commitFile(tree, "docs/notes.md", "more notes\n");
  assert.equal(push(tree), "allowed");
});

test("a new Rust commit after the run blocks the push again", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  passingChecks(tree);
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn again() {}\n");
  assert.equal(push(tree), "blocked");
  passingChecks(tree);
  assert.equal(push(tree), "allowed");
});

test("a run that skipped the tests of a touched crate does not count", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  commitFile(tree, "crates/ardia-state/src/lib.rs", "pub fn other() {}\n");
  passingChecks(tree, ["fmt", "clippy"]);
  assert.match(readFileSync(markerOf(tree), "utf8"), /^tested $/m);
  assert.equal(push(tree), "blocked");
  passingChecks(tree, ["--crates", "ardia-state", "fmt", "clippy", "test"]);
  assert.equal(push(tree), "blocked");
  passingChecks(tree, ["--crates", "ardia-state,ardia-ui", "fmt", "clippy", "test"]);
  assert.equal(push(tree), "allowed");
});

test("a workspace manifest change needs every crate's tests", () => {
  const { tree } = rustFixture();
  commitFile(tree, "Cargo.lock", "# lock\n");
  passingChecks(tree, ["--crates", "ardia-ui,ardia-state", "fmt", "clippy", "test"]);
  assert.equal(push(tree), "blocked");
  passingChecks(tree);
  assert.match(readFileSync(markerOf(tree), "utf8"), /^tested all$/m);
  assert.equal(push(tree), "allowed");
});

test("a manifest change among thousands of crate changes still asks for every crate's tests", () => {
  const { tree } = rustFixture();
  for (let index = 0; index < 3000; index += 1) {
    write(tree, `crates/ardia-ui/src/generated_${index}.rs`, `pub fn generated_${index}() {}\n`);
  }
  write(tree, "Cargo.lock", "# lock\n");
  rustGit(tree, "add", "-A");
  rustGit(tree, "commit", "-q", "-m", "many");
  const result = passingChecks(tree);
  assert.match(result.stdout, /touched crates: all/);
  assert.match(readFileSync(markerOf(tree), "utf8"), /^tested all$/m);
  assert.equal(push(tree), "allowed");
});

test("a test lane stopped mid-selection starts no further selection and leaves none running", () => {
  const { base, tree } = rustFixture();
  const lane = join(base, "lane");
  const bin = join(lane, "bin");
  mkdirSync(bin, { recursive: true });
  for (const fifo of ["gap", "next", "never"]) execFileSync("mkfifo", [join(lane, fifo)]);
  writeFileSync(join(bin, "cargo"), `#!/bin/sh
case "$*" in
  *"--skip race_lab::"*)
    echo $$ >> "$LANE/pids"
    ps -o ppid= -p "$PPID" | tr -d ' ' > "$LANE/lane"
    kill -TERM "$(cat "$LANE/main.pid")"
    read gap < "$LANE/gap" ;;
  *--bins*)
    echo $$ >> "$LANE/pids"
    echo up > "$LANE/next"
    read never < "$LANE/never" ;;
esac
exit 0
`);
  writeFileSync(join(bin, "pgrep"), `#!/bin/sh
echo $$ >> "$LANE/helpers"
found=$("$REAL_PGREP" "$@")
if [ "$2" = "$(cat "$LANE/lane" 2>/dev/null)" ]; then echo go > "$LANE/gap"; read up < "$LANE/next"; fi
[ -z "$found" ] || echo "$found"
`);
  chmodSync(join(bin, "cargo"), 0o755);
  chmodSync(join(bin, "pgrep"), 0o755);
  const realPgrep = execFileSync("sh", ["-c", "command -v pgrep"], { encoding: "utf8" }).trim();
  const env = quietEnv({ PATH: `${bin}:${process.env.PATH}`, GPUI_CHECKS_HERE: "1", LANE: lane, REAL_PGREP: realPgrep });
  const alive = (pid) => {
    try {
      process.kill(pid, 0);
      return true;
    } catch {
      return false;
    }
  };
  const started = () => (existsSync(join(lane, "pids")) ? readFileSync(join(lane, "pids"), "utf8").split("\n").filter(Boolean).map(Number) : []);
  try {
    const result = spawnSync("bash", ["-c", 'echo $$ > "$LANE/main.pid"; exec "$0" --crates ardia-ui test', join(tree, "scripts", "gpui-checks.sh")], { cwd: tree, encoding: "utf8", env, timeout: 60000, killSignal: "SIGKILL" });
    assert.equal(result.status, 143, result.stderr);
    assert.deepEqual(started().filter(alive), [], "a selection the lane started while it was being stopped is still running");
  } finally {
    const helpers = existsSync(join(lane, "helpers")) ? readFileSync(join(lane, "helpers"), "utf8").split("\n").filter(Boolean).map(Number) : [];
    for (const pid of [...started(), ...helpers].filter(alive)) process.kill(pid, "SIGKILL");
    for (const fifo of ["gap", "next", "never"]) closeSync(openSync(join(lane, fifo), constants.O_RDWR | constants.O_NONBLOCK));
  }
});

test("a failing run removes the record", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  passingChecks(tree);
  assert.notEqual(checks(tree, ["--touched", "fmt", "clippy", "test"], { failing: true }).status, 0);
  assert.equal(existsSync(markerOf(tree)), false);
  assert.equal(push(tree), "blocked");
});

test("checks on uncommitted edits count once the same edits are committed", () => {
  const { tree } = rustFixture();
  appendFileSync(join(tree, "crates", "ardia-ui", "src", "lib.rs"), "pub fn pending() {}\n");
  passingChecks(tree);
  rustGit(tree, "commit", "-q", "-am", "pending");
  assert.equal(push(tree), "allowed");
  appendFileSync(join(tree, "crates", "ardia-ui", "src", "lib.rs"), "pub fn drift() {}\n");
  rustGit(tree, "commit", "-q", "-am", "drift");
  assert.equal(push(tree), "blocked");
});

test("an edit of the same size in the same clock tick as the index write is still seen", () => {
  const { tree } = rustFixture();
  const file = join(tree, "crates", "ardia-ui", "src", "lib.rs");
  writeFileSync(file, "pub fn aaaa() {}\n");
  rustGit(tree, "commit", "-q", "-am", "first");
  writeFileSync(file, "pub fn bbbb() {}\n");
  passingChecks(tree);
  rustGit(tree, "commit", "-q", "-am", "second");
  assert.equal(push(tree), "allowed");
});

test("--record runs fmt and the touched crates' tests after a per-crate clippy", () => {
  const { base, tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  const log = join(base, "record.log");
  const result = checks(tree, ["--record"], { log });
  assert.equal(result.status, 0, result.stderr);
  const ran = readFileSync(log, "utf8");
  assert.match(ran, /cargo fmt --check/);
  assert.match(ran, /cargo test --locked --no-run -p ardia-ui\n/);
  for (const selection of ["--lib race_lab::", "--lib -- --skip race_lab::", "--bins", "--doc"]) {
    assert.match(ran, new RegExp(`cargo test --locked --no-fail-fast -p ardia-ui ${selection}\\n`), `the touched crate's ${selection} tests run`);
  }
  assert.doesNotMatch(ran, /cargo clippy/);
  assert.equal(push(tree), "allowed", blockMessage(tree));
});

test("a worktree keeps its own record", () => {
  const { base, tree } = rustFixture();
  const side = join(base, "side");
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  passingChecks(tree);
  rustGit(tree, "worktree", "add", "-q", "-b", "side", side, "origin/main");
  commitFile(side, "crates/ardia-state/src/lib.rs", "pub fn side() {}\n");
  assert.equal(push(side, "git push -u origin side"), "blocked");
  assert.equal(push(tree, `cd ${side} && git push origin HEAD:refs/heads/side`), "blocked");
  passingChecks(side);
  assert.equal(push(side, "git push -u origin side"), "allowed");
  assert.equal(push(tree, `cd ${side} && git push origin HEAD:refs/heads/side`), "allowed");
  assert.equal(push(tree), "allowed");
});

test("only the session environment skips the checks, and the skip is logged", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn skipped() {}\n");
  assert.equal(push(tree, "ARDIA_SKIP_PUSH_CHECKS=1 git push"), "blocked");
  assert.equal(push(tree, "git push", { extraEnv: { ARDIA_SKIP_PUSH_CHECKS: "1" } }), "allowed");
  const log = join(rustGit(tree, "rev-parse", "--path-format=absolute", "--git-common-dir"), "ardia-skipped-push-checks.log");
  assert.match(readFileSync(log, "utf8"), /\tgit push\n$/);
});

test("merging origin/main keeps the record: main's Rust changes are CI's, not the pusher's", () => {
  const fixture = rustFixture();
  const { tree } = fixture;
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn merged_branch() {}\n");
  passingChecks(tree);
  assert.match(readFileSync(markerOf(tree), "utf8"), /^tested ardia-ui$/m);
  mainMovesOn(fixture, "merged_main");
  rustGit(tree, "merge", "-q", "--no-edit", "origin/main");
  assert.equal(push(tree, "git push -u origin topic"), "allowed");
  assert.equal(push(tree, "git push origin HEAD:main"), "allowed");
});

test("a branch pushed before main moved is judged against main, not its own remote tip", () => {
  const fixture = rustFixture();
  const { tree } = fixture;
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn pushed_early() {}\n");
  passingChecks(tree);
  rustGit(tree, "push", "-q", "-u", "origin", "topic");
  mainMovesOn(fixture, "after_push");
  rustGit(tree, "merge", "-q", "--no-edit", "origin/main");
  assert.equal(push(tree), "allowed");
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn own_follow_up() {}\n");
  assert.equal(push(tree), "blocked");
  const message = blockMessage(tree);
  assert.match(message, /\(crates\/ardia-ui\/src\/lib\.rs\)/);
  assert.doesNotMatch(message, /third_party|Cargo\.lock|ardia-state/);
});

test("rebasing on origin/main keeps the record", () => {
  const fixture = rustFixture();
  const { tree } = fixture;
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn rebased_branch() {}\n");
  passingChecks(tree);
  mainMovesOn(fixture, "rebased_main");
  rustGit(tree, "rebase", "-q", "origin/main");
  assert.equal(push(tree, "git push -u origin topic"), "allowed");
});

test("a merge that changes the pusher's own Rust file needs a new run", () => {
  const fixture = rustFixture();
  const { tree } = fixture;
  commitFile(tree, "crates/ardia-state/src/lib.rs", "pub fn overlap_branch() {}\n");
  passingChecks(tree);
  mainMovesOn(fixture, "overlap_main");
  assert.throws(() => rustGit(tree, "merge", "-q", "--no-edit", "origin/main"));
  writeFileSync(join(tree, "crates", "ardia-state", "src", "lib.rs"), "pub fn resolved() {}\n");
  rustGit(tree, "add", "-A");
  rustGit(tree, "commit", "-q", "--no-edit");
  assert.equal(rustGit(tree, "rev-list", "--count", "--merges", "-1", "HEAD"), "1");
  assert.equal(push(tree), "blocked");
  assert.match(blockMessage(tree), /\(crates\/ardia-state\/src\/lib\.rs\)/);
});

test("an edit that was checked but is not pushed does not count", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn pushed_part() {}\n");
  appendFileSync(join(tree, "crates", "ardia-state", "src", "lib.rs"), "pub fn unpushed_part() {}\n");
  passingChecks(tree);
  rustGit(tree, "checkout", "--", "crates/ardia-state/src/lib.rs");
  assert.equal(push(tree), "blocked");
  assert.match(blockMessage(tree), /different set of Rust changes/);
});

test("a record from before change sets is ignored", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn more() {}\n");
  passingChecks(tree);
  assert.equal(push(tree), "allowed");
  writeFileSync(markerOf(tree), readFileSync(markerOf(tree), "utf8").replace(/^base .*\n/m, ""));
  assert.equal(push(tree), "blocked");
});
