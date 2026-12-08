import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const configMatrix = join(dirname(fileURLToPath(import.meta.url)), "config-matrix");
const scratch = mkdtempSync(join(tmpdir(), "config-matrix-test-"));
test.after(() => rmSync(scratch, { recursive: true, force: true }));

const PART = "tests::config_matrix::the_fast_matrix_matches_its_baseline_for_folds_in_the_sidebar";
const OTHER = "tests::config_matrix::the_fast_matrix_matches_its_baseline_for_keys_in_the_top_strip";

const nocapturePassing = [
  "running 2 tests",
  `test ${PART} ... MATRIX fast Folds sidebar: 18 cases, 2 finding(s)`,
  "MATRIX\tfold outer group, active tab inside\trows rebuilt\tlayout=sidebar sidebar=docked\t40 rows",
  "ok",
  `test ${OTHER} ... MATRIX fast Keys top: 9 cases, 0 finding(s)`,
  "ok",
  "",
  "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 3101 filtered out; finished in 41.20s",
].join("\n");

function fakeCargo(name, output, exitCode) {
  const log = join(scratch, `${name}.out`);
  writeFileSync(log, `${output}\n`);
  const cargo = join(scratch, `${name}-cargo`);
  writeFileSync(cargo, `#!/bin/sh\ncat '${log}'\nexit ${exitCode}\n`);
  chmodSync(cargo, 0o755);
  return cargo;
}

function runFast(name, output, exitCode) {
  return spawnSync(configMatrix, ["--out", join(scratch, name)], {
    encoding: "utf8",
    env: { ...process.env, CARGO: fakeCargo(name, output, exitCode) },
  });
}

test("a passing fast run passes even though --nocapture prints ok on its own line", () => {
  const run = runFast("passing", nocapturePassing, 0);
  assert.equal(run.status, 0, run.stderr);
});

test("a fast run whose cargo test fails fails, even when an earlier part printed ok", () => {
  const failing = [
    "running 2 tests",
    `test ${PART} ... MATRIX fast Folds sidebar: 18 cases, 1 finding(s)`,
    "ok",
    `test ${OTHER} ... MATRIX fast Keys top: 9 cases, 1 finding(s)`,
    "FAILED",
    "",
    "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 3101 filtered out; finished in 41.20s",
  ].join("\n");
  const run = runFast("failing", failing, 101);
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /the fast matrix failed with exit 101/);
});

test("a fast run where no fast part ran fails", () => {
  const nothing = [
    "running 1 test",
    "test tests::config_matrix::the_axes_are_the_settings_both_apps_declare ... ok",
    "",
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 3102 filtered out; finished in 0.01s",
  ].join("\n");
  const run = runFast("none", nothing, 0);
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /no fast matrix part ran/);
});

test("an ignored fast part beside a passing helper test fails", () => {
  const ignored = [
    "running 2 tests",
    `test ${PART} ... ignored`,
    "test tests::config_matrix::the_axes_are_the_settings_both_apps_declare ... ok",
    "",
    "test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 3101 filtered out; finished in 0.02s",
  ].join("\n");
  const run = runFast("ignored", ignored, 0);
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /no fast matrix part ran/);
});
