import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { source, quietEnv, rustGit, write, commitFile, rustFixture, checks, passingChecks, markerOf, push, blockMessage, mainMovesOn, ciRun, pushWithGh, blockMessageWithGh, commonOf, stackedFixture, pushBase, startLayer } from "./guard-git-fixtures.mjs";

test("rebasing a stacked branch with Rust base edits onto main counts only when the checked Rust tree and crates stay covered", () => {
  const replay = stackedFixture();
  pushBase(replay);
  startLayer(replay);
  const onReplay = { ...replay, tree: replay.layer };
  mkdirSync(join(replay.base, "gh"), { recursive: true });
  const [replayBase] = checks(replay.layer, ["--print-scope"]).stdout.trim().split("\n");
  const testedLayerHead = rustGit(replay.layer, "rev-parse", "HEAD");
  execFileSync("git", ["clone", "-q", replay.origin, replay.other], { env: quietEnv() });
  commitFile(replay.other, "third_party/gpui/src/lib.rs", "pub fn main_before_rebase() {}\n");
  rustGit(replay.other, "push", "-q", "origin", "HEAD:main");
  rustGit(replay.layer, "fetch", "-q", "origin");
  rustGit(replay.layer, "config", "--unset", "branch.layer.ardiaBase");
  rustGit(replay.layer, "rebase", "-q", "origin/main");

  ciRun(onReplay, testedLayerHead, { base: replayBase, crates: "ardia-ui" });
  assert.equal(pushWithGh(onReplay), "blocked");

  ciRun(onReplay, testedLayerHead, { base: replayBase, crates: "ardia-state,ardia-ui" });
  assert.equal(pushWithGh(onReplay), "allowed", blockMessageWithGh(onReplay));

  rustGit(replay.layer, "checkout", "origin/main", "--", "crates/ardia-state/src/lib.rs");
  rustGit(replay.layer, "commit", "-q", "-m", "revert base edit after rebase");
  assert.equal(pushWithGh(onReplay), "blocked");

  const squashed = stackedFixture();
  pushBase(squashed);
  startLayer(squashed);
  const onSquashed = { ...squashed, tree: squashed.layer };
  mkdirSync(join(squashed.base, "gh"), { recursive: true });
  const [squashedBase, squashedCrates] = checks(squashed.layer, ["--print-scope"]).stdout.trim().split("\n");
  ciRun(onSquashed, rustGit(squashed.layer, "rev-parse", "HEAD"), { base: squashedBase, crates: squashedCrates });
  execFileSync("git", ["clone", "-q", squashed.origin, squashed.other], { env: quietEnv() });
  rustGit(squashed.other, "merge", "--squash", "-q", "origin/stack-base");
  rustGit(squashed.other, "commit", "-q", "-m", "squash stack-base");
  commitFile(squashed.other, "third_party/gpui/src/lib.rs", "pub fn unrelated_after_squash() {}\n");
  rustGit(squashed.other, "push", "-q", "origin", "HEAD:main");
  rustGit(squashed.other, "push", "-q", "origin", "--delete", "stack-base");
  rustGit(squashed.layer, "fetch", "-q", "--prune", "origin");
  rustGit(squashed.layer, "rebase", "-q", "--onto", "origin/main", squashedBase);
  assert.equal(pushWithGh(onSquashed), "allowed", blockMessageWithGh(onSquashed));

  const droppedBase = stackedFixture();
  pushBase(droppedBase);
  startLayer(droppedBase);
  const onDropped = { ...droppedBase, tree: droppedBase.layer };
  mkdirSync(join(droppedBase.base, "gh"), { recursive: true });
  const [droppedBaseSha] = checks(droppedBase.layer, ["--print-scope"]).stdout.trim().split("\n");
  ciRun(onDropped, rustGit(droppedBase.layer, "rev-parse", "HEAD"), { base: droppedBaseSha, crates: "all" });
  rustGit(droppedBase.layer, "config", "--unset", "branch.layer.ardiaBase");
  rustGit(droppedBase.layer, "rebase", "-q", "--onto", "origin/main", droppedBaseSha);
  assert.equal(pushWithGh(onDropped), "blocked");
});

