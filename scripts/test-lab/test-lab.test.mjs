import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { prepareApp } from "../lib/app-copy.mjs";
import { launch } from "../lib/instance.mjs";
import { CLAIM_FILE, checkAppPath, checkDataDir, claimScratch, frontPid, MAX_DATA_DIR_BYTES, P_TRANSLATED, parseArgs, processArch, sliceArchs } from "./macos-check.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const scratch = mkdtempSync(join(tmpdir(), "test-lab-test-"));
test.after(() => rmSync(scratch, { recursive: true, force: true }));

const run = (script, args, env = {}, input = undefined) =>
  spawnSync(join(here, script), args, { encoding: "utf8", input, env: { ...process.env, ARDIA_LAB_HOST: "", ...env } });

function stubSsh() {
  const bin = join(scratch, `bin-${Math.random().toString(36).slice(2)}`);
  const home = join(bin, "home");
  mkdirSync(home, { recursive: true });
  const log = join(bin, "calls.log");
  const forwarded = join(bin, "forwarded.txt");
  writeFileSync(
    join(bin, "ssh"),
    `#!/bin/bash
command="\${@: -1}"
printf '%s\\n' "$command" >>"${log}"
eval "set -- $command"
case "$3" in
  *run-linux.sh* | *run-macos.sh*) shift 5; printf '%s\\n' "$@" >"${forwarded}"; exit 0 ;;
esac
cd "${home}" && HOME="${home}" exec "$@"
`,
  );
  chmodSync(join(bin, "ssh"), 0o755);
  return {
    bin,
    home,
    calls: () => readFileSync(log, "utf8").trim().split("\n"),
    forwarded: () => readFileSync(forwarded, "utf8").trim().split("\n"),
  };
}

test("macos-check refuses installed apps, long or shared data dirs, and bad architectures", () => {
  assert.throws(() => checkAppPath("/Applications/Ardia.app"), /never an installed app/);
  assert.throws(() => checkAppPath("/Users/someone/Ardia.app", () => "/Applications/Ardia.app"), /resolves to \/Applications\/Ardia\.app/);
  assert.throws(() => checkAppPath("/Users/someone/Ardia.app", () => "/System/Volumes/Data/Applications/Ardia.app"), /never an installed app/);
  assert.throws(() => checkAppPath("/applications/Ardia.app"), /never an installed app/);
  assert.throws(() => checkAppPath("/Users/someone/Ardia.app", () => "/APPLICATIONS/Ardia.app"), /never an installed app/);
  assert.throws(() => checkAppPath("/Applications/Ardia.app/Contents/MacOS/Ardia"), /never an installed app/);
  assert.throws(() => checkAppPath("/tmp/Ardia"), /\.app bundle/);
  assert.doesNotThrow(() => checkAppPath("/Users/someone/test-lab/runs/x/Ardia.app"));
  assert.throws(() => checkDataDir("/tmp/ardia-data", "/Users/someone"), /must sit under/);
  assert.throws(() => checkDataDir(`/Users/someone/${"d".repeat(MAX_DATA_DIR_BYTES)}`, "/Users/someone"), /needs it under/);
  assert.doesNotThrow(() => checkDataDir("/Users/someone/.ardia-lab/abc", "/Users/someone"));
  const data = join(homedir(), ".ardia-lab", "t");
  assert.throws(() => parseArgs(["--app", "/tmp/A.app", "--data", data]), /required/);
  assert.throws(() => parseArgs(["--app", "/tmp/A.app", "--data", data, "--out", "/tmp/o", "--arch", "ppc"]), /arm64 or x86_64/);
  assert.throws(() => parseArgs(["--app", "/Applications/Ardia.app", "--data", data, "--out", "/tmp/o"]), /never an installed app/);
  assert.equal(parseArgs(["--app", "/tmp/A.app", "--data", data, "--out", "/tmp/o", "--arch", "x86_64", "--as-signed"]).asSigned, true);
});

