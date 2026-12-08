import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, chmodSync, copyFileSync, existsSync, mkdtempSync, mkdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

process.env.GIT_CONFIG_GLOBAL = "/dev/null";
process.env.GIT_CONFIG_NOSYSTEM = "1";
process.env.ARDIA_AGENT_GUARDS = "1";

export const source = join(dirname(fileURLToPath(import.meta.url)), "guard-git");
export const root = realpathSync(mkdtempSync(join(tmpdir(), "guard-git-")));
export const shared = join(root, "shared");
export const worktree = join(root, "worktree");
export const clone = join(root, "clone");
export const linked = join(root, "linked-guard");

export function git(directory, ...args) {
  execFileSync("git", ["-C", directory, ...args], { stdio: "ignore" });
}

mkdirSync(join(shared, "scripts", "agent"), { recursive: true });
mkdirSync(join(shared, "apps"));
copyFileSync(source, join(shared, "scripts", "agent", "guard-git"));
git(shared, "init", "-q", "-b", "work");
git(shared, "add", "scripts");
git(shared, "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false", "commit", "-q", "-m", "init");
git(shared, "worktree", "add", "-q", "-b", "feature", worktree);
git(root, "clone", "-q", shared, clone);
symlinkSync(join(shared, "scripts", "agent", "guard-git"), linked);

test.after(() => rmSync(root, { recursive: true, force: true }));

export const guardOf = (checkout) => join(checkout, "scripts", "agent", "guard-git");

export function verdict(command, cwd = shared, { guard = guardOf(shared), project = shared, extraEnv = {} } = {}) {
  const env = { ...process.env, ...extraEnv };
  for (const [name, value] of Object.entries(extraEnv)) if (value === undefined) delete env[name];
  if (!("ARDIA_SKIP_PUSH_CHECKS" in extraEnv)) delete env.ARDIA_SKIP_PUSH_CHECKS;
  if (!("ARDIA_GUARD_COMMON_DIR" in extraEnv)) delete env.ARDIA_GUARD_COMMON_DIR;
  if (project === null) delete env.CLAUDE_PROJECT_DIR;
  else env.CLAUDE_PROJECT_DIR = project;
  const result = spawnSync("python3", [guard], { input: JSON.stringify({ tool_input: { command }, cwd }), encoding: "utf8", env });
  return result.status === 2 ? "blocked" : result.status === 0 ? "allowed" : `status ${result.status}: ${result.stderr}`;
}

export const agentDir = dirname(source);
export const checksScript = join(agentDir, "..", "gpui-checks.sh");
export const launcherSource = join(agentDir, "guard-launch");
export const fakeBin = join(root, "bin");
export const author = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false"];
let fixtures = 0;

mkdirSync(fakeBin, { recursive: true });
writeFileSync(join(fakeBin, "cargo"), '#!/bin/sh\necho "cargo $*" >> "${FAKE_CARGO_LOG:-/dev/null}"\n[ -z "$FAKE_CARGO_FAILS" ]\n');
chmodSync(join(fakeBin, "cargo"), 0o755);

export function quietEnv(extra = {}) {
  const env = { ...process.env, ...extra };
  for (const [name, value] of Object.entries(extra)) if (value === undefined) delete env[name];
  for (const name of ["ARDIA_SKIP_PUSH_CHECKS", "ARDIA_GUARD_COMMON_DIR", "GIT_DIR", "GIT_INDEX_FILE", "GIT_WORK_TREE", "CI"]) {
    if (!(name in extra)) delete env[name];
  }
  return env;
}

export function rustGit(directory, ...args) {
  return execFileSync("git", ["-C", directory, ...author, ...args], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "ignore"],
    env: quietEnv(),
  }).trim();
}

export function gitResult(directory, args, extra = {}) {
  return spawnSync("git", ["-C", directory, ...author, ...args], { encoding: "utf8", env: quietEnv(extra) });
}

export function write(directory, path, text) {
  mkdirSync(dirname(join(directory, path)), { recursive: true });
  writeFileSync(join(directory, path), text);
}

export function commitFile(directory, path, text) {
  mkdirSync(dirname(join(directory, path)), { recursive: true });
  appendFileSync(join(directory, path), text);
  rustGit(directory, "add", path);
  rustGit(directory, "commit", "-q", "-m", path);
}

