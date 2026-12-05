import assert from "node:assert/strict";
import { execFile, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

const execute = promisify(execFile);
const ciStatus = join(dirname(fileURLToPath(import.meta.url)), "ci-status");
const code = createHash("sha1").update(readFileSync(ciStatus)).digest("hex").slice(0, 12);
const cacheOf = (env) => join(env.AC_CI_CACHE, `example--repo@${code}`);
const scratch = mkdtempSync(join(tmpdir(), "ci-status-test-"));
test.after(() => rmSync(scratch, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 }));
const bin = join(scratch, "bin");
mkdirSync(bin);
writeFileSync(
  join(bin, "gh"),
  `#!/bin/bash
echo "$*" >> "$FAKE_GH_LOG"
[ -z "$FAKE_GH_PARENT_LOG" ] || echo "$PPID" >> "$FAKE_GH_PARENT_LOG"
[ -n "$FAKE_GH_DOWN" ] && { echo "\${FAKE_GH_DOWN_MESSAGE:-HTTP 403: API rate limit exceeded}" >&2; exit 1; }
[ -n "$FAKE_GH_SLOW" ] && sleep "$FAKE_GH_SLOW"
case "$*" in "api graphql"*) [ -n "$FAKE_GH_GRAPHQL_DOWN" ] && { echo "gh: API rate limit already exceeded for user ID 1." >&2; exit 1; } ;; esac
[ "$*" = "api rate_limit" ] && { echo '{"resources":{"core":{"remaining":4000,"reset":0},"graphql":{"remaining":0,"reset":'$(( $(date +%s) + 3600 ))'}}}'; exit 0; }
case "$*" in
  "api graphql"*"repo:other/repo"*) cat "$FAKE_GRAPHQL_OTHER" ;;
  "api graphql"*) cat "$FAKE_GRAPHQL" ;;
  *"actions/runs?per_page=50") cat "$FAKE_RUNS" ;;
  *"actions/runs/"[0-9]*) [ -n "$FAKE_GH_RUN_LIMIT" ] && { echo "gh: API rate limit exceeded for user ID 1. (HTTP 403)" >&2; exit 1; }; last=\${@: -1}; id=\${last##*/}; [ -f "$FAKE_DIR/run-$id.json" ] && cat "$FAKE_DIR/run-$id.json" || exit 1 ;;
  *) exit 1 ;;
esac
`,
);
chmodSync(join(bin, "gh"), 0o755);

const counts = (pairs) => pairs.map(([state, count]) => ({ state, count }));
function writeJson(file, value) {
  const staging = `${file}.tmp`;
  writeFileSync(staging, JSON.stringify(value));
  renameSync(staging, file);
}

function pr(number, { state = "PENDING", checks = [["build", "IN_PROGRESS", null]], threads = [], more = false, moreThreads = false, title = `PR ${number}`, head = `${number}`.padEnd(40, "a"), fork = false, branch = `branch-${number}` } = {}) {
  const nodes = checks.map(([name, status, conclusion, at = "2026-11-30T20:00:00Z", workflow = "CI"]) => ({
    __typename: "CheckRun",
    name,
    status,
    conclusion,
    detailsUrl: `https://example.invalid/${name}`,
    startedAt: at,
    completedAt: status === "COMPLETED" ? at : null,
    checkSuite: { workflowRun: { workflow: { name: workflow } } },
  }));
  const tally = {};
  for (const node of nodes) {
    const key = node.status === "COMPLETED" ? node.conclusion : node.status;
    tally[key] = (tally[key] ?? 0) + 1;
  }
  return {
    number,
    title,
    headRefName: branch,
    isCrossRepository: fork,
    headRefOid: head,
    mergeStateStatus: "UNKNOWN",
    updatedAt: "2026-11-30T20:00:00Z",
    statusCheckRollup: { state, contexts: { checkRunCountsByState: counts(Object.entries(tally)), statusContextCountsByState: [], pageInfo: { hasNextPage: more }, nodes } },
    reviewThreads: { pageInfo: { hasNextPage: moreThreads }, nodes: threads.map((isResolved) => ({ isResolved })) },
  };
}

