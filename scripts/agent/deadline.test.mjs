import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const deadline = join(dirname(fileURLToPath(import.meta.url)), "deadline");
const scratch = mkdtempSync(join(tmpdir(), "deadline-test-"));
test.after(() => rmSync(scratch, { recursive: true, force: true }));

const alive = (pid) => spawnSync("kill", ["-0", String(pid)]).status === 0;
const settle = (ms) => spawnSync("sleep", [String(ms / 1000)]);

const helperScript = (pidFile) => `sleep 30 & echo $! > ${pidFile}; ${"$"}{EXIT_AFTER:-sleep 30}`;

test("at the deadline the command and the helpers it left behind are stopped, with exit 124", () => {
  const pidFile = join(scratch, "deadline.pid");
  const started = Date.now();
  const run = spawnSync(deadline, ["--timeout", "1", "--", "bash", "-c", helperScript(pidFile)], { encoding: "utf8" });
  assert.equal(run.status, 124);
  assert.match(run.stderr, /stopped bash and everything it started at the 1 s deadline/);
  assert.ok(Date.now() - started < 8000);
  settle(300);
  assert.equal(alive(Number(readFileSync(pidFile, "utf8"))), false);
});

test("at the deadline a helper that moved to its own process group, as swiftpm-testing-helper does, is stopped too", () => {
  const pidFile = join(scratch, "own-group.pid");
  const started = Date.now();
  const run = spawnSync(deadline, ["--timeout", "1", "--", "bash", "-c", `perl -e 'setpgrp(0, 0); sleep 30' & echo $! > ${pidFile}; sleep 30`], { encoding: "utf8" });
  assert.equal(run.status, 124);
  assert.ok(Date.now() - started < 8000, `took ${Date.now() - started} ms`);
  settle(300);
  assert.equal(alive(Number(readFileSync(pidFile, "utf8"))), false);
});

test("a helper in its own process group is stopped when its parent exits on its own", () => {
  const pidFile = join(scratch, "own-group-exit.pid");
  const started = Date.now();
  const run = spawnSync(deadline, ["--timeout", "60", "--", "bash", "-c", `perl -e 'setpgrp(0, 0); sleep 30' & echo $! > ${pidFile}; exit 5`], { encoding: "utf8" });
  assert.equal(run.status, 5);
  assert.ok(Date.now() - started < 8000, `took ${Date.now() - started} ms`);
  settle(300);
  assert.equal(alive(Number(readFileSync(pidFile, "utf8"))), false);
});

test("a helper started in a new session that closed every inherited descriptor is stopped when its parent exits", () => {
  const pidFile = join(scratch, "new-session.pid");
  const started = Date.now();
  const launcher = `import subprocess, sys, time\nhelper = subprocess.Popen(["sleep", "30"], start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\nopen(sys.argv[1], "w").write(str(helper.pid))\ntime.sleep(0.5)\n`;
  const run = spawnSync(deadline, ["--timeout", "60", "--", "python3", "-c", launcher, pidFile], { encoding: "utf8" });
  assert.equal(run.status, 0);
  assert.ok(Date.now() - started < 8000, `took ${Date.now() - started} ms`);
  settle(300);
  assert.equal(alive(Number(readFileSync(pidFile, "utf8"))), false);
});

test("a command that exits on its own keeps its status and its helpers are stopped too", () => {
  const pidFile = join(scratch, "exit.pid");
  const run = spawnSync(deadline, ["--", "bash", "-c", helperScript(pidFile)], { encoding: "utf8", env: { ...process.env, EXIT_AFTER: "exit 3" } });
  assert.equal(run.status, 3);
  settle(300);
  assert.equal(alive(Number(readFileSync(pidFile, "utf8"))), false);
});

test("helpers left as zombies that nobody reaps don't hold the command's exit", { skip: process.platform !== "linux" && "subreapers are Linux-only" }, () => {
  const pidFile = join(scratch, "zombie-helper.pid");
  const subreaper = `import ctypes, os, subprocess, sys, time
assert ctypes.CDLL(None).prctl(36, 1) == 0, "prctl(PR_SET_CHILD_SUBREAPER) failed"
started = time.monotonic()
status = subprocess.run(sys.argv[2:]).returncode
took = round((time.monotonic() - started) * 1000)
helper = int(open(sys.argv[1]).read())
reaped, how = os.waitpid(helper, os.WNOHANG)
if reaped == 0:
    os.kill(helper, 9)
print(status, took, "stopped" if reaped and os.WIFSIGNALED(how) else "running")
while True:
    try:
        os.wait()
    except ChildProcessError:
        break
`;
  const run = spawnSync("python3", ["-c", subreaper, pidFile, deadline, "--timeout", "60", "--", "bash", "-c", 'sleep 30 & echo $! > "$1"; exit 0', "-", pidFile], { encoding: "utf8", timeout: 40000 });
  assert.equal(run.status, 0, run.stderr);
  const [status, took, helper] = run.stdout.trim().split(" ");
  assert.equal(status, "0");
  assert.equal(helper, "stopped");
  assert.ok(Number(took) < 2500, `took ${took} ms`);
});

test("a passing command exits 0 at once instead of waiting for its deadline", () => {
  const started = Date.now();
  assert.equal(spawnSync(deadline, ["--timeout", "60", "--", "true"]).status, 0);
  assert.ok(Date.now() - started < 3000);
});

test("a helper the command starts in a new session while it is being stopped is stopped too", () => {
  const pidFile = join(scratch, "replacement.pid");
  const script = join(scratch, "replacement.sh");
  writeFileSync(script, `trap 'perl -MPOSIX=setsid -e "setsid(); exec qw(sleep 30)" & echo $! > ${pidFile}; exit 0' TERM\nsleep 30 &\nwait\n`);
  const run = spawnSync("bash", ["-c", 'deadline="$1"; script="$2"; "$deadline" --timeout 60 -- bash "$script" & d=$!; sleep 1.5; kill -TERM $d; wait $d', "-", deadline, script], { stdio: "ignore" });
  assert.equal(run.status, 130);
  settle(300);
  const replacement = Number(readFileSync(pidFile, "utf8"));
  const survived = alive(replacement);
  if (survived) process.kill(replacement, "SIGKILL");
  assert.equal(survived, false);
});

test("the command reads the wrapper's stdin", () => {
  const run = spawnSync(deadline, ["--timeout", "10", "--", "cat"], { input: "hello\n", encoding: "utf8" });
  assert.equal(run.status, 0);
  assert.equal(run.stdout, "hello\n");
});

test("bad arguments are refused with 64 and --help prints the header", () => {
  assert.equal(spawnSync(deadline, ["--timeout", "x", "--", "true"]).status, 64);
  assert.equal(spawnSync(deadline, ["--"]).status, 64);
  const help = spawnSync(deadline, ["--help"], { encoding: "utf8" });
  assert.equal(help.status, 0);
  assert.match(help.stdout, /swiftpm-testing-helper/);
});