export function rustFixture() {
  const base = join(root, `rust-${++fixtures}`);
  const tree = join(base, "tree");
  const origin = join(base, "origin.git");
  mkdirSync(join(tree, "scripts", "agent"), { recursive: true });
  copyFileSync(checksScript, join(tree, "scripts", "gpui-checks.sh"));
  mkdirSync(join(tree, "scripts", "lib"), { recursive: true });
  copyFileSync(join(agentDir, "..", "lib", "current-copy.sh"), join(tree, "scripts", "lib", "current-copy.sh"));
  copyFileSync(source, join(tree, "scripts", "agent", "guard-git"));
  copyFileSync(launcherSource, join(tree, "scripts", "agent", "guard-launch"));
  copyFileSync(join(dirname(source), "deadline"), join(tree, "scripts", "agent", "deadline"));
  copyFileSync(join(dirname(source), "guard-kill"), join(tree, "scripts", "agent", "guard-kill"));
  chmodSync(join(tree, "scripts", "agent", "guard-launch"), 0o755);
  write(tree, "Cargo.toml", "[workspace]\n");
  for (const crate of ["ardia-ui", "ardia-state"]) {
    write(tree, `crates/${crate}/Cargo.toml`, "[package]\n");
    write(tree, `crates/${crate}/src/lib.rs`, `pub fn ${crate.replace("-", "_")}() {}\n`);
  }
  write(tree, "README.md", "hi\n");
  execFileSync("git", ["init", "-q", "--bare", "-b", "main", origin], { env: quietEnv() });
  rustGit(tree, "init", "-q", "-b", "main");
  rustGit(tree, "add", ".");
  rustGit(tree, "commit", "-q", "-m", "init");
  rustGit(tree, "remote", "add", "origin", origin);
  rustGit(tree, "push", "-q", "-u", "origin", "main");
  rustGit(tree, "switch", "-q", "-c", "topic");
  return { base, tree, origin, other: join(base, "other") };
}

export function checks(directory, args, { failing = false, log } = {}) {
  const extra = { PATH: `${fakeBin}:${process.env.PATH}`, GPUI_CHECKS_HERE: "1" };
  if (failing) extra.FAKE_CARGO_FAILS = "1";
  if (log) extra.FAKE_CARGO_LOG = log;
  return spawnSync(join(directory, "scripts", "gpui-checks.sh"), args, { cwd: directory, encoding: "utf8", env: quietEnv(extra) });
}

export function passingChecks(directory, args = ["--touched", "fmt", "clippy", "test"]) {
  const result = checks(directory, args);
  assert.equal(result.status, 0, result.stderr);
  return result;
}

export const markerOf = (directory) => join(rustGit(directory, "rev-parse", "--path-format=absolute", "--git-dir"), "gpui-checks-ok");
export const push = (directory, command = "git push", options = {}) => verdict(command, directory, options);

export function blockMessage(directory, command = "git push") {
  return spawnSync("python3", [guardOf(shared)], {
    input: JSON.stringify({ tool_input: { command }, cwd: directory }),
    encoding: "utf8",
    env: quietEnv(),
  }).stderr;
}

export function mainMovesOn(fixture, label) {
  if (!existsSync(fixture.other)) execFileSync("git", ["clone", "-q", fixture.origin, fixture.other], { env: quietEnv() });
  rustGit(fixture.other, "pull", "-q", "--ff-only");
  commitFile(fixture.other, "third_party/gpui/src/lib.rs", `pub fn ${label}() {}\n`);
  commitFile(fixture.other, "Cargo.lock", `# ${label}\n`);
  commitFile(fixture.other, "crates/ardia-state/src/lib.rs", `pub fn ${label}_state() {}\n`);
  rustGit(fixture.other, "push", "-q", "origin", "HEAD:main");
  rustGit(fixture.tree, "fetch", "-q", "origin");
}

