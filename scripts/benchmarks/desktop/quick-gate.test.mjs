import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { SOCKET, socketPathLimit } from "./gpui-driver.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const TYPICAL_LONG_HOME_BYTES = "/Users/".length + 20;
const MAC_SOCKET_LIMIT = socketPathLimit("darwin");
const macOnly = { skip: process.platform !== "darwin" && "quick-gate.sh unpacks with ditto and reads plists with PlistBuddy" };

const BENCH_STUB = `#!/bin/sh
case "$1" in
  */gate-verdict.mjs) printf '%s' "$QG_VERDICT"; exit "\${QG_VERDICT_STATUS:-0}" ;;
esac
[ -e "$QG_ARGS" ] || printf '%s\\n' "$@" > "$QG_ARGS"
exit "\${QG_BENCH_STATUS:-1}"
`;

function fakeApp(dir, version) {
  const contents = join(dir, "Ardia.app", "Contents");
  mkdirSync(contents, { recursive: true });
  writeFileSync(join(contents, "Info.plist"), `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict><key>ArdiaMacApp</key><string>gpui</string><key>CFBundleShortVersionString</key><string>${version}</string></dict></plist>`);
  return join(dir, "Ardia.app");
}

function executable(file, text) {
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, text);
  chmodSync(file, 0o755);
}