test("macos-check claims only a fresh private scratch dir, never an existing profile or a symlink", (t) => {
  const home = realpathSync(mkdtempSync("/tmp/tlh-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const profile = join(home, "profile");
  mkdirSync(profile);
  writeFileSync(join(profile, "session.json"), "live");
  assert.throws(() => claimScratch(profile, home), /already exists/);
  symlinkSync(profile, join(home, "link"));
  assert.throws(() => claimScratch(join(home, "link"), home), /already exists/);
  mkdirSync(join(home, "lab"));
  symlinkSync(join(home, "lab"), join(home, "lablink"));
  const claimed = claimScratch(join(home, "lablink", "run1"), home);
  assert.equal(claimed, join(home, "lab", "run1"));
  assert.equal(statSync(claimed).mode & 0o777, 0o700);
  mkdirSync(join(home, "lab", "run2-app"));
  assert.equal(claimScratch(join(home, "lab", "run2"), home), join(home, "lab", "run2"));
  const outside = realpathSync(mkdtempSync(join(scratch, "outside-")));
  symlinkSync(outside, join(home, "escape"));
  assert.throws(() => claimScratch(join(home, "escape", "run"), home), /must resolve under/);
  assert.equal(readFileSync(join(profile, "session.json"), "utf8"), "live");
  const tokened = claimScratch(join(home, "lab", "run3"), home, "tok-123");
  assert.equal(readFileSync(join(tokened, CLAIM_FILE), "utf8"), "tok-123");
  assert.equal(statSync(join(tokened, CLAIM_FILE)).mode & 0o777, 0o600);
});

test("every launcher refuses an installed app whatever case its path is spelled in", async () => {
  const installed = (path) => spawnSync("bash", ["-c", `. "${join(here, "lib.sh")}"; installed_app "$1"`, "_", path]).status === 0;
  assert.ok(installed("/applications/Ardia.app"));
  assert.ok(installed("/Applications/Ardia.app"));
  assert.ok(installed("/SYSTEM/Applications/Safari.app"));
  assert.ok(!installed(join(scratch, "Ardia.app")));
  await assert.rejects(launch("/applications/Ardia.app"), /never an installed app/);
  assert.throws(() => prepareApp("/applications/Ardia.app", join(scratch, "copy")), /installed in \/Applications/);
});

const onMac = { skip: process.platform !== "darwin" && "run-macos.sh's local mode drives plutil, lipo and codesign" };

test("a refused run-macos.sh run never deletes directories it didn't create", onMac, (t) => {
  const home = realpathSync(mkdtempSync("/tmp/tlm-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const data = join(home, ".ardia-lab", "existing");
  mkdirSync(data, { recursive: true });
  writeFileSync(join(data, "session.json"), "keep me");
  mkdirSync(join(home, ".ardia-lab", "example-app"));
  writeFileSync(join(home, ".ardia-lab", "example-app", "marker"), "keep me too");
  const app = join(home, "Fake.app");
  mkdirSync(join(app, "Contents/MacOS"), { recursive: true });
  symlinkSync(realpathSync(process.execPath), join(app, "Contents/MacOS/fake"));
  writeFileSync(join(app, "Contents/Info.plist"), '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>fake</string><key>CFBundleShortVersionString</key><string>0.0.1</string></dict></plist>');
  const arch = spawnSync("lipo", ["-archs", process.execPath], { encoding: "utf8" }).stdout.trim().split(/\s+/)[0];
  const res = run("run-macos.sh", ["--app", app, "--arch", arch, "--no-launch-check", "--out", join(home, "out")], { HOME: home, ARDIA_LAB_ROOT: join(home, "lab"), ARDIA_LAB_DATA_NAME: "existing" });
  assert.notEqual(res.status, 0);
  assert.match(readFileSync(join(home, "out/macos-check/results.json"), "utf8"), /already exists/);
  assert.equal(readFileSync(join(data, "session.json"), "utf8"), "keep me");
  const runs = readdirSync(join(home, "lab/runs"));
  assert.deepEqual(readdirSync(join(home, "lab/runs", runs[0])), [], "the run's own mktemp work dir is gone");
  const claimed = run("run-macos.sh", ["--app", app, "--arch", arch, "--no-launch-check", "--out", join(home, "out2")], { HOME: home, ARDIA_LAB_ROOT: join(home, "lab"), ARDIA_LAB_DATA_NAME: "example" });
  assert.notEqual(claimed.status, 0);
  assert.match(readFileSync(join(home, "out2/macos-check/results.json"), "utf8"), /claimed a fresh private scratch data dir/);
  assert.ok(!existsSync(join(home, ".ardia-lab", "example")), "the run removed the dir it claimed");
  assert.equal(readFileSync(join(home, ".ardia-lab", "example-app", "marker"), "utf8"), "keep me too");
});

test("launch() refuses a symlink that resolves into /Applications before it creates anything", onMac, async (t) => {
  const dir = mkdtempSync(join(scratch, "link-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const installed = readdirSync("/Applications").find((name) => name.endsWith(".app"));
  assert.ok(installed, "this Mac has an app in /Applications");
  const link = join(dir, "Ardia.app");
  symlinkSync(join("/Applications", installed), link);
  const data = join(dir, "data");
  await assert.rejects(launch(link, { data, beforeOpen: () => { throw new Error("installed app reached beforeOpen"); } }), /never an installed app/);
  assert.ok(!existsSync(data), "no scratch state was created");
  assert.throws(() => checkAppPath(link), /never an installed app/);
});

test("the release download lock serializes runs and frees itself when its holder is killed", async () => {
  const lock = join(scratch, "asset.lock");
  const locked = (command) => spawn("bash", ["-c", `. "${join(here, "lib.sh")}"; with_file_lock "$1" bash -c "$2"`, "_", lock, command], { stdio: ["pipe", "pipe", "pipe"], detached: true });
  const output = (child, stream, pattern) => new Promise((resolve, reject) => {
    let text = "";
    child[stream].on("data", (chunk) => { text += chunk; if (pattern.test(text)) resolve(text); });
    child.on("close", () => (pattern.test(text) ? resolve(text) : reject(new Error(`${stream} never matched ${pattern}: ${text}`))));
  });
  const exited = (child) => new Promise((resolve) => child.on("exit", (code, signal) => resolve({ code, signal })));
  const first = locked("echo held; read -r line");
  await output(first, "stdout", /held/);
  const second = locked("echo second");
  await output(second, "stderr", /waiting for another run/);
  first.stdin.end("go\n");
  assert.deepEqual(await exited(first), { code: 0, signal: null });
  assert.match(await output(second, "stdout", /second/), /second/);
  const holder = locked("echo held; read -r line");
  await output(holder, "stdout", /held/);
  const waiter = locked("echo after-kill");
  await output(waiter, "stderr", /waiting for another run/);
  process.kill(-holder.pid, "SIGKILL");
  assert.match(await output(waiter, "stdout", /after-kill/), /after-kill/);
});

test("macos-check reads Rosetta translation, the front pid and lipo slices", () => {
  assert.equal(processArch((P_TRANSLATED | 0x4004).toString(16), "arm64"), "x86_64");
  assert.equal(processArch("4004", "arm64"), "arm64");
  assert.equal(processArch("", "arm64"), null);
  assert.equal(frontPid('"Finder" ASN:0x0-0x1: \n    pid = 812 type="Foreground"'), 812);
  assert.equal(frontPid("[ NULL ]"), null);
  assert.deepEqual(sliceArchs("x86_64 arm64\n"), ["x86_64", "arm64"]);
});

test("run-linux.sh validates its sources, modes and release tags before touching a host", () => {
  assert.equal(run("run-linux.sh", []).status, 2);
  assert.match(run("run-linux.sh", ["--release", "v1.0.0", "--package", "/tmp/x.tar.xz"]).stderr, /one of --release and --package/);
  assert.match(run("run-linux.sh", ["--release", "v1.0.0", "--modes", "x11,mir"]).stderr, /comma list of x11 and wayland/);
  assert.match(run("run-linux.sh", ["--release", "nightly"]).stderr, /release tag looks like/);
  assert.match(run("run-linux.sh", ["--package", join(scratch, "missing.tar.xz")]).stderr, /no package/);
  writeFileSync(join(scratch, "build.zip"), "");
  assert.match(run("run-linux.sh", ["--package", join(scratch, "build.zip")]).stderr, /\.tar\.xz, \.deb, \.AppImage or \.rpm/);
});

test("run-linux.sh syncs the smoke scripts to the lab host and forwards the release run there", () => {
  const ssh = stubSsh();
  const out = join(scratch, "linux-out");
  const res = run("run-linux.sh", ["--host", "lab-mac", "--release", "v0.2.51-nightly.3", "--out", out, "--require-ubo"], { PATH: `${ssh.bin}:${process.env.PATH}` });
  assert.equal(res.status, 0, res.stderr);
  const runs = readdirSync(join(ssh.home, "test-lab/runs"));
  assert.equal(runs.length, 1);
  assert.ok(existsSync(join(ssh.home, "test-lab/runs", runs[0], "repo/scripts/linux/smoke-gpui.mjs")));
  const args = ssh.forwarded();
  assert.deepEqual(args.slice(0, 2), ["--out", `test-lab/runs/${runs[0]}/out`]);
  for (const [flag, value] of [["--release", "v0.2.51-nightly.3"], ["--expected-version", "0.2.51-nightly.3"], ["--modes", "x11,wayland"], ["--run-id", runs[0]]]) {
    assert.equal(args[args.indexOf(flag) + 1], value, flag);
  }
  assert.ok(args.includes("--require-ubo"));
  assert.ok(!args.includes("--host"));
});

test("a hostile package name never reaches a remote shell as code", () => {
  const ssh = stubSsh();
  const dir = mkdtempSync(join(scratch, "pkg-"));
  const name = "Bob's x'$(touch PWNED)'`touch PWNED2` ; rm -rf ~.tar.xz";
  writeFileSync(join(dir, name), "package bytes");
  const res = run("run-linux.sh", ["--host", "lab-mac", "--package", join(dir, name), "--out", join(scratch, "hostile-out")], { PATH: `${ssh.bin}:${process.env.PATH}` });
  assert.equal(res.status, 0, res.stderr);
  const runs = readdirSync(join(ssh.home, "test-lab/runs"));
  const args = ssh.forwarded();
  assert.equal(args[args.indexOf("--package") + 1], `test-lab/runs/${runs[0]}/package.tar.xz`);
  assert.ok(!existsSync(join(ssh.home, "test-lab/runs", runs[0], "package.tar.xz")), "cleanup removed the staged package");
  for (const where of [ssh.home, ssh.bin, here]) assert.ok(!existsSync(join(where, "PWNED")) && !existsSync(join(where, "PWNED2")));
  assert.ok(existsSync(join(ssh.home, "test-lab/runs", runs[0], "repo")));
  assert.match(run("run-linux.sh", ["--release", "v1.0.0", "--run-id", "a;b"]).stderr, /holds only letters, digits/);
});

test("run-macos.sh takes exactly one source and a known architecture", () => {
  assert.equal(run("run-macos.sh", []).status, 2);
  assert.equal(run("run-macos.sh", ["--release", "v1.0.0", "--dmg", "/tmp/a.dmg"]).status, 2);
  assert.match(run("run-macos.sh", ["--release", "v1.0.0", "--arch", "ppc"]).stderr, /arm64 or x86_64/);
  assert.match(run("run-macos.sh", ["--app", join(scratch, "Nope.app")]).stderr, /no app bundle/);
});

test("run-macos.sh forwards an x86_64 dmg run to the lab host under a fixed remote name", () => {
  const ssh = stubSsh();
  const dir = mkdtempSync(join(scratch, "dmg-"));
  const dmg = join(dir, "it's x'$(touch PWNED)'.dmg");
  writeFileSync(dmg, "dmg bytes");
  const res = run("run-macos.sh", ["--host", "lab-mac", "--dmg", dmg, "--arch", "x86_64", "--expected-version", "0.2.51", "--out", join(scratch, "mac-out")], { PATH: `${ssh.bin}:${process.env.PATH}` });
  assert.equal(res.status, 0, res.stderr);
  const runs = readdirSync(join(ssh.home, "test-lab/runs"));
  const args = ssh.forwarded();
  assert.equal(args[args.indexOf("--arch") + 1], "x86_64");
  assert.equal(args[args.indexOf("--dmg") + 1], `test-lab/runs/${runs[0]}/input.dmg`);
  assert.equal(args[args.indexOf("--expected-version") + 1], "0.2.51");
  assert.ok(!existsSync(join(ssh.home, "test-lab/runs", runs[0], "repo")), "cleanup removed the synced scripts");
  for (const where of [ssh.home, ssh.bin, here]) assert.ok(!existsSync(join(where, "PWNED")));
});

test("win11-vm.sh status is valid JSON whatever the VM name holds", () => {
  const res = run("win11-vm.sh", ["status"], { ARDIA_LAB_WIN_VM: 'odd "name\\', ARDIA_LAB_WIN_ROOT: mkdtempSync(join(scratch, "win-")) });
  assert.equal(res.status, 0, res.stderr);
  const status = JSON.parse(res.stdout);
  assert.equal(status.vm, 'odd "name\\');
  assert.equal(status.running, false);
  assert.equal(status.vnc, false);
  assert.equal(status.windows_iso, null);
});

test("win11-vm.sh renders a complete autounattend.xml with escaped values", () => {
  const res = run("win11-vm.sh", ["render", "p&ss<word>", "1"], { ARDIA_LAB_WIN_USER: "lab" });
  assert.equal(res.status, 0, res.stderr);
  const xml = res.stdout;
  assert.doesNotMatch(xml, /@[A-Z_]+@/);
  assert.match(xml, /<Value>p&amp;ss&lt;word&gt;<\/Value>/);
  assert.match(xml, /<Name>lab<\/Name>/);
  assert.match(xml, /BypassTPMCheck \/t REG_DWORD \/d 1/);
  assert.match(xml, /<HideEULAPage>true<\/HideEULAPage>/);
  assert.equal((xml.match(/NetKVM\\w11\\ARM64/g) ?? []).length, 8);
  assert.match(xml, /lab-firstlogon\.ps1/);
  assert.equal((xml.match(/<settings /g) ?? []).length, 3);
});

test("win11-vm.sh create refuses a missing or non-ARM64 ISO", () => {
  assert.match(run("win11-vm.sh", ["create", join(scratch, "none.iso")]).stderr, /download Windows 11 ARM64/);
  writeFileSync(join(scratch, "Win11_x64.iso"), "");
  assert.match(run("win11-vm.sh", ["create", join(scratch, "Win11_x64.iso")]).stderr, /doesn't look like an ARM64 ISO/);
});

test("the guest smoke runner and status script print usage", () => {
  assert.equal(run("linux-guest-smoke.sh", ["--package", "/nope"]).status, 2);
  assert.match(run("status.sh", ["--help"]).stdout, /one JSON line per lab Mac/);
  assert.match(run("linux-vm.sh", ["--help"]).stdout, /ssh-config/);
  assert.match(run("linux-guest-provision.sh", ["--help"]).stdout, /Rosetta/);
});

test("lab host aliases come from the caller, never from the repo", () => {
  const pick = (value, env = {}) => spawnSync("bash", ["-c", `. "${join(here, "lib.sh")}"; lab_host "$1"`, "_", value], { encoding: "utf8", env: { ...process.env, ARDIA_LAB_HOST: "", ...env } }).stdout.trim();
  assert.equal(pick(""), "local");
  assert.equal(pick("", { ARDIA_LAB_HOST: "lab-a" }), "lab-a");
  assert.equal(pick("lab-b", { ARDIA_LAB_HOST: "lab-a" }), "lab-b");
  assert.equal(pick("localhost"), "local");
  const id = (value) => spawnSync("bash", ["-c", `. "${join(here, "lib.sh")}"; safe_id "$1" test-id`, "_", value], { encoding: "utf8" });
  assert.equal(id("linux-20261207T000000Z-1").stdout, "linux-20261207T000000Z-1\n");
  for (const bad of ["-nnnnnnnnnnnn", "-e", "..", ".hidden", "a/b", "a b", ""]) assert.notEqual(id(bad).status, 0, bad);
  const files = [...readdirSync(here).map((f) => join(here, f)), ...readdirSync(join(here, "win11")).map((f) => join(here, "win11", f)), join(here, "../../.agents/guides/test-lab.md")];
  for (const file of files) {
    if (file.endsWith(".test.mjs") || !statSync(file).isFile()) continue;
    const text = readFileSync(file, "utf8");
    assert.doesNotMatch(text, /\b100\.\d+\.\d+\.\d+\b|\b192\.168\.1\.\d+\b|\.ts\.net\b|(?<![\w-])mini2?(?![\w-])|\/Users\/(?!someone)\w+/i, `${file} names a personal host or home`);
  }
});

test("Linux VM pins regenerated clone keys, quotes spaced paths, and keeps status read-only", async () => {
  const root = mkdtempSync(join(scratch, "vm space-"));
  const bin = join(root, "bin");
  const home = join(root, "home");
  const pins = join(root, "known_hosts");
  const calls = join(root, "calls");
  mkdirSync(bin);
  mkdirSync(join(home, ".ssh"), { recursive: true });
  mkdirSync(pins);
  const vmScript = join(root, "linux-vm.sh");
  writeFileSync(vmScript, readFileSync(join(here, "linux-vm.sh"), "utf8").replace('. "$(dirname "$0")/lib.sh"', `. "${join(here, "lib.sh")}"\nexport PATH="$ARDIA_TEST_TOOL_PATH:$PATH"`));
  chmodSync(vmScript, 0o755);
  const vmRun = (args, env) => spawnSync(vmScript, args, { encoding: "utf8", env: { ...process.env, ...env } });
  const env = { HOME: home, PATH: `${bin}:${process.env.PATH}`, ARDIA_TEST_TOOL_PATH: bin, ARDIA_LAB_ROOT: root, ARDIA_LAB_VM_KEY: join(root, "key space"), ARDIA_LAB_LINUX_VM: "lab" };
  const guest = join(root, "guest");
  mkdirSync(join(guest, "etc/ssh"), { recursive: true });
  const seed = join(root, "seed");
  const generated = spawnSync("ssh-keygen", ["-q", "-t", "ed25519", "-N", "", "-f", seed]);
  assert.equal(generated.status, 0, generated.stderr?.toString());
  const seedKey = readFileSync(`${seed}.pub`, "utf8").split(" ")[1];
  writeFileSync(join(bin, "tart"), `#!/usr/bin/env python3
import pathlib, shlex, subprocess, sys
args = sys.argv[1:]
guest = ${JSON.stringify(guest)}
with open(${JSON.stringify(calls)}, "a") as log:
    log.write(" ".join(args) + "\\n")
if args[0] == "list":
    print('[{"Name":"lab","State":"running"}]')
elif args[0] == "clone":
    assert pathlib.Path(${JSON.stringify(pins)} + "/lab.regenerate").exists()
    sys.exit(42)
elif args[0] == "ip":
    print("127.0.0.1")
elif args[0] == "exec":
    if args[2] == "cat":
        print(pathlib.Path(guest + "/etc/ssh/ssh_host_ed25519_key.pub").read_text())
    else:
        command = args[-1].replace("/etc/ssh/", shlex.quote(guest + "/etc/ssh") + "/")
        command = command.replace("ssh-keygen -A", "ssh-keygen -A -f " + shlex.quote(guest))
        command = command.replace("(systemctl restart ssh || systemctl restart sshd)", "true")
        sys.exit(subprocess.run(["bash", "-c", command]).returncode)
`);
  chmodSync(join(bin, "tart"), 0o755);
  writeFileSync(join(bin, "ssh"), `#!/bin/bash
printf '%s\\n' "$@" >>"${calls}"
`);
  chmodSync(join(bin, "ssh"), 0o755);
  const status = vmRun(["status"], env);
  assert.equal(status.status, 0, status.stderr);
  assert.equal(JSON.parse(status.stdout).ssh, false);
  assert.doesNotMatch(readFileSync(calls, "utf8"), /exec/);
  const interrupted = vmRun(["up"], env);
  assert.equal(interrupted.status, 42, interrupted.stderr);
  assert.ok(existsSync(join(pins, "lab.regenerate")));
  const keys = [];
  for (const vm of ["lab", "lab2"]) {
    for (const suffix of ["", ".pub"]) writeFileSync(join(guest, `etc/ssh/ssh_host_ed25519_key${suffix}`), readFileSync(`${seed}${suffix}`));
    writeFileSync(join(pins, `${vm}.regenerate`), "");
    const connect = vmRun(["ssh", "true"], { ...env, ARDIA_LAB_LINUX_VM: vm });
    assert.equal(connect.status, 0, connect.stderr);
    const pinned = readFileSync(join(pins, vm), "utf8").trim().split(" ");
    assert.deepEqual(pinned.slice(0, 2), [vm, "ssh-ed25519"]);
    assert.notEqual(pinned[2], seedKey);
    keys.push(pinned[2]);
    assert.ok(!existsSync(join(pins, `${vm}.regenerate`)));
  }
  assert.notEqual(keys[0], keys[1]);
  rmSync(join(pins, "lab"));
  writeFileSync(join(pins, "lab.regenerate"), "");
  const simultaneous = () => new Promise((resolve, reject) => {
    const child = spawn(vmScript, ["ssh", "true"], { env: { ...process.env, ...env } });
    let stderr = "";
    child.stdout.resume();
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("error", reject);
    child.on("close", (code) => code === 0 ? resolve() : reject(new Error(stderr)));
  });
  await Promise.all([simultaneous(), simultaneous(), simultaneous(), simultaneous()]);
  assert.equal(readFileSync(join(pins, "lab"), "utf8").trim().split(" ")[2], readFileSync(join(guest, "etc/ssh/ssh_host_ed25519_key.pub"), "utf8").split(" ")[1]);
  const log = readFileSync(calls, "utf8");
  assert.ok(log.indexOf("ssh-keygen -A") < log.indexOf("cat /etc/ssh/ssh_host_ed25519_key.pub"));
  assert.match(log, /UserKnownHostsFile="/);
  assert.equal((log.match(/ssh-keygen -A/g) ?? []).length, 3);
  const proxyBin = join(root, "proxy-bin");
  mkdirSync(proxyBin);
  writeFileSync(join(proxyBin, "nc"), '#!/bin/sh\nprintf "%s\\n" "$*"\n');
  chmodSync(join(proxyBin, "nc"), 0o755);
  const config = join(home, ".ssh/config");
  writeFileSync(config, "ServerAliveInterval 17\nHost *\n  StrictHostKeyChecking no\n  UserKnownHostsFile /dev/null\n");
  for (let attempt = 0; attempt < 2; attempt++) {
    const result = vmRun(["ssh-config"], env);
    assert.equal(result.status, 0, result.stderr);
    const effective = spawnSync("/usr/bin/ssh", ["-G", "-F", config, "linux-vm"], { encoding: "utf8" });
    assert.equal(effective.status, 0, effective.stderr);
    assert.match(effective.stdout, /stricthostkeychecking true/);
    const proxy = effective.stdout.split("\n").find((line) => line.startsWith("proxycommand ")).slice("proxycommand ".length);
    const proxied = spawnSync("/bin/sh", ["-c", proxy], { encoding: "utf8", env: { ...process.env, PATH: `${proxyBin}:/usr/bin:/bin` } });
    assert.equal(proxied.status, 0, proxied.stderr);
    assert.equal(proxied.stderr, "");
    assert.equal(proxied.stdout.trim(), "127.0.0.1 22");
    const other = spawnSync("/usr/bin/ssh", ["-G", "-F", config, "other"], { encoding: "utf8" });
    assert.match(other.stdout, /serveraliveinterval 17/);
    assert.ok(effective.stdout.includes(`userknownhostsfile ${join(pins, "lab")}`), effective.stdout);
    assert.ok(effective.stdout.includes(`identityfile ${env.ARDIA_LAB_VM_KEY}`));
    assert.equal((readFileSync(config, "utf8").match(/Host linux-vm/g) ?? []).length, 1);
  }
  const deadline = spawnSync("python3", ["-I", "-c", `import pathlib, subprocess, tempfile, sys, time
from unittest.mock import patch
source = pathlib.Path(sys.argv[1]).read_text().split("<<'PIN'\\n", 1)[1].split('\\nPIN', 1)[0]
clock = [0]
budgets = []
def run(args, **kwargs):
    budgets.append(kwargs['timeout'])
    if len(budgets) == 1:
        clock[0] += 5
        return subprocess.CompletedProcess(args, 1, '', '')
    clock[0] += kwargs['timeout']
    raise subprocess.TimeoutExpired(args, kwargs['timeout'])
with tempfile.TemporaryDirectory() as scratch, patch.object(sys, 'argv', ['pin', 'lab', scratch + '/pin']), patch.object(time, 'monotonic', lambda: clock[0]), patch.object(time, 'sleep', lambda seconds: clock.__setitem__(0, clock[0] + seconds)), patch.object(subprocess, 'run', run):
    try:
        exec(compile(source, 'pin', 'exec'))
    except SystemExit as error:
        assert '120 s' in str(error)
assert budgets == [120, 113], budgets
assert clock[0] == 120
clock[0] = 0
def failed_regeneration(args, **kwargs):
    clock[0] += kwargs['timeout']
    raise subprocess.CalledProcessError(1, args, stderr="sudo: password required")
with tempfile.TemporaryDirectory() as scratch, patch.object(sys, 'argv', ['pin', 'lab', scratch + '/pin']), patch.object(time, 'monotonic', lambda: clock[0]), patch.object(time, 'sleep', lambda seconds: clock.__setitem__(0, clock[0] + seconds)), patch.object(subprocess, 'run', failed_regeneration):
    pathlib.Path(scratch + '/pin.regenerate').touch()
    try:
        exec(compile(source, 'pin', 'exec'))
    except SystemExit as error:
        assert 'sudo: password required' in str(error)
    else:
        raise AssertionError("regeneration unexpectedly succeeded")
print('PASS injected clock: 5s lookup + 2s sleep leaves 113s; blocked lookup expires at total 120s')
`, join(here, "linux-vm.sh")], { encoding: "utf8" });
  assert.equal(deadline.status, 0, deadline.stderr);
});