export const ciRecordOf = (directory) => join(rustGit(directory, "rev-parse", "--path-format=absolute", "--git-dir"), "gpui-checks-ci");
export const fakeGhBin = join(root, "gh-bin");
mkdirSync(fakeGhBin, { recursive: true });
writeFileSync(
  join(fakeGhBin, "gh"),
  [
    "#!/bin/sh",
    'echo "$*" >> "$FAKE_GH_DIR/calls.log"',
    'if [ "$1 $2" = "api graphql" ]; then',
    '  [ -n "${FAKE_GH_DOWN:-}${FAKE_GH_GRAPHQL_DOWN:-}" ] && { echo "Post \\"https://api.github.com/graphql\\": dial tcp: i/o timeout" >&2; exit 1; }',
    '  if [ -n "${FAKE_GH_FLAKY:-}" ] && [ ! -f "$FAKE_GH_DIR/flaked" ]; then touch "$FAKE_GH_DIR/flaked"; echo "HTTP 502: Bad Gateway (https://api.github.com/graphql)" >&2; exit 1; fi',
    '  [ -n "${FAKE_GH_GRAPHQL_LIMIT:-}" ] && { echo "gh: API rate limit already exceeded for user ID 1." >&2; exit 1; }',
    '  [ -n "${FAKE_GH_GRAPHQL:-}" ] && { cat "$FAKE_GH_DIR/graphql.json"; exit 0; }',
    "  exit 1",
    "fi",
    '[ -n "${FAKE_GH_DOWN:-}" ] && { echo \'{"message":"Bad Gateway"}\'; echo "HTTP 502: Bad Gateway (https://api.github.com/repos/x/y)" >&2; exit 1; }',
    '[ -n "${FAKE_GH_REST_LIMIT:-}" ] && { echo \'{"message":"API rate limit exceeded for user ID 1."}\'; echo "gh: API rate limit exceeded (HTTP 403)" >&2; exit 1; }',
    'case "$2" in */actions/runs/*) run="${2##*/actions/runs/}"; [ -f "$FAKE_GH_DIR/$run.json" ] && cat "$FAKE_GH_DIR/$run.json" && exit 0 ;; esac',
    "exit 1",
    "",
  ].join("\n"),
);
chmodSync(join(fakeGhBin, "gh"), 0o755);

let ciRuns = 4200;

export function ciRun(fixture, sha, { conclusion = "success", path = ".github/workflows/agent-check.yml", steps = "fmt clippy test", branch = "main", crates = "all", base } = {}) {
  const id = String(++ciRuns);
  const dir = join(fixture.base, "gh");
  mkdirSync(dir, { recursive: true });
  const title = `agent-check ${sha} slottest-1-2: scripts/gpui-checks.sh --crates ${crates} ${steps}`;
  writeFileSync(join(dir, `${id}.json`), JSON.stringify({ id: Number(id), path, event: "workflow_dispatch", conclusion, head_branch: branch, display_title: title }));
  const graphql = existsSync(join(dir, "graphql.json")) ? JSON.parse(readFileSync(join(dir, "graphql.json"), "utf8")) : { data: {} };
  graphql.data[`r${id}`] = {
    databaseId: Number(id),
    event: "workflow_dispatch",
    displayTitle: title,
    file: { path },
    checkSuite: { conclusion: conclusion.toUpperCase(), branch: { name: branch } },
  };
  writeFileSync(join(dir, "graphql.json"), JSON.stringify(graphql));
  writeFileSync(ciRecordOf(fixture.tree), `run ${id}${base ? ` base ${base}` : ""}\n`);
  return id;
}

export const ghEnv = (fixture, extra = {}) => ({ PATH: `${fakeGhBin}:${process.env.PATH}`, FAKE_GH_DIR: join(fixture.base, "gh"), AC_CI_CACHE: join(fixture.base, "ci-cache"), ...extra });
export const pushWithGh = (fixture, extra = {}) => push(fixture.tree, "git push", { extraEnv: ghEnv(fixture, extra) });
export const ghCalls = (fixture) => (existsSync(join(fixture.base, "gh", "calls.log")) ? readFileSync(join(fixture.base, "gh", "calls.log"), "utf8") : "");
export const runCacheOf = (fixture) => join(rustGit(fixture.tree, "rev-parse", "--path-format=absolute", "--git-dir"), "gpui-checks-ci-runs.json");

export function blockMessageWithGh(fixture, extra = {}) {
  return spawnSync("python3", [guardOf(shared)], {
    input: JSON.stringify({ tool_input: { command: "git push" }, cwd: fixture.tree }),
    encoding: "utf8",
    env: quietEnv(ghEnv(fixture, extra)),
  }).stderr;
}

