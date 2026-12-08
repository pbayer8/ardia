import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const bundler = join(root, "scripts/build-gpui-macos.sh");
const onMac = { skip: process.platform !== "darwin" && "the bundler packages a macOS app and runs only on a Mac" };

function dryRun(t, ...extra) {
  const out = mkdtempSync(join(tmpdir(), "gpui-bundle-"));
  t.after(() => rmSync(out, { recursive: true, force: true }));
  const result = spawnSync("bash", [bundler, "--dry-run", "--no-framework", "--skip-build", "--out", out, ...extra], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, CARGO_TARGET_DIR: join(out, "target") },
  });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout;
}

function makeFakeTools(binDir, { failActool = false } = {}) {
  const writeTool = (name, body) => {
    const file = join(binDir, name);
    writeFileSync(file, `#!/usr/bin/env bash\nset -euo pipefail\n${body}\n`);
    chmodSync(file, 0o755);
  };
  writeTool(
    "xcrun",
    `if [[ "\${1:-}" == actool ]]; then
  shift
  ${failActool ? "exit 1" : ""}
  out_dir=""
  app_icon=""
  while [[ $# -gt 0 ]]; do
    case "$1" in
      --compile) out_dir="$2"; shift 2 ;;
      --app-icon) app_icon="$2"; shift 2 ;;
      *) shift ;;
    esac
  done
  printf fake-car-%s "$app_icon" > "$out_dir/Assets.car"
  printf fake-icns-%s "$app_icon" > "$out_dir/$app_icon.icns"
  exit 0
fi
exit 1`,
  );
  writeTool("iconutil", `out=""\nwhile [[ $# -gt 0 ]]; do [[ "$1" == -o ]] && { out="$2"; shift 2; } || shift; done\nprintf flat-icns > "$out"`);
  writeTool("otool", `echo "@executable_path/../Frameworks"`);
  writeTool("install_name_tool", `exit 0`);
  writeTool("codesign", `exit 0`);
  writeTool("curl", `exit 1`);
}

function realPackage(t, extra, opts = {}) {
  const work = mkdtempSync(join(tmpdir(), "gpui-real-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const target = join(work, "target");
  const debugDir = join(target, "debug");
  const binDir = join(work, "bin");
  const out = join(work, "out");
  mkdirSync(debugDir, { recursive: true });
  mkdirSync(binDir, { recursive: true });
  writeFileSync(join(debugDir, "ardia"), "stub-ardia");
  chmodSync(join(debugDir, "ardia"), 0o755);
  makeFakeTools(binDir, opts);
  const result = spawnSync("bash", [bundler, "--no-framework", "--skip-build", "--out", out, ...extra], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, CARGO_TARGET_DIR: target, PATH: `${binDir}:${process.env.PATH}` },
  });
  assert.equal(result.status, 0, result.stderr);
  return { app: join(out, "Ardia.app"), stderr: result.stderr };
}

function plistValue(app, key) {
  const result = spawnSync("/usr/libexec/PlistBuddy", ["-c", `Print :${key}`, join(app, "Contents/Info.plist")], {
    encoding: "utf8",
  });
  return result.status === 0 ? result.stdout.trim() : null;
}

test("a release bundle compiles AppIcon.icon into its asset catalog, so the icon follows the Dark, Clear and Tinted styles", onMac, (t) => {
  const steps = dryRun(t, "--brand", "release");
  assert.match(steps, /actool --compile .* --app-icon AppIcon .*crates\/ardia-app\/resources\/AppIcon\.icon/);
  assert.doesNotMatch(steps, /Ardia\\? Dev/);
});

test("a dev bundle compiles the Debug icon instead and is named Ardia Dev", onMac, (t) => {
  const steps = dryRun(t);
  assert.match(steps, /actool --compile .* --app-icon AppIcon-Dev .*crates\/ardia-app\/resources\/AppIcon-Dev\.icon/);
  assert.match(steps, /CFBundleDisplayName -string Ardia\\ Dev/);
});

test("real release packaging copies Assets.car and AppIcon.icns and sets both icon keys in Info.plist", onMac, (t) => {
  const { app } = realPackage(t, ["--brand", "release"]);
  const resources = join(app, "Contents/Resources");
  assert.equal(readFileSync(join(resources, "Assets.car"), "utf8"), "fake-car-AppIcon");
  assert.equal(readFileSync(join(resources, "AppIcon.icns"), "utf8"), "fake-icns-AppIcon");
  assert.equal(plistValue(app, "CFBundleDisplayName"), "Ardia");
  assert.equal(plistValue(app, "CFBundleIconFile"), "AppIcon");
  assert.equal(plistValue(app, "CFBundleIconName"), "AppIcon");
});

