import { test } from "node:test";
import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { rustGit, commitFile, rustFixture, passingChecks, markerOf, push, blockMessage, mainMovesOn, ciRecordOf, ciRun, pushWithGh, ghCalls, runCacheOf, blockMessageWithGh, guardOutput, githubFixtureWithCiRun, sharedFileFixture, editLine, mainEditsSharedLine } from "./guard-git-fixtures.mjs";

test("a passing Agent check run on CI lets the push through only for the Rust change it checked", () => {
  const fixture = rustFixture();
  const { tree } = fixture;
  mkdirSync(join(fixture.base, "gh"), { recursive: true });
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn before_ci() {}\n");
  const earlier = rustGit(tree, "rev-parse", "HEAD");
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn on_ci() {}\n");
  const pushed = rustGit(tree, "rev-parse", "HEAD");
  assert.equal(pushWithGh(fixture), "blocked", "no CI record yet");
  ciRun(fixture, earlier);
  assert.equal(pushWithGh(fixture), "blocked", "a run for a different Rust change");
  ciRun(fixture, pushed, { conclusion: "failure" });
  assert.equal(pushWithGh(fixture), "blocked", "a failed run");
  ciRun(fixture, pushed, { path: ".github/workflows/gpui.yml" });
  assert.equal(pushWithGh(fixture), "blocked", "a run of another workflow");
  ciRun(fixture, pushed, { branch: "agent-check/slottest" });
  assert.equal(pushWithGh(fixture), "blocked", "a workflow taken from a branch, not main");
  ciRun(fixture, pushed, { steps: "fmt test" });
  assert.equal(pushWithGh(fixture), "blocked", "a run without clippy");
  ciRun(fixture, pushed, { steps: "lint" });
  assert.equal(pushWithGh(fixture), "blocked", "a lint-only run");
  const passing = ciRun(fixture, pushed);
  assert.equal(pushWithGh(fixture), "allowed");
  assert.match(ghCalls(fixture), new RegExp(`actions/runs/${passing}`));
});

test("a passing Agent check run in this Mac's shared CI status cache counts without a GitHub call", () => {
  const fixture = rustFixture();
  mkdirSync(join(fixture.base, "gh"), { recursive: true });
  commitFile(fixture.tree, "crates/ardia-ui/src/lib.rs", "pub fn from_the_shared_cache() {}\n");
  const pushed = rustGit(fixture.tree, "rev-parse", "HEAD");
  const cache = join(fixture.base, "ci-cache", "ardia-browser--ardia@0123456789ab");
  const olderCode = join(fixture.base, "ci-cache", "ardia-browser--ardia");
  mkdirSync(cache, { recursive: true });
  mkdirSync(olderCode, { recursive: true });
  writeFileSync(ciRecordOf(fixture.tree), "run 4242\n");
  const title = `agent-check ${pushed} slottest-1-2: scripts/gpui-checks.sh --crates all fmt clippy test schema`;
  const cached = (conclusion, status = "completed", age = 0, folder = cache) =>
    writeFileSync(join(folder, "status.json"), JSON.stringify({ repo: "ardia-browser/ardia", runs: { 4242: { id: 4242, path: ".github/workflows/agent-check.yml", event: "workflow_dispatch", status, conclusion, head_branch: "main", display_title: title, fetched_at: Date.now() / 1000 - age } } }));
  cached(null, "in_progress");
  assert.equal(pushWithGh(fixture), "blocked", "a run still going doesn't count");
  cached("failure");
  const beforeFailed = ghCalls(fixture).length;
  assert.equal(pushWithGh(fixture), "blocked", "a failed run doesn't count");
  assert.doesNotMatch(ghCalls(fixture).slice(beforeFailed), /4242|graphql/, "a failed run in the cache needs no GitHub call either");
  cached("failure", "completed", 3600);
  const beforeOld = ghCalls(fixture).length;
  assert.equal(pushWithGh(fixture), "blocked");
  assert.match(ghCalls(fixture).slice(beforeOld), /4242|graphql/, "a cached failure an hour old is checked with GitHub again (the run may have been re-run)");
  cached("success");
  const before = ghCalls(fixture).length;
  assert.equal(pushWithGh(fixture), "allowed");
  assert.doesNotMatch(ghCalls(fixture).slice(before), /4242|graphql/, "confirmed from the shared cache, with no GitHub call");
  cached(null, "in_progress", 60, olderCode);
  const beforeTwo = ghCalls(fixture).length;
  assert.equal(pushWithGh(fixture), "allowed", "a stale record from a poller running other code doesn't hide the fresher one");
  assert.doesNotMatch(ghCalls(fixture).slice(beforeTwo), /4242|graphql/);
  rmSync(cache, { recursive: true, force: true });
  cached("success", "completed", 0, olderCode);
  const beforeOlder = ghCalls(fixture).length;
  assert.equal(pushWithGh(fixture), "allowed", "a cache kept by a poller from other code still counts");
  assert.doesNotMatch(ghCalls(fixture).slice(beforeOlder), /4242|graphql/);
  const record = (folder, conclusion, updatedAt, age) => {
    mkdirSync(folder, { recursive: true });
    writeFileSync(join(folder, "status.json"), JSON.stringify({ repo: "ardia-browser/ardia", runs: { 4242: { id: 4242, path: ".github/workflows/agent-check.yml", event: "workflow_dispatch", status: "completed", conclusion, head_branch: "main", display_title: title, updated_at: updatedAt, fetched_at: Date.now() / 1000 - age } } }));
  };
  record(cache, "failure", "2026-11-30T12:00:40Z", 30);
  record(olderCode, "success", "2026-11-30T12:00:10Z", 10);
  assert.equal(pushWithGh(fixture), "blocked", "a rerun's newer failure wins over an earlier success a poller wrote later");
});