function withGate({ version = "0.2.51-nightly.2", archive = null, args = () => [], env = {}, before = () => {} }, inspect) {
  const scratch = mkdtempSync("/tmp/qgh-");
  try {
    const home = join(scratch, "u".repeat(TYPICAL_LONG_HOME_BYTES - realpathSync(scratch).length - 1));
    mkdirSync(home);
    const repo = join(scratch, "repo");
    const script = join(repo, "scripts/benchmarks/desktop/quick-gate.sh");
    mkdirSync(dirname(script), { recursive: true });
    copyFileSync(join(here, "quick-gate.sh"), script);
    executable(join(repo, "scripts/agent/unregister-builds"), "#!/bin/sh\nexit 0\n");
    execFileSync("git", ["init", "-q", repo]);
    const bin = join(scratch, "bin");
    executable(join(bin, "node"), BENCH_STUB);
    const app = fakeApp(join(scratch, "candidate"), version);
    let candidate = app;
    if (archive?.endsWith(".zip")) {
      candidate = join(scratch, archive);
      execFileSync("ditto", ["-c", "-k", "--keepParent", app, candidate]);
    } else if (archive) {
      candidate = join(scratch, archive);
      writeFileSync(candidate, "not a disk image");
    }
    const control = fakeApp(join(scratch, "control"), "0.2.50-nightly.1");
    const benchArgs = join(scratch, "bench-args");
    const ctx = { scratch, home };
    before(ctx);
    const run = spawnSync("bash", [script, candidate, "--control", control, ...args(ctx)], {
      encoding: "utf8",
      timeout: 60_000,
      env: { PATH: `${bin}:${process.env.PATH}`, HOME: home, QUICK_GATE_LOCKED: "1", QG_ARGS: benchArgs, ...env },
    });
    const prepArgs = existsSync(benchArgs) ? readFileSync(benchArgs, "utf8").split("\n") : null;
    const prep = prepArgs && prepArgs[prepArgs.indexOf("--out") + 1];
    const scratchOuts = existsSync(join(home, "ardia-scratch")) ? readdirSync(join(home, "ardia-scratch")) : [];
    return inspect({ ...ctx, run, prep, scratchOuts, log: `${run.stdout}${run.stderr}` });
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

function assertSocketsFit(out, label) {
  const dirs = ["prep/candidate/template", "prep/control/template", "round2/candidate/data/launch-9", "round2/candidate/data/quick-9"];
  for (const socket of dirs.map((d) => join(out, d, SOCKET))) {
    assert.ok(Buffer.byteLength(socket) <= MAC_SOCKET_LIMIT, `${label}: ${socket} is ${Buffer.byteLength(socket)} bytes`);
  }
}

test("the default --out keeps every control socket the quick gate binds inside the Unix socket path limit on a typical macOS home", macOnly, () => {
  for (const version of ["0.2.51-nightly.2", "0.2.51-nightly.12", "0.2.51"]) {
    withGate({ version }, ({ run, prep, log }) => {
      assert.equal(run.status, 12, `${version}: ${log}`);
      assert.ok(prep, `${version}: the prepare never started: ${log}`);
      assert.match(prep, /\/ardia-scratch\/[^/]+\/prep$/, version);
      assertSocketsFit(dirname(prep), version);
    });
  }
});

test("a release .zip or .dmg names the default --out from its file name, without the Ardia- prefix, and still fits the socket limit", macOnly, () => {
  for (const [archive, name] of [["Ardia-0.2.51-nightly.2.zip", "qg-0.2.51n2"], ["ardia-0.2.51-nightly.12.zip", "qg-0.2.51n12"]]) {
    withGate({ archive }, ({ run, prep, log }) => {
      assert.equal(run.status, 12, `${archive}: ${log}`);
      assert.ok(prep, `${archive}: the prepare never started: ${log}`);
      assert.equal(prep.split("/").at(-2), name, archive);
      assertSocketsFit(dirname(prep), archive);
    });
  }
  withGate({ archive: "Ardia-0.2.51-nightly.2.dmg" }, ({ run, scratchOuts, log }) => {
    assert.equal(run.status, 10, log);
    assert.match(run.stderr, /couldn't mount/);
    assert.deepEqual(scratchOuts, ["qg-0.2.51n2"]);
  });
});

test("an --out too deep for the control socket is refused before anything is prepared", macOnly, () => {
  withGate({ args: ({ scratch }) => ["--out", join(scratch, "x".repeat(MAC_SOCKET_LIMIT - 40))] }, ({ run, prep, log }) => {
    assert.equal(run.status, 64, log);
    assert.match(run.stderr, /too deep: .*ArdiaControl\.sock would pass macOS's 103-byte Unix socket path limit/);
    assert.equal(prep, null);
  });
});

const verdictOut = ({ scratch }) => join(scratch, "o");
const staleVerdict = (contents) => (ctx) => {
  mkdirSync(verdictOut(ctx));
  writeFileSync(join(verdictOut(ctx), "verdict.md"), contents);
  chmodSync(join(verdictOut(ctx), "verdict.md"), 0o444);
};

test("an empty verdict fails the gate even when an old verdict.md says it passed and can't be overwritten", macOnly, () => {
  withGate({ env: { QG_BENCH_STATUS: "0", QG_VERDICT: "" }, args: (ctx) => ["--out", verdictOut(ctx)], before: staleVerdict("gate: pass (2 rounds)\n") }, ({ run, log }) => {
    assert.equal(run.status, 15, log);
    assert.match(run.stderr, /printed no verdict/);
  });
});

test("a printed verdict replaces the old verdict.md and keeps gate-verdict's exit status", macOnly, () => {
  const verdict = "| row | control | candidate |\ngate: FAIL (tab switch)";
  withGate({ env: { QG_BENCH_STATUS: "0", QG_VERDICT: verdict, QG_VERDICT_STATUS: "1" }, args: (ctx) => ["--out", verdictOut(ctx)], before: staleVerdict("gate: pass (2 rounds)\n") }, (ctx) => {
    assert.equal(ctx.run.status, 1, ctx.log);
    assert.match(ctx.run.stdout, /gate: FAIL \(tab switch\)/);
    assert.equal(readFileSync(join(verdictOut(ctx), "verdict.md"), "utf8"), `${verdict}\n`);
  });
});

test("a verdict that can't be saved fails the gate", macOnly, () => {
  const before = (ctx) => mkdirSync(join(verdictOut(ctx), "verdict.md", "in-the-way"), { recursive: true });
  withGate({ env: { QG_BENCH_STATUS: "0", QG_VERDICT: "gate: pass (2 rounds)" }, args: (ctx) => ["--out", verdictOut(ctx)], before }, ({ run, log }) => {
    assert.equal(run.status, 15, log);
    assert.match(run.stderr, /couldn't save the verdict/);
  });
});