test("real dev packaging copies Assets.car and AppIcon-Dev.icns and sets both icon keys in Info.plist", onMac, (t) => {
  const { app } = realPackage(t, []);
  const resources = join(app, "Contents/Resources");
  assert.equal(readFileSync(join(resources, "Assets.car"), "utf8"), "fake-car-AppIcon-Dev");
  assert.equal(readFileSync(join(resources, "AppIcon-Dev.icns"), "utf8"), "fake-icns-AppIcon-Dev");
  assert.equal(plistValue(app, "CFBundleDisplayName"), "Ardia Dev");
  assert.equal(plistValue(app, "CFBundleIconFile"), "AppIcon-Dev");
  assert.equal(plistValue(app, "CFBundleIconName"), "AppIcon-Dev");
});

test("when actool fails, release packaging keeps the flat AppIcon.icns and drops Assets.car", onMac, (t) => {
  const { app, stderr } = realPackage(t, ["--brand", "release"], { failActool: true });
  const resources = join(app, "Contents/Resources");
  assert.equal(existsSync(join(resources, "Assets.car")), false);
  assert.equal(readFileSync(join(resources, "AppIcon.icns"), "utf8"), "flat-icns");
  assert.equal(plistValue(app, "CFBundleIconFile"), "AppIcon");
  assert.equal(plistValue(app, "CFBundleIconName"), null);
  assert.match(stderr, /AppIcon\.icon could not be compiled/);
});

function planBuild(t, env, ...extra) {
  const out = mkdtempSync(join(tmpdir(), "gpui-bundle-arch-"));
  t.after(() => rmSync(out, { recursive: true, force: true }));
  return spawnSync("bash", [bundler, "--dry-run", "--no-framework", "--release", "--out", out, ...extra], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, CARGO_TARGET_DIR: join(out, "target"), CI: "1", ARDIA_ARCH: "", ...env },
  });
}

test("an Intel build compiles for x86_64-apple-darwin and bundles from that target's folder", onMac, (t) => {
  for (const [how, env, extra] of [["--arch", {}, ["--arch", "x86_64"]], ["ARDIA_ARCH", { ARDIA_ARCH: "x86_64" }, []]]) {
    const result = planBuild(t, env, ...extra);
    assert.equal(result.status, 0, `${how}: ${result.stderr}`);
    const cargo = result.stdout.split("\n").filter((line) => / cargo build /.test(line));
    assert.equal(cargo.length, 1, `${how}: ${result.stdout}`);
    for (const line of cargo) assert.match(line, /--target x86_64-apple-darwin/, how);
    assert.match(result.stdout, /rustup.* rustup-target \S+ x86_64-apple-darwin\n/, how);
    assert.match(result.stdout, /\+ cp \S*\/target\/x86_64-apple-darwin\/release\/ardia \S*\/Contents\/MacOS\/ardia/, how);
  }
});

test("an Apple Silicon build is unchanged: no --target, no rustup, binaries from target/release", onMac, (t) => {
  for (const env of [{}, { ARDIA_ARCH: "arm64" }]) {
    const result = planBuild(t, { ARDIA_HOST_ARCH: "arm64", ...env });
    assert.equal(result.status, 0, result.stderr);
    assert.doesNotMatch(result.stdout, /--target|rustup/);
    assert.match(result.stdout, /\+ cp \S*\/target\/release\/ardia \S*\/Contents\/MacOS\/ardia/);
  }
});

test("an unknown architecture is refused before anything runs", onMac, (t) => {
  const result = planBuild(t, {}, "--arch", "ppc");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /--arch \(or ARDIA_ARCH\) is arm64 or x86_64, got 'ppc'/);
  assert.equal(result.stdout, "");
});

test("the Intel build picks the mac-x64 engine table and archive", () => {
  const names = spawnSync("bash", ["-c", `. scripts/lib/releases.sh; mac_engine_table x86_64; mac_engine_table arm64; mac_engine_asset 0123456789abcdef x86_64; mac_engine_asset 0123456789abcdef arm64; mac_engine_asset 0123456789abcdef x86_64 -source`], { cwd: root, encoding: "utf8" });
  assert.deepEqual(names.stdout.trim().split("\n"), [
    "prebuilt-engines-mac-x64.tsv",
    "prebuilt-engines.tsv",
    "ArdiaCore-0123456789ab-mac-x64.tar.xz",
    "ArdiaCore-0123456789ab.tar.xz",
    "ArdiaCore-0123456789ab-mac-x64-source.tar.xz",
  ]);
});

function compileFor(arch, dir, name) {
  const source = join(dir, `${name}.c`);
  writeFileSync(source, "int main(void) { return 0; }\n");
  const built = spawnSync("cc", ["-arch", arch, "-o", join(dir, name), source], { encoding: "utf8" });
  rmSync(source, { force: true });
  return built.status === 0;
}