test("polling GitHub's CI status in a loop is allowed with a pointer to scripts/agent/ci-status", () => {
  for (const command of [
    "while true; do gh pr checks 5410; sleep 30; done",
    "until gh run view 46505095613 --json status | grep -q completed; do sleep 60; done",
    "gh run watch 46505095613",
    "gh pr checks 5410 --watch",
    "scripts/agent/await --timeout 500 --every 30 -- bash -c 'gh pr checks 5410 | grep -q pass'",
    "for i in 1 2 3; do gh api repos/{owner}/{repo}/commits/abc/check-runs; sleep 90; done",
    "while true\ndo\n  gh pr checks 5410\ndone",
  ]) {
    const { status, hint } = guardOutput(command);
    assert.equal(status, 0, command);
    assert.match(hint, /scripts\/agent\/ci-status --wait <pr> --until green/, command);
  }
  for (const command of ["gh pr checks 5410", "gh run view 46505095613 --log-failed", "while true; do make; sleep 5; done", "gh pr create --fill"]) {
    const { status, hint } = guardOutput(command);
    assert.equal(status, 0, command);
    assert.equal(hint, "", command);
  }
});

test("cargo run outside the cargo slots is allowed with a pointer to scripts/agent/run", () => {
  for (const command of [
    "cargo test -p ardia-app --lib",
    "cd /tmp/x && CARGO_TARGET_DIR=/tmp/t cargo check --target x86_64-unknown-linux-gnu -p gpui_platform",
    "cargo clippy --all-targets -- -D warnings",
    "for c in a b; do cargo build -p $c; done",
    "scripts/agent/run -- cargo check && cargo test",
    "scripts/agent/run -- cargo check; cargo test -p ardia-ui",
    "FILTER='foo|bar' cargo test",
    "bash -c 'cargo build -p ardia-app'",
    "bash -lc 'cargo test -p ardia-ui'",
    "cargo --quiet check -p ardia-app",
    "cargo +1.100.0 --color never clippy --all-targets",
    "echo $(cargo build -p ardia-app)",
    "scripts/agent/deadline --timeout 600 -- cargo test",
  ]) {
    const { status, hint } = guardOutput(command);
    assert.equal(status, 0, command);
    assert.match(hint, /scripts\/agent\/run -- cargo/, command);
  }
  for (const command of [
    "scripts/agent/run -- cargo test -p ardia-app",
    "scripts/agent/run --check -- cargo clippy --all-targets",
    "scripts/agent/locked cargo -- cargo build -p ardia-app",
    "cargo fmt --all",
    "cargo --version",
    "bash scripts/build.sh cargo test",
    "rg 'cargo test' docs",
    "rg 'cargo check|cargo test' .",
    "scripts/agent/locked cargo -- bash -c 'cargo check && cargo test'",
    "echo 'run cargo test; then cargo build'",
  ]) {
    const { status, hint } = guardOutput(command);
    assert.equal(status, 0, command);
    assert.equal(hint, "", command);
  }
});

test("a CI record that GitHub can't confirm doesn't count", () => {
  const fixture = rustFixture();
  commitFile(fixture.tree, "crates/ardia-ui/src/lib.rs", "pub fn unconfirmed() {}\n");
  ciRun(fixture, rustGit(fixture.tree, "rev-parse", "HEAD"));
  writeFileSync(ciRecordOf(fixture.tree), "run 777\n");
  assert.equal(pushWithGh(fixture), "blocked");
});