test("a deleted checked file replaced by a directory on main counts as landed, while a non-zero file does not", () => {
  const fixture = rustFixture();
  const { origin, other, tree } = fixture;
  execFileSync("git", ["clone", "-q", origin, other], { env: quietEnv() });
  commitFile(other, "crates/ardia-state/src/old_slot", "pub fn old_slot() {}\n");
  rustGit(other, "push", "-q", "origin", "HEAD:main");
  rustGit(tree, "fetch", "-q", "origin");
  rustGit(tree, "reset", "-q", "--hard", "origin/main");

  rustGit(tree, "rm", "-q", "crates/ardia-state/src/old_slot");
  rustGit(tree, "commit", "-q", "-m", "delete old_slot");
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn ui_after_delete() {}\n");
  passingChecks(tree);

  rustGit(other, "rm", "-q", "crates/ardia-state/src/old_slot");
  commitFile(other, "crates/ardia-state/src/old_slot/mod.rs", "pub fn dir_replacement() {}\n");
  rustGit(other, "push", "-q", "origin", "HEAD:main");
  rustGit(tree, "fetch", "-q", "origin");
  rustGit(tree, "merge", "-q", "--no-edit", "origin/main");
  assert.equal(push(tree), "allowed", blockMessage(tree));

  const nonZero = rustFixture();
  commitFile(nonZero.tree, "crates/ardia-state/src/slot", "pub fn file_not_dir() {}\n");
  commitFile(nonZero.tree, "crates/ardia-ui/src/lib.rs", "pub fn ui_with_file() {}\n");
  passingChecks(nonZero.tree);
  execFileSync("git", ["clone", "-q", nonZero.origin, nonZero.other], { env: quietEnv() });
  commitFile(nonZero.other, "crates/ardia-state/src/slot/mod.rs", "pub fn main_dir_at_slot() {}\n");
  rustGit(nonZero.other, "push", "-q", "origin", "HEAD:main");
  rustGit(nonZero.tree, "fetch", "-q", "origin");
  rustGit(nonZero.tree, "rm", "-q", "crates/ardia-state/src/slot");
  rustGit(nonZero.tree, "commit", "-q", "-m", "drop file before merging dir");
  rustGit(nonZero.tree, "merge", "-q", "--no-edit", "origin/main");
  assert.equal(push(nonZero.tree), "blocked");
});