function fixture(t) {
  const dir = mkdtempSync(join(scratch, "case-"));
  const env = {
    ...process.env,
    PATH: `${bin}:${process.env.PATH}`,
    AC_CI_CACHE: join(dir, "cache"),
    AC_CI_REPO: "example/repo",
    AC_CI_POLL: "1",
    AC_CI_IDLE_EXIT: "4",
    AC_CI_SETTLE: "0",
    FAKE_DIR: dir,
    FAKE_GH_LOG: join(dir, "gh.log"),
    FAKE_GRAPHQL: join(dir, "graphql.json"),
    FAKE_GRAPHQL_OTHER: join(dir, "graphql-other.json"),
    FAKE_RUNS: join(dir, "runs.json"),
  };
  const setPrsIn = (file, prs) =>
    writeJson(
      file,
      {
        data: {
          rateLimit: { cost: 1, remaining: 4999 },
          recent: { nodes: prs },
          repository: Object.fromEntries(prs.map((p) => [`w${p.number}`, p])),
        },
      },
    );
  const setPrs = (...prs) => setPrsIn(env.FAKE_GRAPHQL, prs);
  const setRuns = (...runs) => writeJson(env.FAKE_RUNS, { workflow_runs: runs });
  const run = (args, extra = {}, cwd = undefined) => spawnSync(ciStatus, args, { env: { ...env, ...extra }, encoding: "utf8", timeout: 60_000, cwd });
  const calls = () => (existsSync(env.FAKE_GH_LOG) ? readFileSync(env.FAKE_GH_LOG, "utf8").split("\n").filter(Boolean) : []);
  t.after(() => rmSync(env.AC_CI_CACHE, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 }));
  setPrs(pr(7));
  setRuns({ id: 900, name: "Agent check", path: ".github/workflows/agent-check.yml", display_title: "agent-check x", status: "completed", conclusion: "success", event: "workflow_dispatch", head_branch: "main", html_url: "https://example.invalid/runs/900" });
  return { env, dir, setPrs, setPrsIn, setRuns, run, calls };
}