test("a CI run whose crate list scripts/agent/run quoted with printf %q, commas escaped, still names those crates", () => {
  const fixture = rustFixture();
  commitFile(fixture.tree, "crates/ardia-ui/src/lib.rs", "pub fn quoted_crates() {}\n");
  const pushed = rustGit(fixture.tree, "rev-parse", "HEAD");
  ciRun(fixture, pushed, { crates: "ardia-app\\,ardia-state" });
  assert.equal(pushWithGh(fixture), "blocked", "the escaped list leaves out the crate the push touched");
  ciRun(fixture, pushed, { crates: "ardia-app\\,ardia-ui" });
  assert.equal(pushWithGh(fixture), "allowed");
});

test("a recorded CI run whose commit is gone skips only its own record, and still counts for nothing", () => {
  const fixture = rustFixture();
  commitFile(fixture.tree, "crates/ardia-ui/src/lib.rs", "pub fn pruned_record() {}\n");
  const pushed = rustGit(fixture.tree, "rev-parse", "HEAD");
  const pruned = ciRun(fixture, "d".repeat(40));
  assert.equal(pushWithGh(fixture), "blocked", "a record for a commit this clone lacks is not a passing run");
  const passing = ciRun(fixture, pushed);
  writeFileSync(ciRecordOf(fixture.tree), `run ${passing}\nrun ${pruned}\n`);
  assert.equal(pushWithGh(fixture), "allowed");
  writeFileSync(ciRecordOf(fixture.tree), `run ${pruned}\nrun ${passing}\n`);
  assert.equal(pushWithGh(fixture), "allowed");
});

test("a recorded checks run covers a Rust path git would quote", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/h\u00e9llo.rs", "pub fn accented() {}\n");
  passingChecks(tree);
  assert.match(readFileSync(markerOf(tree), "utf8"), /^change [0-9a-f]{40} crates\/ardia-ui\/src\/h\u00e9llo\.rs$/m);
  assert.match(readFileSync(markerOf(tree), "utf8"), /^tested ardia-ui$/m);
  assert.equal(push(tree), "allowed");
});

test("a CI run is confirmed through GraphQL without a REST call", () => {
  const fixture = githubFixtureWithCiRun();
  assert.equal(pushWithGh(fixture, { FAKE_GH_GRAPHQL: "1", FAKE_GH_REST_LIMIT: "1" }), "allowed");
  const calls = ghCalls(fixture);
  assert.match(calls, new RegExp(`^api graphql -f query=query\\{r${fixture.run}: resource\\(url: "https://github\\.com/example/ardia/actions/runs/${fixture.run}"\\)`, "m"));
  assert.doesNotMatch(calls, /repos\/\{owner\}/);
});

test("a confirmed CI run is remembered, so a spent rate limit doesn't block the next push", () => {
  const fixture = githubFixtureWithCiRun();
  assert.equal(pushWithGh(fixture, { FAKE_GH_GRAPHQL: "1" }), "allowed");
  const before = ghCalls(fixture);
  assert.equal(pushWithGh(fixture, { FAKE_GH_GRAPHQL_LIMIT: "1", FAKE_GH_REST_LIMIT: "1" }), "allowed");
  assert.equal(ghCalls(fixture), before);
});

