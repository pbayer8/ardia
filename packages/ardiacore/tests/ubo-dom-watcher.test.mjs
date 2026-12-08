import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { basename, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { dumpDom, dumpEnd, QUIET_CHROME_FLAGS } from "./headless-dom.mjs";

const UBO_SCRIPT = fileURLToPath(new URL("../../../crates/ardia-app/resources/ubo.sh", import.meta.url));
const UBO_SOURCE = readFileSync(UBO_SCRIPT, "utf8");
const UBO_VERSION = /^UBO_VERSION="([^"]+)"/m.exec(UBO_SOURCE)[1];
const UBO_SHA256 = /^UBO_SHA256="([0-9a-f]{64})"/m.exec(UBO_SOURCE)[1];
const UBO_CACHE = fileURLToPath(new URL("../../../apps/browser/node_modules/.cache/ublock/", import.meta.url));
const sha256 = (path) => createHash("sha256").update(readFileSync(path)).digest("hex");

async function pinnedZip() {
  const cached = join(UBO_CACHE, `${UBO_SHA256}.zip`);
  if (existsSync(cached) && sha256(cached) === UBO_SHA256) return cached;
  let body;
  try {
    const response = await fetch(`https://github.com/gorhill/uBlock/releases/download/${UBO_VERSION}/uBlock0_${UBO_VERSION}.chromium.zip`, { signal: AbortSignal.timeout(60_000) });
    if (!response.ok) return null;
    body = Buffer.from(await response.arrayBuffer());
  } catch {
    return null;
  }
  mkdirSync(UBO_CACHE, { recursive: true });
  const partial = `${cached}.${process.pid}`;
  writeFileSync(partial, body);
  assert.equal(sha256(partial), UBO_SHA256, `uBlock Origin ${UBO_VERSION} matches the SHA-256 ubo.sh pins`);
  renameSync(partial, cached);
  return cached;
}

function findChromium() {
  const candidates = [process.env.ARDIA_TEST_CHROMIUM];
  const playwright = join(homedir(), "Library/Caches/ms-playwright");
  if (existsSync(playwright))
    for (const dir of readdirSync(playwright).filter((d) => d.startsWith("chromium_headless_shell-")).sort().reverse())
      candidates.push(join(playwright, dir, "chrome-headless-shell-mac-arm64/chrome-headless-shell"), join(playwright, dir, "chrome-headless-shell-mac-x64/chrome-headless-shell"));
  candidates.push(
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
  );
  return candidates.find((path) => path && existsSync(path)) ?? null;
}

const chromium = findChromium();
const NO_CHROMIUM = !chromium && "no Chromium to run uBlock Origin's content script in (set ARDIA_TEST_CHROMIUM)";

let built;

async function patchedContentScript(t) {
  built ??= buildContentScript();
  const source = await built;
  if (!source) t.skip(`couldn't download uBlock Origin ${UBO_VERSION}`);
  return source;
}

async function buildContentScript() {
  const zip = await pinnedZip();
  if (!zip) return null;
  const vendor = mkdtempSync(join(tmpdir(), "ubo-dom-watcher-"));
  try {
    mkdirSync(join(vendor, "ubo"), { recursive: true });
    copyFileSync(zip, join(vendor, "ubo", `uBlock0_${UBO_VERSION}.chromium.zip`));
    execFileSync("bash", [UBO_SCRIPT], { env: { ...process.env, UBO_VENDOR_DIR: vendor, UBO_LOCKED: "1" }, stdio: ["ignore", "ignore", "pipe"] });
    return readFileSync(join(vendor, "ubo/ext/js/contentscript.js"), "utf8");
  } finally {
    rmSync(vendor, { recursive: true, force: true });
  }
}

function block(source, name) {
  const start = source.indexOf(`// vAPI.${name}\n`);
  assert.notEqual(start, -1, `contentscript.js has vAPI.${name}`);
  const end = source.indexOf("\n/****", start);
  return source.slice(start, end);
}