test("real Intel packaging bundles x86_64 binaries and refuses arm64 ones", onMac, (t) => {
  const work = mkdtempSync(join(tmpdir(), "gpui-real-intel-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const binDir = join(work, "bin");
  mkdirSync(binDir, { recursive: true });
  makeFakeTools(binDir);
  const pack = (arch) => {
    const target = join(work, `target-${arch}`);
    const built = join(target, "x86_64-apple-darwin/debug");
    mkdirSync(built, { recursive: true });
    if (!compileFor(arch, built, "ardia")) return null;
    return spawnSync("bash", [bundler, "--no-framework", "--skip-build", "--arch", "x86_64", "--out", join(work, `out-${arch}`)], {
      cwd: root,
      encoding: "utf8",
      env: { ...process.env, CARGO_TARGET_DIR: target, PATH: `${binDir}:${process.env.PATH}` },
    });
  };
  const intel = pack("x86_64");
  if (!intel) return t.skip("this Mac's compiler can't build x86_64");
  assert.equal(intel.status, 0, intel.stderr);
  const app = join(work, "out-x86_64/Ardia.app/Contents");
  assert.equal(spawnSync("lipo", ["-archs", join(app, "MacOS/ardia")], { encoding: "utf8" }).stdout.trim(), "x86_64");
  const wrong = pack("arm64");
  assert.notEqual(wrong.status, 0);
  assert.match(wrong.stderr, /ardia has no x86_64 slice \(arm64\)/);
});

test("an Apple Silicon build on an Intel Mac targets aarch64-apple-darwin, and a build without --arch stays the host's", onMac, (t) => {
  const arm = planBuild(t, { ARDIA_HOST_ARCH: "x86_64" }, "--arch", "arm64");
  assert.equal(arm.status, 0, arm.stderr);
  for (const line of arm.stdout.split("\n").filter((line) => / cargo build /.test(line))) assert.match(line, /--target aarch64-apple-darwin/);
  assert.match(arm.stdout, /\+ cp \S*\/target\/aarch64-apple-darwin\/release\/ardia \S*\/Contents\/MacOS\/ardia/);
  const host = planBuild(t, { ARDIA_HOST_ARCH: "x86_64" });
  assert.equal(host.status, 0, host.stderr);
  assert.doesNotMatch(host.stdout, /--target/);
  const names = spawnSync("bash", ["-c", ". scripts/lib/releases.sh; ARDIA_HOST_ARCH=arm64 mac_rust_target arm64; echo -; ARDIA_HOST_ARCH=x86_64 mac_rust_target arm64; ARDIA_HOST_ARCH=arm64 mac_rust_target x86_64"], { cwd: root, encoding: "utf8" });
  assert.deepEqual(names.stdout.trim().split("\n"), ["-", "aarch64-apple-darwin", "x86_64-apple-darwin"]);
});

test("ARDIACORE_ENGINE_TABLE names the table the Intel engine's row is read from first", onMac, (t) => {
  const work = mkdtempSync(join(tmpdir(), "gpui-engine-table-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const key = spawnSync(join(root, "engine/engine-key.sh"), ["--platform", "macos"], { cwd: root, encoding: "utf8" }).stdout.trim();
  assert.match(key, /^[0-9a-f]{40}$/);
  const table = join(work, "prebuilt-engines-mac-x64.tsv");
  writeFileSync(table, `${key}\tengine-from-release-checkout\t${"0".repeat(64)}\n`);
  const result = spawnSync("bash", [bundler, "--dry-run", "--arch", "x86_64", "--print-framework"], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, ARDIA_ARCH: "", ARDIACORE_ENGINE_TABLE: table, ARDIA_ENGINE_CACHE: join(work, "cache") },
  });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, new RegExp(`\\+ download engine ${key.slice(0, 12)} \\(engine-from-release-checkout, ArdiaCore-${key.slice(0, 12)}-mac-x64\\.tar\\.xz\\)`));
  assert.equal(result.stdout.trim(), join(work, "cache", `${key.slice(0, 12)}-mac-x64`, "Chromium Framework.framework"));
});

test("ARDIACORE_ENGINE_TABLE serves --engine-commit's key, as the Release workflow fetches a pinned port's Intel engine", onMac, (t) => {
  const work = mkdtempSync(join(tmpdir(), "gpui-engine-commit-"));
  t.after(() => rmSync(work, { recursive: true, force: true }));
  const commit = spawnSync("git", ["rev-parse", "HEAD"], { cwd: root, encoding: "utf8" }).stdout.trim();
  assert.match(commit, /^[0-9a-f]{40}$/);
  const key = spawnSync(join(root, "engine/engine-key.sh"), ["--platform", "macos", commit], { cwd: root, encoding: "utf8" }).stdout.trim();
  assert.match(key, /^[0-9a-f]{40}$/);
  const table = join(work, "prebuilt-engines-mac-x64.tsv");
  writeFileSync(table, `${key}\tengine-pinned-port\t${"0".repeat(64)}\n`);
  const result = spawnSync("bash", [bundler, "--dry-run", "--arch", "x86_64", "--engine-commit", commit, "--print-framework"], {
    cwd: root,
    encoding: "utf8",
    env: { ...process.env, ARDIA_ARCH: "", ARDIACORE_ENGINE_TABLE: table, ARDIA_ENGINE_CACHE: join(work, "cache") },
  });
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stderr, new RegExp(`download engine ${key.slice(0, 12)} \\(engine-pinned-port, ArdiaCore-${key.slice(0, 12)}-mac-x64\\.tar\\.xz\\)`));
});