test("a spent rate limit says so instead of a generic block, and REST still answers when only GraphQL is spent", () => {
  const fixture = githubFixtureWithCiRun();
  const spent = { FAKE_GH_GRAPHQL_LIMIT: "1", FAKE_GH_REST_LIMIT: "1" };
  assert.equal(pushWithGh(fixture, spent), "blocked");
  assert.match(blockMessageWithGh(fixture, spent), /rate limit is spent, so the guard couldn't confirm the CI runs/);
  assert.equal(pushWithGh(fixture, { FAKE_GH_GRAPHQL_LIMIT: "1" }), "allowed");
});

test("a failed CI run is never remembered and isn't blamed on the rate limit", () => {
  const fixture = githubFixtureWithCiRun({ conclusion: "failure" });
  assert.equal(pushWithGh(fixture, { FAKE_GH_GRAPHQL: "1" }), "blocked");
  assert.equal(existsSync(runCacheOf(fixture)), false);
  assert.doesNotMatch(blockMessageWithGh(fixture, { FAKE_GH_GRAPHQL: "1" }), /rate limit/);
});

test("merging a main that edited elsewhere in a file the branch changed keeps the record", () => {
  const fixture = sharedFileFixture();
  const { tree } = fixture;
  editLine(tree, 3, "line 03 changed on the branch");
  rustGit(tree, "commit", "-q", "-am", "branch edits line 3");
  passingChecks(tree);
  mainEditsSharedLine(fixture, 25, "line 25 changed on main");
  rustGit(tree, "merge", "-q", "--no-edit", "origin/main");
  assert.equal(push(tree), "allowed");
  rustGit(tree, "reset", "-q", "--hard", "HEAD~1");
  rustGit(tree, "rebase", "-q", "origin/main");
  assert.equal(push(tree), "allowed");
});

test("only the checked edit replayed onto main counts: a moved or whitespace edit, or main in its context, needs a new run", () => {
  const branchEditsLine3 = () => {
    const fixture = sharedFileFixture();
    editLine(fixture.tree, 3, "line 03 changed on the branch");
    rustGit(fixture.tree, "commit", "-q", "-am", "branch edits line 3");
    passingChecks(fixture.tree);
    return fixture;
  };

  const nearby = branchEditsLine3();
  mainEditsSharedLine(nearby, 5, "line 05 changed on main");
  rustGit(nearby.tree, "merge", "-q", "--no-edit", "origin/main");
  assert.equal(push(nearby.tree), "blocked", "main's edit inside the checked edit's three lines of context");

  const outside = branchEditsLine3();
  mainEditsSharedLine(outside, 8, "line 08 changed on main");
  rustGit(outside.tree, "merge", "-q", "--no-edit", "origin/main");
  assert.equal(push(outside.tree), "allowed", "main's edit outside the checked edit's context replays");

  const whitespace = branchEditsLine3();
  editLine(whitespace.tree, 3, "line 03  changed on the branch");
  rustGit(whitespace.tree, "commit", "-q", "-am", "only whitespace changes");
  assert.equal(push(whitespace.tree), "blocked", "a whitespace-only edit of the checked line");

  const moved = branchEditsLine3();
  editLine(moved.tree, 3, "line 03");
  editLine(moved.tree, 20, "line 03 changed on the branch");
  rustGit(moved.tree, "commit", "-q", "-am", "the same edit, somewhere else");
  assert.equal(push(moved.tree), "blocked", "the same edit moved, with main standing still");

  const movedAfterMerge = branchEditsLine3();
  mainEditsSharedLine(movedAfterMerge, 25, "line 25 changed on main");
  rustGit(movedAfterMerge.tree, "merge", "-q", "--no-edit", "origin/main");
  editLine(movedAfterMerge.tree, 3, "line 03");
  editLine(movedAfterMerge.tree, 10, "line 03 changed on the branch");
  rustGit(movedAfterMerge.tree, "commit", "-q", "-am", "the same edit, moved after the merge");
  assert.equal(push(movedAfterMerge.tree), "blocked", "the same edit moved, with main moved too");
  assert.match(blockMessage(movedAfterMerge.tree), /different set of Rust changes/);
});

test("a CI lookup GitHub drops once is retried, and one it keeps dropping says so", () => {
  const flaky = githubFixtureWithCiRun();
  assert.equal(pushWithGh(flaky, { FAKE_GH_GRAPHQL: "1", FAKE_GH_FLAKY: "1" }), "allowed");
  assert.equal(ghCalls(flaky).split("\n").filter((line) => line.startsWith("api graphql")).length, 2);

  const down = githubFixtureWithCiRun();
  assert.equal(pushWithGh(down, { FAKE_GH_DOWN: "1" }), "blocked");
  const message = blockMessageWithGh(down, { FAKE_GH_DOWN: "1" });
  assert.match(message, /couldn't reach GitHub to confirm the CI runs recorded in gpui-checks-ci, even after one retry \(HTTP 502: Bad Gateway/);
  assert.doesNotMatch(message, /no passing gpui-checks run is recorded/);
});

test("a dropped lookup is reported only while it leaves the push uncovered, and only for this check", () => {
  const stale = githubFixtureWithCiRun();
  passingChecks(stale.tree);
  commitFile(stale.tree, "crates/ardia-ui/src/lib.rs", "pub fn after_the_local_run() {}\n");
  const message = blockMessageWithGh(stale, { FAKE_GH_DOWN: "1" });
  assert.match(message, /couldn't reach GitHub .* even after one retry \(HTTP 502: Bad Gateway/);

  const answeredByRest = githubFixtureWithCiRun({ conclusion: "failure" });
  const answered = blockMessageWithGh(answeredByRest, { FAKE_GH_GRAPHQL_DOWN: "1" });
  assert.doesNotMatch(answered, /couldn't reach GitHub/);
  assert.match(answered, /no passing gpui-checks run is recorded/);
});

test("a deletion never stands in for a checked empty file, or the other way round", () => {
  const fixture = sharedFileFixture();
  const { tree } = fixture;
  writeFileSync(join(tree, "crates", "ardia-ui", "fields.txt"), "");
  rustGit(tree, "commit", "-q", "-am", "branch empties the shared file");
  passingChecks(tree);
  rustGit(tree, "rm", "-q", "crates/ardia-ui/fields.txt");
  rustGit(tree, "commit", "-q", "-m", "branch deletes it instead");
  mainMovesOn(fixture, "deletion_main");
  rustGit(tree, "merge", "-q", "--no-edit", "origin/main");
  assert.equal(push(tree), "blocked");
});