test("a non-ancestor base requires exact landed blobs on main, blocking follow-up edits, restored deletions, and unlanded shared-file replays", () => {
  const modifiedBase = stackedFixture();
  pushBase(modifiedBase);
  startLayer(modifiedBase);
  const onModified = { ...modifiedBase, tree: modifiedBase.layer };
  mkdirSync(join(modifiedBase.base, "gh"), { recursive: true });
  const [modBaseSha, modCrates] = checks(modifiedBase.layer, ["--print-scope"]).stdout.trim().split("\n");
  ciRun(onModified, rustGit(modifiedBase.layer, "rev-parse", "HEAD"), { base: modBaseSha, crates: modCrates });
  passingChecks(modifiedBase.layer);
  execFileSync("git", ["clone", "-q", modifiedBase.origin, modifiedBase.other], { env: quietEnv() });
  rustGit(modifiedBase.other, "merge", "--squash", "-q", "origin/stack-base");
  rustGit(modifiedBase.other, "commit", "-q", "-m", "squash stack-base");
  commitFile(modifiedBase.other, "crates/ardia-state/src/lib.rs", "pub fn edited_after_squash() {}\n");
  rustGit(modifiedBase.other, "push", "-q", "origin", "HEAD:main");
  rustGit(modifiedBase.other, "push", "-q", "origin", "--delete", "stack-base");
  rustGit(modifiedBase.layer, "fetch", "-q", "--prune", "origin");
  rustGit(modifiedBase.layer, "merge", "-q", "--no-edit", "-X", "theirs", "origin/main");
  assert.equal(pushWithGh(onModified), "blocked");
  assert.equal(push(modifiedBase.layer), "blocked");

  const restoredDelete = rustFixture();
  execFileSync("git", ["clone", "-q", restoredDelete.origin, restoredDelete.other], { env: quietEnv() });
  writeFileSync(join(restoredDelete.other, "crates/ardia-state/src/lib.rs"), "pub fn keep() {}\npub fn delete_me() {}\n");
  rustGit(restoredDelete.other, "add", "crates/ardia-state/src/lib.rs");
  rustGit(restoredDelete.other, "commit", "-q", "-m", "seed deletable line");
  rustGit(restoredDelete.other, "push", "-q", "origin", "HEAD:main");
  rustGit(restoredDelete.tree, "fetch", "-q", "origin");
  rustGit(restoredDelete.tree, "switch", "-q", "-c", "stack-base", "origin/main");
  writeFileSync(join(restoredDelete.tree, "crates/ardia-state/src/lib.rs"), "pub fn keep() {}\n");
  rustGit(restoredDelete.tree, "add", "crates/ardia-state/src/lib.rs");
  rustGit(restoredDelete.tree, "commit", "-q", "-m", "pure deletion in stack-base");
  passingChecks(restoredDelete.tree);
  pushBase(restoredDelete);
  const delLayer = join(restoredDelete.base, "layer");
  rustGit(restoredDelete.tree, "worktree", "add", "-q", "-b", "layer", delLayer, "origin/stack-base");
  rustGit(delLayer, "config", "branch.layer.ardiaBase", "stack-base");
  commitFile(delLayer, "crates/ardia-ui/src/lib.rs", "pub fn depends_on_delete() {}\n");
  const onDelLayer = { ...restoredDelete, tree: delLayer };
  mkdirSync(join(restoredDelete.base, "gh"), { recursive: true });
  const [delBaseSha, delCrates] = checks(delLayer, ["--print-scope"]).stdout.trim().split("\n");
  ciRun(onDelLayer, rustGit(delLayer, "rev-parse", "HEAD"), { base: delBaseSha, crates: delCrates });
  passingChecks(delLayer);
  rustGit(restoredDelete.other, "fetch", "-q", "origin");
  rustGit(restoredDelete.other, "merge", "--squash", "-q", "origin/stack-base");
  rustGit(restoredDelete.other, "commit", "-q", "-m", "squash delete stack-base");
  writeFileSync(join(restoredDelete.other, "crates/ardia-state/src/lib.rs"), "pub fn keep() {}\npub fn delete_me() {}\npub fn unrelated() {}\n");
  rustGit(restoredDelete.other, "add", "crates/ardia-state/src/lib.rs");
  rustGit(restoredDelete.other, "commit", "-q", "-m", "restore deleted line alongside unrelated addition");
  rustGit(restoredDelete.other, "push", "-q", "origin", "HEAD:main");
  rustGit(restoredDelete.other, "push", "-q", "origin", "--delete", "stack-base");
  rustGit(delLayer, "fetch", "-q", "--prune", "origin");
  rustGit(delLayer, "merge", "-q", "--no-edit", "-X", "theirs", "origin/main");
  assert.equal(pushWithGh(onDelLayer), "blocked");
  assert.equal(push(delLayer), "blocked");

  const sharedReplay = rustFixture();
  const lines = Array.from({ length: 20 }, (_, i) => `pub fn line_${i}() {}\n`);
  execFileSync("git", ["clone", "-q", sharedReplay.origin, sharedReplay.other], { env: quietEnv() });
  writeFileSync(join(sharedReplay.other, "crates/ardia-state/src/lib.rs"), lines.join(""));
  rustGit(sharedReplay.other, "add", "crates/ardia-state/src/lib.rs");
  rustGit(sharedReplay.other, "commit", "-q", "-m", "seed multiline state file");
  rustGit(sharedReplay.other, "push", "-q", "origin", "HEAD:main");
  rustGit(sharedReplay.tree, "fetch", "-q", "origin");
  rustGit(sharedReplay.tree, "switch", "-q", "-c", "stack-base", "origin/main");
  const withBaseEdit = [...lines];
  withBaseEdit[1] = "pub fn stacked_api() {}\n";
  writeFileSync(join(sharedReplay.tree, "crates/ardia-state/src/lib.rs"), withBaseEdit.join(""));
  rustGit(sharedReplay.tree, "add", "crates/ardia-state/src/lib.rs");
  rustGit(sharedReplay.tree, "commit", "-q", "-m", "stack-base edits top of file");
  passingChecks(sharedReplay.tree);
  pushBase(sharedReplay);
  const replayLayer = join(sharedReplay.base, "layer");
  rustGit(sharedReplay.tree, "worktree", "add", "-q", "-b", "layer", replayLayer, "origin/stack-base");
  rustGit(replayLayer, "config", "branch.layer.ardiaBase", "stack-base");
  const withLayerEdit = [...withBaseEdit];
  withLayerEdit[18] = "pub fn layer_caller() {}\n";
  writeFileSync(join(replayLayer, "crates/ardia-state/src/lib.rs"), withLayerEdit.join(""));
  rustGit(replayLayer, "add", "crates/ardia-state/src/lib.rs");
  rustGit(replayLayer, "commit", "-q", "-m", "layer edits bottom of shared file");
  const onSharedReplay = { ...sharedReplay, tree: replayLayer };
  mkdirSync(join(sharedReplay.base, "gh"), { recursive: true });
  const [sharedBaseSha, sharedCrates] = checks(replayLayer, ["--print-scope"]).stdout.trim().split("\n");
  ciRun(onSharedReplay, rustGit(replayLayer, "rev-parse", "HEAD"), { base: sharedBaseSha, crates: sharedCrates });
  passingChecks(replayLayer);
  const droppedTop = [...lines];
  droppedTop[18] = "pub fn layer_caller() {}\n";
  writeFileSync(join(replayLayer, "crates/ardia-state/src/lib.rs"), droppedTop.join(""));
  rustGit(replayLayer, "add", "crates/ardia-state/src/lib.rs");
  rustGit(replayLayer, "commit", "-q", "-m", "drop stack-base top edit while keeping layer bottom edit");
  rustGit(replayLayer, "config", "--unset", "branch.layer.ardiaBase");
  assert.equal(pushWithGh(onSharedReplay), "blocked");
  assert.equal(push(replayLayer), "blocked");

  const addedOnMain = rustFixture();
  commitFile(addedOnMain.tree, "crates/ardia-ui/src/lib.rs", "pub fn ui_branch() {}\n");
  passingChecks(addedOnMain.tree);
  execFileSync("git", ["clone", "-q", addedOnMain.origin, addedOnMain.other], { env: quietEnv() });
  commitFile(addedOnMain.other, "crates/ardia-state/src/brand_new.rs", "pub fn added_on_main() {}\n");
  rustGit(addedOnMain.other, "push", "-q", "origin", "HEAD:main");
  rustGit(addedOnMain.tree, "fetch", "-q", "origin");
  rustGit(addedOnMain.tree, "merge", "-q", "--no-edit", "origin/main");
  assert.equal(push(addedOnMain.tree), "allowed", blockMessage(addedOnMain.tree));
});