export function guardOutput(command) {
  const result = spawnSync("python3", [guardOf(shared)], { input: JSON.stringify({ tool_input: { command }, cwd: shared }), encoding: "utf8", env: { ...process.env, CLAUDE_PROJECT_DIR: shared } });
  return { status: result.status, hint: result.stdout ? JSON.parse(result.stdout).hookSpecificOutput?.additionalContext ?? "" : "" };
}

export function githubFixtureWithCiRun(options = {}) {
  const fixture = rustFixture();
  rustGit(fixture.tree, "remote", "set-url", "origin", "https://github.com/example/ardia.git");
  commitFile(fixture.tree, "crates/ardia-ui/src/lib.rs", "pub fn on_ci() {}\n");
  fixture.run = ciRun(fixture, rustGit(fixture.tree, "rev-parse", "HEAD"), options);
  return fixture;
}

export function launch(directory, args, { command = "git status", extra = {} } = {}) {
  return spawnSync(join(directory, "scripts", "agent", "guard-launch"), args, {
    cwd: directory,
    input: JSON.stringify({ tool_input: { command }, cwd: directory }),
    encoding: "utf8",
    env: quietEnv(extra),
  });
}

export const commonOf = (directory) => rustGit(directory, "rev-parse", "--path-format=absolute", "--git-common-dir");

export const meadowScene = "apps/site/src/scripts/meadow/scene.ts";
export const meadowCopy = "packages/shaders/assets/meadow/index.html";
export const fakeMeadow = `import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
if (process.env.FAKE_MEADOW_LOG) appendFileSync(process.env.FAKE_MEADOW_LOG, process.cwd() + "\\n");
const scene = readFileSync("${meadowScene}", "utf8");
let copy = null;
try { copy = readFileSync("${meadowCopy}", "utf8"); } catch {}
if (process.argv.includes("--check")) {
  if (copy !== scene) { console.error("packages/shaders/assets/meadow is out of date (index.html): run node packages/shaders/scripts/meadow.mjs"); process.exit(1); }
} else {
  mkdirSync("packages/shaders/assets/meadow", { recursive: true });
  writeFileSync("${meadowCopy}", scene);
}
`;

export function brokenFixture(name = "broken") {
  const tree = join(root, name, "tree");
  const origin = join(root, name, "origin.git");
  write(tree, "packages/shaders/scripts/meadow.mjs", fakeMeadow);
  write(tree, meadowScene, "export const dawn = 1;\n");
  write(tree, "scripts/gpui-checks.sh", "#!/bin/sh\nexit 0\n");
  chmodSync(join(tree, "scripts", "gpui-checks.sh"), 0o644);
  write(tree, "crates/ardia-ui/src/lib.rs", "pub fn ui() {}\n");
  write(tree, ".gitignore", "node_modules\n");
  mkdirSync(join(tree, "node_modules", "esbuild"), { recursive: true });
  execFileSync("node", ["packages/shaders/scripts/meadow.mjs"], { cwd: tree });
  execFileSync("git", ["init", "-q", "--bare", "-b", "main", origin], { env: quietEnv() });
  rustGit(tree, "init", "-q", "-b", "main");
  rustGit(tree, "add", ".");
  rustGit(tree, "commit", "-q", "-m", "init");
  rustGit(tree, "remote", "add", "origin", origin);
  rustGit(tree, "push", "-q", "-u", "origin", "main");
  rustGit(tree, "switch", "-q", "-c", "topic");
  return tree;
}

export function verdictIn(tree, command = "git push") {
  const result = spawnSync("python3", [guardOf(shared)], { input: JSON.stringify({ tool_input: { command }, cwd: tree }), encoding: "utf8", env: quietEnv() });
  return { verdict: result.status === 2 ? "blocked" : result.status === 0 ? "allowed" : `status ${result.status}: ${result.stderr}`, message: result.stderr };
}

export function fixtureWithNewerChecksOnMain() {
  const fixture = rustFixture();
  const { base, tree } = fixture;
  const old = join(base, "old");
  rustGit(tree, "worktree", "add", "-q", "-b", "old-branch", old, "origin/main");
  rustGit(tree, "switch", "-q", "main");
  appendFileSync(join(tree, "scripts", "gpui-checks.sh"), ":\n");
  rustGit(tree, "commit", "-q", "-am", "newer gpui-checks");
  rustGit(tree, "push", "-q", "origin", "main");
  rustGit(tree, "switch", "-q", "topic");
  rustGit(tree, "merge", "-q", "--no-edit", "main");
  return { ...fixture, old };
}