async function until(check, ms, what) {
  const deadline = Date.now() + ms;
  while (Date.now() < deadline) {
    if (check()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`timed out waiting for ${what}`);
}

const graphqlCalls = (lines) => lines.filter((line) => line.startsWith("api graphql")).length;

test("ten readers at once start one poller, and readers never call GitHub themselves", { timeout: 60_000 }, async (t) => {
  const { env, dir, calls } = fixture(t);
  const parentLog = join(dir, "gh-parents.log");
  const readerPids = new Set();
  const githubParents = () => {
    if (!existsSync(parentLog)) return new Set();
    return new Set(readFileSync(parentLog, "utf8").trim().split(/\s+/).map(Number).filter((pid) => Number.isSafeInteger(pid) && pid > 1));
  };
  t.after(() => {
    for (const pid of githubParents()) {
      if (readerPids.has(pid)) continue;
      try {
        process.kill(pid);
      } catch (error) {
        if (error.code !== "ESRCH") throw error;
      }
    }
  });
  const read = async () => {
    const result = execute(ciStatus, ["7"], {
      env: { ...env, AC_CI_POLL: "120", AC_CI_IDLE_EXIT: "120", FAKE_GH_PARENT_LOG: parentLog },
      signal: t.signal,
    });
    readerPids.add(result.child.pid);
    const { stdout } = await result;
    assert.match(stdout, /^#7 PR 7/);
  };
  await Promise.all(Array.from({ length: 10 }, read));
  const afterReaders = calls();
  assert.equal(graphqlCalls(afterReaders), 1, "one poller makes the initial GraphQL call");
  const parents = githubParents();
  assert.equal(parents.size, 1, "one process makes all initial GitHub calls");
  assert.ok([...parents].every((pid) => !readerPids.has(pid)), "GitHub calls come from the poller");
  for (let i = 0; i < 5; i++) await read();
  assert.deepEqual(calls(), afterReaders, "a fresh cache answers without a GitHub call");
});

test("--wait returns when the PR turns green, and exits 1 when it turns red instead", async (t) => {
  const { env, setPrs, calls } = fixture(t);
  const waiter = spawn(ciStatus, ["--wait", "7", "--until", "green", "--deadline", "30"], { env, stdio: ["ignore", "pipe", "pipe"] });
  const exited = new Promise((resolve) => waiter.on("exit", resolve));
  await until(() => graphqlCalls(calls()) >= 2, 20_000, "the poller to see the pending PR twice");
  setPrs(pr(7, { state: "SUCCESS", checks: [["build", "COMPLETED", "SUCCESS"]] }));
  assert.equal(await exited, 0);
  setPrs(pr(8, { state: "FAILURE", checks: [["build", "COMPLETED", "FAILURE"]] }));
  const red = spawnSync(ciStatus, ["--wait", "8", "--until", "green", "--deadline", "30"], { env, encoding: "utf8", timeout: 60_000 });
  assert.equal(red.status, 1, red.stderr);
  assert.match(red.stdout, /failure\s+CI \/ build/);
});

test("a cancelled duplicate of a check that also passed isn't a failure; a real failure is", (t) => {
  const { setPrs, run } = fixture(t);
  setPrs(
    pr(7, { state: "FAILURE", checks: [["linked-issue", "COMPLETED", "CANCELLED"], ["linked-issue", "COMPLETED", "SUCCESS"], ["build", "COMPLETED", "SUCCESS"]], threads: [false, true] }),
    pr(8, { state: "FAILURE", checks: [["linked-issue", "COMPLETED", "SUCCESS"], ["clippy", "COMPLETED", "FAILURE"]] }),
  );
  const green = run(["7"]);
  assert.match(green.stdout, /, green, /);
  assert.match(green.stdout, /unresolved threads: 1/);
  assert.match(run(["8"]).stdout, /, red, /);
});

test("each check counts by its latest result per workflow: a later failure isn't hidden by an earlier pass", (t) => {
  const { setPrs, run } = fixture(t);
  setPrs(
    pr(7, { state: "FAILURE", checks: [["build", "COMPLETED", "SUCCESS", "2026-11-30T20:00:00Z"], ["build", "COMPLETED", "FAILURE", "2026-11-30T20:05:00Z"]] }),
    pr(8, { state: "SUCCESS", checks: [["build", "COMPLETED", "FAILURE", "2026-11-30T20:00:00Z"], ["build", "COMPLETED", "SUCCESS", "2026-11-30T20:05:00Z"]] }),
    pr(9, { state: "FAILURE", checks: [["gate", "COMPLETED", "SUCCESS", "2026-11-30T20:05:00Z", "GPUI"], ["gate", "COMPLETED", "FAILURE", "2026-11-30T20:00:00Z", "iOS"]] }),
    pr(10, { state: "FAILURE", checks: [["build", "COMPLETED", "CANCELLED"]] }),
  );
  assert.match(run(["7"]).stdout, /, red, /, "a failure after a pass");
  assert.match(run(["8"]).stdout, /, green, /, "a pass after a failure");
  assert.match(run(["9"]).stdout, /, red, /, "same job name in two workflows stays apart");
  assert.match(run(["10"]).stdout, /, red, /, "a lone cancelled check");
});

test("a PR with more checks or threads than one page is never green from the partial list", (t) => {
  const { setPrs, run } = fixture(t);
  setPrs(pr(7, { state: "PENDING", checks: [["build", "COMPLETED", "SUCCESS"]], more: true, threads: [true], moreThreads: true }));
  const shown = run(["7"]).stdout;
  assert.match(shown, /, pending, /);
  assert.match(shown, /unresolved threads: 0\+/);
});

test("clones of different repositories keep separate caches", (t) => {
  const { setPrs, setPrsIn, env, run } = fixture(t);
  setPrs(pr(7, { title: "ours" }));
  setPrsIn(env.FAKE_GRAPHQL_OTHER, [pr(7, { title: "theirs" })]);
  assert.match(run(["7"]).stdout, /^#7 ours/);
  assert.match(run(["7"], { AC_CI_REPO: "other/repo" }).stdout, /^#7 theirs/);
  assert.match(run(["7"]).stdout, /^#7 ours/);
});

test("a cache left behind by a poller that died is refreshed, never read as current", (t) => {
  const { env, setPrs, run } = fixture(t);
  const stale = cacheOf(env);
  mkdirSync(stale, { recursive: true });
  const old = Date.now() / 1000 - 3600;
  writeJson(join(stale, "status.json"), { repo: "example/repo", fetched_at: old, errors: [], runs: {}, prs: { 7: { number: 7, head: "x", rollup: "SUCCESS", counts: {}, checks: [], detailed_at: old, fetched_at: old } } });
  setPrs(pr(7, { state: "FAILURE", checks: [["build", "COMPLETED", "FAILURE"]] }));
  const result = run(["--wait", "7", "--until", "green", "--deadline", "30"]);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /, red, /);
});

test("a poller still running from other code never answers this copy's readers", async (t) => {
  const { env, setPrs, run } = fixture(t);
  const now = Date.now() / 1000;
  const fresh = { repo: "example/repo", fetched_at: now, errors: [], runs: {}, prs: { 7: { number: 7, head: pr(7).headRefOid, rollup: "SUCCESS", counts: { success: 1 }, checks: [], detailed_at: now, fetched_at: now } } };
  const others = [join(env.AC_CI_CACHE, "example--repo"), join(env.AC_CI_CACHE, "example--repo@000000000000")];
  const holders = others.map((other) => {
    mkdirSync(other, { recursive: true });
    writeJson(join(other, "status.json"), fresh);
    const lock = join(other, "poller.lock");
    writeFileSync(lock, "");
    return spawn("python3", ["-c", "import fcntl, sys, time; f = open(sys.argv[1]); fcntl.flock(f, fcntl.LOCK_EX); print('held', flush=True); time.sleep(60)", lock], { stdio: ["ignore", "pipe", "ignore"] });
  });
  t.after(() => holders.forEach((holder) => holder.kill()));
  await Promise.all(holders.map((holder) => new Promise((resolve) => holder.stdout.once("data", resolve))));
  setPrs(pr(7, { state: "FAILURE", checks: [["build", "COMPLETED", "FAILURE"]] }));
  const result = run(["--wait", "7", "--until", "green", "--deadline", "30"]);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /, red, /);
});

test("readers queued behind other watched runs wait for their turn instead of giving up", async (t) => {
  const { env, dir } = fixture(t);
  const ids = Array.from({ length: 12 }, (_, i) => 301 + i);
  for (const id of ids) {
    writeJson(join(dir, `run-${id}.json`), { id, path: ".github/workflows/agent-check.yml", status: "completed", conclusion: "success", display_title: `old ${id}` });
  }
  const waits = ids.map(
    (id) =>
      new Promise((resolve) => {
        const child = spawn(ciStatus, ["--run", String(id), "--wait", "--deadline", "60"], { env: { ...env, AC_CI_POLL: "2", AC_CI_OLD_RUNS_PER_POLL: "1" }, stdio: "ignore" });
        child.on("exit", resolve);
      }),
  );
  assert.deepEqual(await Promise.all(waits), ids.map(() => 0), "every queued reader got its answer, none gave up with 2");
});

test("check details that are no longer current don't override a fresh summary", (t) => {
  const { env, setPrs, run } = fixture(t);
  const cache = cacheOf(env);
  mkdirSync(cache, { recursive: true });
  const now = Date.now() / 1000;
  setPrs(pr(5, { state: "FAILURE", checks: [["build", "COMPLETED", "FAILURE"]] }));
  writeJson(join(cache, "status.json"), { repo: "example/repo", fetched_at: now, errors: [], runs: {}, prs: { 5: { number: 5, head: pr(5).headRefOid, rollup: "FAILURE", counts: { failure: 1 }, checks: [{ workflow: "CI", name: "build", state: "SUCCESS", at: "" }], detailed_at: now - 3600, fetched_at: now } } });
  const listed = run([], { AC_CI_POLL: "600" });
  assert.match(listed.stdout, /#5\s+red/);
});

test("a STALE check is never green", (t) => {
  const { setPrs, run } = fixture(t);
  setPrs(pr(7, { state: "SUCCESS", checks: [["build", "COMPLETED", "SUCCESS"], ["lint", "COMPLETED", "STALE"]] }));
  assert.match(run(["7"]).stdout, /, red, /);
});

test("a watched old run survives the 400-run cap, and one failed lookup doesn't stop another reader", async (t) => {
  const { env, dir, setRuns } = fixture(t);
  setRuns(...Array.from({ length: 401 }, (_, i) => ({ id: 10_000 + i, path: ".github/workflows/gpui.yml", status: "completed", conclusion: "success" })));
  writeJson(join(dir, "run-5.json"), { id: 5, path: ".github/workflows/agent-check.yml", status: "completed", conclusion: "success", display_title: "old" });
  const ask = (id) =>
    new Promise((resolve) => {
      const child = spawn(ciStatus, ["--run", String(id), "--wait", "--deadline", "40"], { env: { ...env, AC_CI_POLL: "2", AC_CI_OLD_RUNS_PER_POLL: "1" }, stdio: "ignore" });
      child.on("exit", resolve);
    });
  const [missing, kept] = await Promise.all([ask(4), ask(5)]);
  assert.equal(kept, 0, "the run that exists is answered although run 4's lookup keeps failing and sorts first");
  assert.equal(missing, 2, "the run whose lookup failed gets no answer");
});

for (const counted of [false, true]) test(`a wait whose run a running poller never refreshes falls back with 2 instead of hanging to its deadline${counted ? " (a poller that counts its polls, from a cold cache)" : ""}`, async (t) => {
  const { env } = fixture(t);
  const cache = cacheOf(env);
  mkdirSync(cache, { recursive: true });
  const stuckPoller = spawn(
    "python3",
    [
      "-c",
      `import fcntl, json, os, sys, time
cache = sys.argv[1]
lock = open(os.path.join(cache, "poller.lock"), "a")
fcntl.flock(lock, fcntl.LOCK_EX)
deadline = time.time() + 40
count = 0
while time.time() < deadline:
    count += 1
    if sys.argv[2] == "counted" and count <= 4:
        time.sleep(0.5)
        continue
    status = {"repo": "example/repo", "fetched_at": time.time(), "errors": [], "failed": [], "prs": {}, "runs": {}}
    if sys.argv[2] == "counted":
        status["poll"] = count - 4
    open(os.path.join(cache, "status.json.tmp"), "w").write(json.dumps(status))
    os.replace(os.path.join(cache, "status.json.tmp"), os.path.join(cache, "status.json"))
    time.sleep(0.5)`,
      cache,
      counted ? "counted" : "plain",
    ],
    { stdio: "ignore" },
  );
  t.after(() => stuckPoller.kill("SIGKILL"));
  await until(() => existsSync(join(cache, counted ? "poller.lock" : "status.json")), 10_000, "the stuck poller to start");
  const started = Date.now();
  const result = spawnSync(ciStatus, ["--run", "777", "--wait", "--deadline", "120"], { env: { ...env, AC_CI_POLL: "1" }, encoding: "utf8", timeout: 60_000 });
  assert.equal(result.status, 2, result.stderr);
  assert.match(result.stderr, /never refreshed run 777; ask GitHub instead/);
  assert.ok(Date.now() - started < 30_000, `took ${Date.now() - started} ms`);
});

test("while GitHub's API limit is spent, a wait keeps waiting instead of falling back, and a plain read says when to retry", (t) => {
  const { run, calls } = fixture(t);
  const waited = run(["--run", "900", "--wait", "--deadline", "8"], { FAKE_GH_DOWN: "1" });
  assert.equal(waited.status, 124, `a wait rides out the limit to its deadline, not exit 2: ${waited.stderr}`);
  const plain = run(["7"], { FAKE_GH_DOWN: "1" });
  assert.equal(plain.status, 2);
  assert.match(plain.stderr, /API limit is spent until \d\d:\d\d/);
  const graphql = calls().filter((line) => line.startsWith("api graphql")).length;
  assert.ok(graphql <= 2, `the poller paused instead of polling into the limit (${graphql} GraphQL calls)`);
});

test("a spent GraphQL limit leaves REST polling running: a run wait still sees its run finish", (t) => {
  const { run, setRuns, calls } = fixture(t);
  setRuns({ id: 900, path: ".github/workflows/agent-check.yml", status: "in_progress", conclusion: null, display_title: "x" });
  const first = run(["--run", "900"], { FAKE_GH_GRAPHQL_DOWN: "1" });
  assert.equal(first.status, 0, first.stderr);
  setRuns({ id: 900, path: ".github/workflows/agent-check.yml", status: "completed", conclusion: "success", display_title: "x" });
  const done = run(["--run", "900", "--wait", "--deadline", "30"], { FAKE_GH_GRAPHQL_DOWN: "1" });
  assert.equal(done.status, 0, done.stderr);
  assert.match(done.stdout, /run 900 success/);
  const graphql = calls().filter((line) => line.startsWith("api graphql")).length;
  assert.ok(graphql <= 1, `GraphQL is left alone once its limit is known spent (${graphql} calls)`);
  const pr = run(["7"], { FAKE_GH_GRAPHQL_DOWN: "1" });
  assert.equal(pr.status, 2);
  assert.match(pr.stderr, /API limit is spent until/);
});

test("a REST limit hit on one older run's lookup is ridden out, not answered with 2", (t) => {
  const { run } = fixture(t);
  const waited = run(["--run", "123", "--wait", "--deadline", "8"], { FAKE_GH_RUN_LIMIT: "1" });
  assert.equal(waited.status, 124, `a wait rides out the limit to its deadline, not exit 2: ${waited.stderr}`);
});

test("a wait on the PR checked out here waits for this checkout's HEAD, never the previous head's result", async (t) => {
  const { env, dir, setPrs, run } = fixture(t);
  const checkout = join(dir, "checkout");
  mkdirSync(checkout);
  const git = (...args) => spawnSync("git", ["-C", checkout, "-c", "user.name=t", "-c", "user.email=t@t", ...args], { encoding: "utf8" }).stdout.trim();
  git("init", "-q", "-b", "branch-7");
  git("commit", "-q", "--allow-empty", "-m", "pushed");
  const pushed = git("rev-parse", "HEAD");
  setPrs(pr(7, { state: "SUCCESS", checks: [["build", "COMPLETED", "SUCCESS"]] }));
  const early = run(["--wait", "7", "--until", "green", "--deadline", "4"], {}, checkout);
  assert.equal(early.status, 124, "the old head's green result is not an answer");
  assert.match(early.stderr, /not the head waited for/);
  const waiter = spawn(ciStatus, ["--wait", "7", "--until", "green", "--deadline", "30"], { env, cwd: checkout, stdio: ["ignore", "pipe", "pipe"] });
  let out = "";
  waiter.stdout.on("data", (chunk) => (out += chunk));
  const exited = new Promise((resolve) => waiter.on("exit", resolve));
  setPrs(pr(7, { state: "PENDING", head: pushed, checks: [["build", "IN_PROGRESS", null]] }));
  await until(() => readFileSync(join(cacheOf(env), "status.json"), "utf8").includes(pushed), 15_000, "the poller to see the pushed head");
  setPrs(pr(7, { state: "SUCCESS", head: pushed, checks: [["build", "COMPLETED", "SUCCESS"]] }));
  assert.equal(await exited, 0);
  assert.match(out, new RegExp(`head ${pushed.slice(0, 12)}`));
});

test("a fork PR with the same branch name, or a checkout tracking a local branch, picks the right head", (t) => {
  const { dir, setPrs, run } = fixture(t);
  const checkout = join(dir, "checkout");
  mkdirSync(checkout);
  const git = (...args) => spawnSync("git", ["-C", checkout, "-c", "user.name=t", "-c", "user.email=t@t", ...args], { encoding: "utf8" }).stdout.trim();
  git("init", "-q", "-b", "main");
  git("commit", "-q", "--allow-empty", "-m", "local");
  setPrs(pr(7, { state: "SUCCESS", fork: true, branch: "main", checks: [["build", "COMPLETED", "SUCCESS"]] }));
  const fork = run(["--wait", "7", "--until", "green", "--deadline", "20"], {}, checkout);
  assert.equal(fork.status, 0, `a fork's main isn't this checkout's main: ${fork.stderr}`);
  git("branch", "feature/topic");
  git("switch", "-q", "-c", "work");
  git("config", "branch.work.remote", ".");
  git("config", "branch.work.merge", "refs/heads/feature/topic");
  setPrs(pr(8, { state: "SUCCESS", branch: "feature/topic", checks: [["build", "COMPLETED", "SUCCESS"]] }));
  const tracked = run(["--wait", "8", "--until", "green", "--deadline", "4"], {}, checkout);
  assert.equal(tracked.status, 124, "a checkout tracking the PR's branch waits for its own HEAD");
  assert.match(tracked.stderr, /not the head waited for/);
});

test("an older poller's records: first sight counts from the reader's first look, and a missing fork flag isn't 'not a fork'", async (t) => {
  const { env, dir, run } = fixture(t);
  const cache = cacheOf(env);
  mkdirSync(cache, { recursive: true });
  const checkout = join(dir, "checkout");
  mkdirSync(checkout);
  const git = (...args) => spawnSync("git", ["-C", checkout, "-c", "user.name=t", "-c", "user.email=t@t", ...args], { encoding: "utf8" }).stdout.trim();
  git("init", "-q", "-b", "branch-7");
  git("commit", "-q", "--allow-empty", "-m", "local");
  const holder = spawn(
    "python3",
    [
      "-c",
      `import fcntl, json, os, sys, time
cache = sys.argv[1]
lock = open(os.path.join(cache, "poller.lock"), "a")
fcntl.flock(lock, fcntl.LOCK_EX)
started = time.time()
while time.time() < started + 40:
    now = time.time()
    state = "SUCCESS" if now - started > 3 else "PENDING"
    entry = {"number": 7, "branch": "branch-7", "head": "7" * 40, "rollup": state, "counts": {state.lower(): 1}, "checks": [{"workflow": "CI", "name": "build", "state": state, "at": ""}], "detailed_at": now, "fetched_at": now}
    status = {"repo": "example/repo", "fetched_at": now, "errors": [], "failed": [], "poll": int(now - started) + 1, "runs": {}, "prs": {"7": entry}}
    open(os.path.join(cache, "s.tmp"), "w").write(json.dumps(status))
    os.replace(os.path.join(cache, "s.tmp"), os.path.join(cache, "status.json"))
    time.sleep(0.5)`,
      cache,
    ],
    { stdio: "ignore" },
  );
  t.after(() => holder.kill("SIGKILL"));
  await until(() => existsSync(join(cache, "status.json")), 10_000, "the older poller to write");
  const result = run(["--wait", "7", "--until", "green", "--deadline", "25"], { AC_CI_SETTLE: "5", AC_CI_POLL: "1" }, checkout);
  assert.equal(result.status, 0, `the head first read while pending settles from that read, and a record without the fork flag takes the fetched-after-start path: ${result.stderr}`);
});

test("a wait on a PR not checked out here trusts only checks fetched after it started", (t) => {
  const { env, setPrs, run } = fixture(t);
  const cache = cacheOf(env);
  mkdirSync(cache, { recursive: true });
  const now = Date.now() / 1000;
  writeJson(join(cache, "status.json"), { repo: "example/repo", fetched_at: now, errors: [], failed: [], poll: 1, runs: {}, prs: { 7: { number: 7, branch: "branch-7", head: pr(7).headRefOid, rollup: "SUCCESS", counts: { success: 1 }, checks: [{ workflow: "CI", name: "build", state: "SUCCESS", at: "" }], detailed_at: now - 1, fetched_at: now } } });
  setPrs(pr(7, { state: "FAILURE", checks: [["build", "COMPLETED", "FAILURE"]] }));
  const result = run(["--wait", "7", "--until", "green", "--deadline", "30"]);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /, red, /);
});

test("a new head isn't green until its checks have had time to register", async (t) => {
  const { setPrs, run } = fixture(t);
  setPrs(pr(7, { state: "SUCCESS", checks: [["which checks run", "COMPLETED", "SKIPPED"]] }));
  const early = run(["--wait", "7", "--until", "green", "--deadline", "4"], { AC_CI_SETTLE: "60" });
  assert.equal(early.status, 124, "a head seen for seconds, with one skipped check, isn't green yet");
  const settled = run(["--wait", "7", "--until", "green", "--deadline", "20"], { AC_CI_SETTLE: "3" });
  assert.equal(settled.status, 0, settled.stderr);
});

test("checks fetched before the settle period ends, or from a poller that doesn't record first sight, aren't green yet", async (t) => {
  const { env, run } = fixture(t);
  const cache = cacheOf(env);
  mkdirSync(cache, { recursive: true });
  const now = Date.now() / 1000;
  const entry = (extra) => ({ number: 7, branch: "branch-7", head: pr(7).headRefOid, rollup: "SUCCESS", counts: { success: 1 }, checks: [{ workflow: "CI", name: "build", state: "SUCCESS", at: "" }], ...extra });
  const holder = spawn("python3", ["-c", "import fcntl, sys, time; f = open(sys.argv[1], 'a'); fcntl.flock(f, fcntl.LOCK_EX); print('held', flush=True); time.sleep(30)", join(cache, "poller.lock")], { stdio: ["ignore", "pipe", "ignore"] });
  t.after(() => holder.kill("SIGKILL"));
  await new Promise((resolve) => holder.stdout.once("data", resolve));
  for (const [label, prs] of [
    ["fetched 60 s after first sight", { 7: entry({ head_seen_at: now - 200, detailed_at: now - 140, fetched_at: now - 1 }) }],
    ["no first-sight record", { 7: entry({ detailed_at: now - 1, fetched_at: now - 1 }) }],
  ]) {
    writeJson(join(cache, "status.json"), { repo: "example/repo", fetched_at: now, errors: [], failed: [], poll: 1, runs: {}, prs });
    const result = run(["7"], { AC_CI_SETTLE: "120", AC_CI_POLL: "600" });
    assert.match(result.stdout, /, pending, /, label);
  }
});

test("an answer to a request sent before the wait began doesn't count as fetched after it", async (t) => {
  const { env, run } = fixture(t);
  const cache = cacheOf(env);
  mkdirSync(cache, { recursive: true });
  const holder = spawn("python3", ["-c", "import fcntl, sys, time; f = open(sys.argv[1], 'a'); fcntl.flock(f, fcntl.LOCK_EX); print('held', flush=True); time.sleep(30)", join(cache, "poller.lock")], { stdio: ["ignore", "pipe", "ignore"] });
  t.after(() => holder.kill("SIGKILL"));
  await new Promise((resolve) => holder.stdout.once("data", resolve));
  const later = Date.now() / 1000 + 3;
  const old = { number: 7, branch: "branch-7", cross_repo: false, head: pr(7).headRefOid, rollup: "SUCCESS", counts: { success: 1 }, checks: [{ workflow: "CI", name: "build", state: "SUCCESS", at: "" }], head_seen_at: later - 600, requested_at: later - 600, detailed_at: later, fetched_at: later };
  writeJson(join(cache, "status.json"), { repo: "example/repo", fetched_at: later, errors: [], failed: [], poll: 1, runs: {}, prs: { 7: old } });
  const result = run(["--wait", "7", "--until", "green", "--deadline", "4"], { AC_CI_POLL: "600" });
  assert.equal(result.status, 124, "the answer to an old request isn't fresh for this wait");
});

test("one --deadline covers the first read too", (t) => {
  const { run } = fixture(t);
  const started = Date.now();
  const late = run(["--wait", "7", "--until", "green", "--deadline", "2"], { FAKE_GH_SLOW: "8" });
  assert.equal(late.status, 124, late.stderr);
  assert.ok(Date.now() - started < 5000, `returned after ${Date.now() - started} ms`);
});

test("a run is read from the cache, and an older one is fetched once it's watched", (t) => {
  const { dir, run, calls } = fixture(t);
  const recent = run(["--run", "900"]);
  assert.equal(recent.status, 0, recent.stderr);
  assert.match(recent.stdout, /run 900 success \.github\/workflows\/agent-check\.yml/);
  writeJson(join(dir, "run-123.json"), { id: 123, name: "Agent check", path: ".github/workflows/agent-check.yml", status: "in_progress", conclusion: null, display_title: "old" });
  const older = run(["--run", "123"]);
  assert.equal(older.status, 0, older.stderr);
  assert.match(older.stdout, /run 123 in_progress/);
  writeJson(join(dir, "run-123.json"), { id: 123, path: ".github/workflows/agent-check.yml", status: "completed", conclusion: "failure", display_title: "old" });
  const done = run(["--run", "123", "--wait", "--deadline", "30"]);
  assert.equal(done.status, 1, "a run that didn't succeed ends the wait with 1");
  assert.match(done.stdout, /run 123 failure/);
  assert.ok(calls().some((line) => line.endsWith("actions/runs/123")));
});

test("a wait gives up with 124 at its deadline, and an unreachable GitHub answers 2", (t) => {
  const { run } = fixture(t);
  const late = run(["--wait", "7", "--until", "green", "--deadline", "3"]);
  assert.equal(late.status, 124, late.stderr);
  const down = fixture(t);
  const failed = down.run(["7"], { FAKE_GH_DOWN: "1", FAKE_GH_DOWN_MESSAGE: "dial tcp: connection refused" });
  assert.equal(failed.status, 2);
  assert.match(failed.stderr, /no fresh answer for #7 \(graphql: dial tcp: connection refused; runs: dial tcp: connection refused/);
});