test("a checked layer that cancels a stacked edit and is rewritten onto the same main base still counts", () => {
  const fixture = stackedFixture();
  pushBase(fixture);
  startLayer(fixture);
  const { layer } = fixture;
  rustGit(layer, "checkout", "origin/main", "--", "crates/ardia-state/src/lib.rs");
  rustGit(layer, "commit", "-q", "-m", "cancel stack-base state edit");
  const onLayer = { ...fixture, tree: layer };
  mkdirSync(join(fixture.base, "gh"), { recursive: true });
  const [baseSha] = checks(layer, ["--print-scope"]).stdout.trim().split("\n");
  ciRun(onLayer, rustGit(layer, "rev-parse", "HEAD"), { base: baseSha, crates: "ardia-ui" });

  rustGit(layer, "config", "--unset", "branch.layer.ardiaBase");
  rustGit(layer, "reset", "-q", "--hard", "origin/main");
  commitFile(layer, "crates/ardia-ui/src/lib.rs", "pub fn layer_change() {}\n");
  assert.equal(pushWithGh(onLayer), "allowed", blockMessageWithGh(onLayer));
});

test("a stacked base confirmed by this checkout's own record stays confirmed after the layer's run replaces it", () => {
  const fixture = stackedFixture();
  const { tree } = fixture;
  rustGit(tree, "push", "-q", "-u", "origin", "stack-base");
  rustGit(tree, "switch", "-q", "-c", "layer", "origin/stack-base");
  rustGit(tree, "config", "branch.layer.ardiaBase", "stack-base");
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn same_checkout_layer() {}\n");
  const result = passingChecks(tree);
  assert.match(result.stderr, /measuring against origin\/stack-base/);
  assert.match(result.stdout, /touched crates: ardia-ui\n/);
  assert.equal(push(tree), "allowed", blockMessage(tree));
});