export const sharedLines = Array.from({ length: 30 }, (_, index) => `line ${String(index + 1).padStart(2, "0")}`);

export function sharedFileFixture() {
  const fixture = rustFixture();
  const { tree } = fixture;
  rustGit(tree, "switch", "-q", "main");
  write(tree, "crates/ardia-ui/fields.txt", `${sharedLines.join("\n")}\n`);
  rustGit(tree, "add", "crates/ardia-ui/fields.txt");
  rustGit(tree, "commit", "-q", "-m", "shared fields");
  rustGit(tree, "push", "-q", "origin", "main");
  rustGit(tree, "switch", "-q", "topic");
  rustGit(tree, "merge", "-q", "--ff-only", "main");
  return fixture;
}

export function editLine(directory, number, text) {
  const file = join(directory, "crates", "ardia-ui", "fields.txt");
  const lines = readFileSync(file, "utf8").split("\n");
  lines[number - 1] = text;
  writeFileSync(file, lines.join("\n"));
}

export function mainEditsSharedLine(fixture, number, text) {
  if (!existsSync(fixture.other)) execFileSync("git", ["clone", "-q", fixture.origin, fixture.other], { env: quietEnv() });
  rustGit(fixture.other, "pull", "-q", "--ff-only");
  editLine(fixture.other, number, text);
  rustGit(fixture.other, "commit", "-q", "-am", `main edits line ${number}`);
  rustGit(fixture.other, "push", "-q", "origin", "HEAD:main");
  rustGit(fixture.tree, "fetch", "-q", "origin");
}

export function stackedFixture() {
  const fixture = rustFixture();
  const { base, tree } = fixture;
  rustGit(tree, "switch", "-q", "-c", "stack-base", "origin/main");
  commitFile(tree, "crates/ardia-state/src/lib.rs", "pub fn base_change() {}\n");
  passingChecks(tree);
  return { ...fixture, layer: join(base, "layer") };
}

export function pushBase(fixture, extraEnv = {}) {
  assert.equal(push(fixture.tree, "git push -u origin stack-base", { extraEnv }), "allowed");
  rustGit(fixture.tree, "push", "-q", "-u", "origin", "stack-base");
}

export function startLayer(fixture, stackedOn = "stack-base") {
  rustGit(fixture.tree, "worktree", "add", "-q", "-b", "layer", fixture.layer, "origin/stack-base");
  if (stackedOn) rustGit(fixture.layer, "config", "branch.layer.ardiaBase", stackedOn);
  commitFile(fixture.layer, "crates/ardia-ui/src/lib.rs", "pub fn layer_change() {}\n");
}

export const recordedBase = (directory) => readFileSync(markerOf(directory), "utf8").match(/^base (\S+)$/m)[1];

export function prePushStatus(directory, localRef) {
  const head = rustGit(directory, "rev-parse", "HEAD");
  return spawnSync("python3", [guardOf(shared), "--pre-push", "origin"], {
    cwd: directory,
    input: `${localRef} ${head} refs/heads/layer ${"0".repeat(40)}\n`,
    encoding: "utf8",
    env: quietEnv(),
  }).status;
}

export const guardsOff = { ARDIA_AGENT_GUARDS: undefined };

export function prePushRun(directory, extra = {}) {
  const head = rustGit(directory, "rev-parse", "HEAD");
  return spawnSync("python3", [guardOf(shared), "--pre-push", "origin"], {
    cwd: directory,
    input: `refs/heads/${rustGit(directory, "branch", "--show-current")} ${head} refs/heads/opt-in-probe ${"0".repeat(40)}\n`,
    encoding: "utf8",
    env: quietEnv(extra),
  });
}

export function guardVerdictIn(directory, command, extra = {}) {
  const result = spawnSync("python3", [guardOf(shared)], { input: JSON.stringify({ tool_input: { command }, cwd: directory }), encoding: "utf8", env: quietEnv(extra) });
  return result.status === 2 ? "blocked" : result.status === 0 ? "allowed" : `status ${result.status}: ${result.stderr}`;
}
