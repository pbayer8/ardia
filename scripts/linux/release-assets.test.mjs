import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const script = join(dirname(fileURLToPath(import.meta.url)), "release-assets.sh");
const version = "0.2.50";
const key = "a".repeat(40);
const packages = [
  `Ardia-${version}-linux-x64.tar.xz`,
  `Ardia-${version}-linux-x64.AppImage`,
  `ardia-bin-${version}.src.tar.gz`,
  `ardia-cli-${version}-linux-x64.tar.gz`,
  `Ardia-${version}-linux-x64.deb`,
  `Ardia-${version}-linux-x64.rpm`,
  `Ardia-${version}-linux-x64.flatpak`,
];

function build(t, provenance = `engine key ${key} (exact, this commit's ${key})\n`) {
  const dir = mkdtempSync(join(tmpdir(), "ardia-release-assets-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(join(dir, "provenance.txt"), provenance);
  for (const name of packages) {
    writeFileSync(join(dir, name), name);
    writeFileSync(join(dir, `${name}.sha256`), `${createHash("sha256").update(name).digest("hex")}  ${name}\n`);
  }
  return dir;
}

function check(dir) {
  return spawnSync("bash", [script, dir, version], { encoding: "utf8" });
}

test("a complete exact build lists every package and its checksum", (t) => {
  const dir = build(t);
  const run = check(dir);
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(run.stdout.trim().split("\n"), packages.flatMap((name) => [join(dir, name), join(dir, `${name}.sha256`)]));
});

test("a package missing with its checksum stops the release before the tag", (t) => {
  const dir = build(t);
  unlinkSync(join(dir, `Ardia-${version}-linux-x64.deb`));
  unlinkSync(join(dir, `Ardia-${version}-linux-x64.deb.sha256`));
  const run = check(dir);
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /has no Ardia-0\.2\.50-linux-x64\.deb/);
  assert.equal(run.stdout, "");
});

test("a format the build dropped is left out, and a changed file fails its checksum", (t) => {
  const dir = build(t, `engine key ${key} (exact, this commit's ${key})\nrpm dropped: it failed its install test\n`);
  unlinkSync(join(dir, `Ardia-${version}-linux-x64.rpm`));
  unlinkSync(join(dir, `Ardia-${version}-linux-x64.rpm.sha256`));
  assert.equal(check(dir).status, 0);
  writeFileSync(join(dir, `Ardia-${version}-linux-x64.AppImage`), "changed");
  const run = check(dir);
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /don't match their \.sha256 files/);
});

test("a test build or one without provenance is never a release", (t) => {
  assert.match(check(build(t, `engine key ${key} (not this commit's ${key})\n`)).stderr, /test build/);
  assert.match(check(build(t, `engine key ${key} (exact)\nbuilt with uncommitted changes\n`)).stderr, /test build/);
  const bare = build(t);
  unlinkSync(join(bare, "provenance.txt"));
  assert.match(check(bare).stderr, /has no provenance\.txt/);
});

test("a sidecar copied from another package fails even when it checks out", (t) => {
  const dir = build(t);
  const appImage = `Ardia-${version}-linux-x64.AppImage`;
  writeFileSync(join(dir, `${appImage}.sha256`), readFileSync(join(dir, `ardia-cli-${version}-linux-x64.tar.gz.sha256`)));
  const run = check(dir);
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /AppImage\.sha256 isn't one checksum line naming/);
});

test("a sidecar with a blank line beside its checksum is refused", (t) => {
  const dir = build(t);
  const tarball = `Ardia-${version}-linux-x64.tar.xz`;
  const sidecar = join(dir, `${tarball}.sha256`);
  writeFileSync(sidecar, `${readFileSync(sidecar, "utf8")}\n`);
  const run = check(dir);
  assert.notEqual(run.status, 0);
  assert.match(run.stderr, /tar\.xz\.sha256 isn't one checksum line naming/);
});