test("a record made on top of a base the pushed commit lacks does not count, stacked or not", () => {
  const fixture = stackedFixture();
  const { tree, layer } = fixture;
  pushBase(fixture);
  startLayer(fixture);
  commitFile(tree, "crates/ardia-state/src/lib.rs", "pub fn api_the_layer_calls() {}\n");
  passingChecks(tree);
  pushBase(fixture);
  rustGit(layer, "fetch", "-q", "origin");
  rustGit(layer, "merge", "-q", "--no-edit", "origin/stack-base");
  passingChecks(layer);
  assert.equal(push(layer), "allowed", blockMessage(layer));
  rustGit(layer, "reset", "-q", "--hard", "HEAD~1");
  assert.equal(push(layer), "blocked");
  assert.match(blockMessage(layer), /was made on top of [0-9a-f]{10}, which the pushed commit does not contain/);

  const plain = rustFixture();
  commitFile(plain.tree, "crates/ardia-ui/src/lib.rs", "pub fn plain_branch() {}\n");
  mainMovesOn(plain, "newer_main");
  rustGit(plain.tree, "merge", "-q", "--no-edit", "origin/main");
  passingChecks(plain.tree);
  assert.equal(push(plain.tree), "allowed", blockMessage(plain.tree));
  rustGit(plain.tree, "reset", "-q", "--hard", "HEAD~1");
  assert.equal(push(plain.tree), "blocked");
});

test("a CI run counts only for the command grammar gpui-checks.sh runs, with the last --crates winning", () => {
  const fixture = rustFixture();
  commitFile(fixture.tree, "crates/ardia-ui/src/lib.rs", "pub fn grammar() {}\n");
  const pushed = rustGit(fixture.tree, "rev-parse", "HEAD");
  for (const steps of ["--inputs", "--print-touched", "--help", "fmt clippy test --inputs", "--record"]) {
    ciRun(fixture, pushed, { steps });
    assert.equal(pushWithGh(fixture), "blocked", steps);
  }
  ciRun(fixture, pushed, { crates: "ardia-ui --crates ardia-state", steps: "fmt clippy test" });
  assert.equal(pushWithGh(fixture), "blocked", "the later --crates leaves out the touched crate");
  ciRun(fixture, pushed, { crates: "ardia-state --crates ardia-ui", steps: "fmt clippy test" });
  assert.equal(pushWithGh(fixture), "allowed");
});

test("a passing CI run recorded with the retired schema step still counts, and an unknown step never does", () => {
  const fixture = rustFixture();
  commitFile(fixture.tree, "crates/ardia-ui/src/lib.rs", "pub fn retired() {}\n");
  const pushed = rustGit(fixture.tree, "rev-parse", "HEAD");
  ciRun(fixture, pushed, { steps: "fmt clippy test bogus" });
  assert.equal(pushWithGh(fixture), "blocked", "an unknown step");
  ciRun(fixture, pushed, { steps: "fmt clippy test schema" });
  assert.equal(pushWithGh(fixture), "allowed");
});

test("a replacement ref never hides a commit's Rust change from the guard", () => {
  const { tree } = rustFixture();
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn hidden_by_replace() {}\n");
  const lookalike = rustGit(tree, "commit-tree", "origin/main^{tree}", "-p", "origin/main", "-m", "no rust here");
  rustGit(tree, "replace", "HEAD", lookalike);
  assert.equal(rustGit(tree, "diff", "--stat", "origin/main", "HEAD"), "");
  assert.equal(push(tree), "blocked");
});