async function runInChromium(body, name) {
  const dir = mkdtempSync(join(tmpdir(), `ubo-${name}-`));
  const end = dumpEnd();
  try {
    const page = join(dir, "run.html");
    writeFileSync(
      page,
      `<!doctype html><meta charset="utf-8"><body><pre id="out"></pre><script>
self.vAPI = {
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  shutdown: {
    jobs: [],
    add(job) { this.jobs.push(job); },
    remove(job) { const at = this.jobs.indexOf(job); if (at !== -1) this.jobs.splice(at, 1); },
    exec() { for (const job of this.jobs.splice(0)) job(); },
  },
};
const finish = (value) => {
  document.getElementById("out").textContent = btoa(JSON.stringify(value));
  ${end.script}
};
${body}
</script></body>`,
    );
    const dom = await dumpDom(
      chromium,
      ["--headless", "--disable-gpu", ...QUIET_CHROME_FLAGS, `--user-data-dir=${join(dir, "profile")}`, "--virtual-time-budget=30000", "--dump-dom", `file://${page}`],
      { marker: end.marker, profile: join(dir, "profile"), timeoutMs: 120_000 },
    );
    const out = /<pre id="out">([A-Za-z0-9+/=]*)<\/pre>/.exec(dom)?.[1];
    assert.ok(out, `${basename(page)} produced no result`);
    return JSON.parse(Buffer.from(out, "base64").toString("utf8"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

test("the DOM watcher reports an iframe inserted before its delayed observer attaches", { skip: NO_CHROMIUM, timeout: 180_000 }, async (t) => {
  const source = await patchedContentScript(t);
  if (!source) return;
  const result = await runInChromium(
    `${block(source, "domWatcher")}
const reported = new Set();
vAPI.domWatcher.addListener({
  onDOMCreated() {},
  onDOMChanged(added) {
    for (const node of added)
      for (const id of ["gap", "late"]) if (node.id === id || (node.querySelector && node.querySelector("#" + id))) reported.add(id);
  },
});
vAPI.domWatcher.start();
const gap = document.createElement("iframe");
gap.id = "gap";
document.body.appendChild(gap);
setTimeout(() => {
  const late = document.createElement("iframe");
  late.id = "late";
  document.body.appendChild(late);
}, 1000);
setTimeout(() => finish([...reported].sort()), 3000);`,
    "dom-watcher",
  );
  assert.deepEqual(result, ["gap", "late"], "both the iframe inserted during the startup delay and a later one reach the listeners");
});

test("repeated small mutation bursts on a 16,384-node page keep the generic cosmetic surveyor running", { skip: NO_CHROMIUM, timeout: 180_000 }, async (t) => {
  const source = await patchedContentScript(t);
  if (!source) return;
  const result = await runInChromium(
    `const host = document.createElement("div");
for (let i = 0; i < 16384; i++) {
  const el = document.createElement("div");
  el.className = "c" + (i % 64);
  host.appendChild(el);
}
document.body.appendChild(host);
const queries = [];
vAPI.domFilterer = { exceptions: [], addCSS() {}, exceptCSSRules() {} };
vAPI.messaging = {
  send(channel, message) {
    if (message.what === "retrieveGenericCosmeticSelectors") queries.push({ at: performance.now(), hashes: message.hashes.length });
    return Promise.resolve(null);
  },
};
${block(source, "domSurveyor")}
vAPI.domSurveyor.start({ hostname: "example.com" });
const bursts = 8;
for (let b = 0; b < bursts; b++)
  setTimeout(() => {
    for (let k = 0; k < 4; k++) host.children[b * 4 + k].className = "c" + ((b * 4 + k + 1) % 64);
  }, 400 + b * 500);
let freshAt = 0;
setTimeout(() => {
  freshAt = performance.now();
  const fresh = document.createElement("div");
  fresh.className = "ardia-fresh-ad-class";
  document.body.appendChild(fresh);
}, 400 + bursts * 500 + 300);
setTimeout(() => finish({ alive: !!vAPI.domSurveyor, queriedAfterFresh: queries.filter((q) => q.at >= freshAt && q.hashes > 0).length }), 400 + bursts * 500 + 2000);`,
    "dom-surveyor",
  );
  assert.equal(result.alive, true, "the surveyor is still running after the bursts");
  assert.ok(result.queriedAfterFresh >= 1, "a class that shows up after the bursts is still looked up");
});

test("a frame shut down before the DOM watcher's delayed start never starts watching", { skip: NO_CHROMIUM, timeout: 180_000 }, async (t) => {
  const source = await patchedContentScript(t);
  if (!source) return;
  const result = await runInChromium(
    `${block(source, "domWatcher")}
let notified = 0;
vAPI.domWatcher.addListener({ onDOMCreated() {}, onDOMChanged() { notified += 1; } });
vAPI.domWatcher.start();
vAPI.shutdown.exec();
setTimeout(() => document.body.appendChild(document.createElement("iframe")), 600);
setTimeout(() => finish({ notified, jobsLeft: vAPI.shutdown.jobs.length }), 2000);`,
    "dom-watcher-shutdown",
  );
  assert.deepEqual(result, { notified: 0, jobsLeft: 0 });
});

test("text-only edits never trigger a whole-document rescan in the DOM watcher or the surveyor", { skip: NO_CHROMIUM, timeout: 180_000 }, async (t) => {
  const source = await patchedContentScript(t);
  if (!source) return;
  const result = await runInChromium(
    `const host = document.createElement("div");
for (let i = 0; i < 64; i++) {
  const el = document.createElement("p");
  el.className = "row";
  el.textContent = "row " + i;
  host.appendChild(el);
}
document.body.appendChild(host);
let wholeDocumentSurveys = 0;
const querySelectorAll = Document.prototype.querySelectorAll;
Document.prototype.querySelectorAll = function (selector) {
  if (this === document && selector === "[id],[class]") wholeDocumentSurveys += 1;
  return querySelectorAll.call(this, selector);
};
vAPI.domFilterer = { exceptions: [], addCSS() {}, exceptCSSRules() {} };
vAPI.messaging = { send: () => Promise.resolve(null) };
${block(source, "domWatcher")}
${block(source, "domSurveyor")}
let wholeDocumentNotices = 0;
vAPI.domWatcher.addListener({
  onDOMCreated() {},
  onDOMChanged(added) {
    if (added.includes(document.documentElement)) wholeDocumentNotices += 1;
  },
});
vAPI.domWatcher.start();
vAPI.domSurveyor.start({ hostname: "example.com" });
let surveysBefore = 0;
let noticesBefore = 0;
setTimeout(() => {
  surveysBefore = wholeDocumentSurveys;
  noticesBefore = wholeDocumentNotices;
}, 800);
for (let b = 0; b < 6; b++)
  setTimeout(() => {
    for (let k = 0; k < 8; k++) host.children[b * 8 + k].textContent = "edited " + b + "." + k;
  }, 1000 + b * 400);
setTimeout(() => finish({ surveys: wholeDocumentSurveys - surveysBefore, notices: wholeDocumentNotices - noticesBefore }), 1000 + 6 * 400 + 1000);`,
    "text-only",
  );
  assert.deepEqual(result, { surveys: 0, notices: 0 });
});

test("text-only edits delivered in successive microtasks never trigger a whole-document watcher rescan", { skip: NO_CHROMIUM, timeout: 180_000 }, async (t) => {
  const source = await patchedContentScript(t);
  if (!source) return;
  const result = await runInChromium(
    `const host = document.createElement("div");
for (let i = 0; i < 32; i++) {
  const el = document.createElement("p");
  el.textContent = "row " + i;
  host.appendChild(el);
}
document.body.appendChild(host);
${block(source, "domWatcher")}
let wholeDocumentNotices = 0;
vAPI.domWatcher.addListener({
  onDOMCreated() {},
  onDOMChanged(added) {
    if (added.includes(document.documentElement)) wholeDocumentNotices += 1;
  },
});
vAPI.domWatcher.start();
let noticesBefore = 0;
setTimeout(async () => {
  noticesBefore = wholeDocumentNotices;
  for (let i = 0; i < 32; i++) {
    host.children[i].textContent = "edited " + i;
    await new Promise((resolve) => queueMicrotask(resolve));
    await new Promise((resolve) => queueMicrotask(resolve));
  }
}, 800);
setTimeout(() => finish({ notices: wholeDocumentNotices - noticesBefore }), 2000);`,
    "text-microtasks",
  );
  assert.deepEqual(result, { notices: 0 });
});

test("a subframe shut down while the DOM watcher waits for idle time cancels that wait and never observes", { skip: NO_CHROMIUM, timeout: 180_000 }, async (t) => {
  const source = await patchedContentScript(t);
  if (!source) return;
  const result = await runInChromium(
    `const frame = document.createElement("iframe");
document.body.appendChild(frame);
const win = frame.contentWindow;
win.eval("self.idle = []; self.requestIdleCallback = (fn) => idle.push({ fn, cancelled: false }) - 1; self.cancelIdleCallback = (id) => { if (idle[id]) idle[id].cancelled = true; };");
const idle = win.idle;
let observing = 0;
const observe = win.MutationObserver.prototype.observe;
win.MutationObserver.prototype.observe = function (...args) {
  observing += 1;
  return observe.apply(this, args);
};
win.vAPI = self.vAPI;
win.eval(${JSON.stringify(block(source, "domWatcher"))});
win.vAPI.domWatcher.addListener({ onDOMCreated() {}, onDOMChanged() {} });
win.vAPI.domWatcher.start();
setTimeout(() => {
  const pendingBeforeShutdown = idle.length;
  win.vAPI.shutdown.exec();
  for (const entry of idle) if (!entry.cancelled) entry.fn({ didTimeout: true, timeRemaining: () => 0 });
  setTimeout(() => finish({ pendingBeforeShutdown, cancelled: idle.filter((entry) => entry.cancelled).length, observing }), 500);
}, 600);`,
    "subframe-idle-shutdown",
  );
  assert.equal(result.pendingBeforeShutdown, 1, "the 200ms subframe delay had handed off to an idle callback");
  assert.equal(result.cancelled, 1, "shutdown cancels the pending idle callback");
  assert.equal(result.observing, 0, "the observer never attaches");
});

test("a node that gains class=\"null\" during a mutation burst still has that class looked up", { skip: NO_CHROMIUM, timeout: 180_000 }, async (t) => {
  const source = await patchedContentScript(t);
  if (!source) return;
  const result = await runInChromium(
    `const rows = [];
for (let i = 0; i < 8; i++) {
  const el = document.createElement("div");
  el.className = "seen";
  document.body.appendChild(el);
  rows.push(el);
}
const target = document.createElement("div");
target.id = "surveyed-without-class";
document.body.appendChild(target);
const queries = [];
vAPI.domFilterer = { exceptions: [], addCSS() {}, exceptCSSRules() {} };
vAPI.messaging = {
  send(channel, message) {
    if (message.what === "retrieveGenericCosmeticSelectors") queries.push({ at: performance.now(), hashes: message.hashes.length });
    return Promise.resolve(null);
  },
};
${block(source, "domSurveyor")}
vAPI.domSurveyor.start({ hostname: "example.com" });
let burstAt = 0;
setTimeout(() => {
  burstAt = performance.now();
  for (let k = 0; k < 3; k++) rows[k].className = "seen";
  target.className = "null";
}, 600);
setTimeout(() => finish({ lookedUp: queries.filter((q) => q.at >= burstAt && q.hashes > 0).length }), 2000);`,
    "class-null",
  );
  assert.ok(result.lookedUp >= 1, "the class that appeared during the burst was looked up");
});