test("the verified list counts only lines made for the same Rust inputs, and an unreadable byte is a miss", () => {
  const fixture = stackedFixture();
  const { tree, layer } = fixture;
  rustGit(tree, "push", "-q", "-u", "origin", "stack-base");
  rustGit(tree, "fetch", "-q", "origin");
  startLayer(fixture);
  const list = join(commonOf(layer), "gpui-checks-verified");
  const base = rustGit(layer, "rev-parse", "origin/stack-base");
  writeFileSync(list, Buffer.concat([Buffer.from(`verified ${base}\nverified ${base} 0000000000000000\n`), Buffer.from([0xff, 0xfe, 0x0a])]));
  assert.equal(push(layer), "blocked");
  assert.match(blockMessage(layer), /has no passing gpui-checks run this Mac can confirm/);
  const result = passingChecks(layer);
  assert.match(result.stdout, /touched crates: ardia-state ardia-ui\n/);
  assert.equal(push(layer), "allowed", blockMessage(layer));
});

test("a CI run started with --crates=list names those crates", () => {
  const fixture = rustFixture();
  commitFile(fixture.tree, "crates/ardia-ui/src/lib.rs", "pub fn equals_form() {}\n");
  const pushed = rustGit(fixture.tree, "rev-parse", "HEAD");
  ciRun(fixture, pushed, { crates: "ardia-ui --crates=ardia-state", steps: "fmt clippy test" });
  assert.equal(pushWithGh(fixture), "blocked");
  ciRun(fixture, pushed, { crates: "ardia-state --crates=ardia-ui", steps: "fmt clippy test" });
  assert.equal(pushWithGh(fixture), "allowed");
});

test("a graft never makes an unchecked stacked base look like part of origin/main", () => {
  const fixture = rustFixture();
  const { tree } = fixture;
  mainMovesOn(fixture, "before_graft");
  rustGit(tree, "switch", "-q", "-c", "unchecked-base", "origin/main~1");
  commitFile(tree, "crates/ardia-state/src/lib.rs", "pub fn never_checked() {}\n");
  rustGit(tree, "push", "-q", "-u", "origin", "unchecked-base");
  const unchecked = rustGit(tree, "rev-parse", "HEAD");
  rustGit(tree, "switch", "-q", "-c", "layer");
  rustGit(tree, "config", "branch.layer.ardiaBase", "unchecked-base");
  commitFile(tree, "crates/ardia-ui/src/lib.rs", "pub fn grafted_layer() {}\n");
  const main = rustGit(tree, "rev-parse", "origin/main");
  write(join(commonOf(tree), "info"), "grafts", `${main} ${rustGit(tree, "rev-parse", "origin/main^")} ${unchecked}\n`);
  const blob = rustGit(tree, "rev-parse", "HEAD:crates/ardia-ui/src/lib.rs");
  writeFileSync(markerOf(tree), `head ${rustGit(tree, "rev-parse", "HEAD")}\nsteps fmt clippy test\ntested ardia-ui\nbase ${unchecked}\nchange ${blob} crates/ardia-ui/src/lib.rs\n`);
  assert.equal(push(tree), "blocked");
});

test("every gpui-checks step the guard names is one gpui-checks.sh runs", () => {
  const checksSource = readFileSync(join(dirname(source), "..", "gpui-checks.sh"), "utf8");
  const dispatch = checksSource.match(/^  case "\$step" in\n([\s\S]*?)^  esac$/m);
  assert.ok(dispatch, "gpui-checks.sh dispatches its steps in a case on $step");
  const accepted = new Set([...dispatch[1].matchAll(/^    ([a-z][a-z |]*)\)/gm)].flatMap((arm) => arm[1].split("|").map((name) => name.trim())));
  assert.ok(accepted.has("clippy") && accepted.has("test"), [...accepted].join(" "));
  const guardSource = readFileSync(source, "utf8");
  const advised = guardSource.match(/^CHECK_COMMAND = "scripts\/gpui-checks\.sh ((?:--\S+ )*)([^"]+)"$/m);
  assert.ok(advised, "guard-git names CHECK_COMMAND");
  const ciSteps = guardSource.match(/^CI_STEPS = \(([^)]*)\)$/m);
  assert.ok(ciSteps, "guard-git names CI_STEPS");
  const named = [...advised[2].split(/\s+/), ...[...ciSteps[1].matchAll(/"([^"]+)"/g)].map((step) => step[1])];
  assert.deepEqual(named.filter((step) => !accepted.has(step)), []);
});
