#!/usr/bin/env node
// Hide Toolbar While Scrolling: does the page keep one size while the toolbar glides (#6434)? Launches a hidden
// instance of a GPUI build on a local page with 48 pt fixed bars at its top and bottom, turns the setting on, and scrolls with a real two-finger trackpad gesture
// (acperf postscroll fingers: CGEvent scroll phases and momentum posted to the instance's pid and window, at 120
// events/s) once down, which hides the toolbar, and once back up, which shows it. The frame tap (ARDIA_FRAME_TAP, which
// needs ffmpeg) keeps the hidden window drawing every frame as a visible one does; without it a covered window draws
// fewer frames and the per-frame resize this checks for shows up as fewer resizes. Per gesture it counts the page's
// `resize` events and the largest gap between its `scroll` events, and repeats --reps times.
//
//   node scripts/benchmarks/desktop/toolbar-glide-resizes.mjs --app <Ardia.app> --out <dir> [--reps 3]
//                                                              [--port 9581] [--page-port 9591]
//
// Passes when every hide and every show changes innerHeight and fires exactly one resize; exits 1 otherwise (main at
// 14c535fe6b fires 6 or 7 per glide at 60 Hz). The scroll gap is reported, not judged: it drops to one frame or two
// when the page keeps its size, and runs 117 to 135 ms when it resizes every frame. Writes <out>/results.json. Run it
// on a Mac with the screen unlocked.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { devtools, launch, sleep } from "../../lib/instance.mjs";
import { GpuiControl, gpuiSeedSession, writeGpuiAccess } from "./gpui-driver.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const { values: opt } = parseArgs({
  options: {
    app: { type: "string" },
    out: { type: "string" },
    reps: { type: "string", default: "3" },
    port: { type: "string", default: "9581" },
    "page-port": { type: "string", default: "9591" },
    help: { type: "boolean", short: "h" },
  },
});
if (opt.help || !opt.app || !opt.out) {
  const lines = readFileSync(fileURLToPath(import.meta.url), "utf8").split("\n").slice(1);
  console.log(lines.slice(0, lines.findIndex((l) => !l.startsWith("//"))).map((l) => l.replace(/^\/\/ ?/, "")).join("\n"));
  process.exit(opt.help ? 0 : 64);
}

const reps = Number(opt.reps);
if (!Number.isInteger(reps) || reps < 1) {
  console.error(`--reps must be a whole number of 1 or more, not ${JSON.stringify(opt.reps)}`);
  process.exit(64);
}
const out = resolve(opt.out);
const pagePort = +opt["page-port"];
const PAGE = `<!doctype html><meta charset=utf-8><title>glide</title><style>html,body{margin:0}body{height:20000px;background:#30c030}
#top,#bottom{position:fixed;left:0;right:0;height:48px;background:#0000ff}#top{top:0}#bottom{bottom:0}</style><div id=top></div><div id=bottom></div><script>
const seen = { resize: [], scroll: [] };
addEventListener("resize", () => seen.resize.push(innerHeight));
addEventListener("scroll", () => seen.scroll.push(performance.now()), { passive: true });
window.__take = () => { const r = { resize: seen.resize, scroll: seen.scroll, ih: innerHeight, y: scrollY }; seen.resize = []; seen.scroll = []; return r; };
</script>`;

const toolDir = join(out, ".tools");
function acperfBin() {
  const source = readFileSync(join(here, "acperf.swift"), "utf8");
  const bin = join(toolDir, "acperf");
  if (!existsSync(bin) || !existsSync(`${bin}.src`) || readFileSync(`${bin}.src`, "utf8") !== source) {
    mkdirSync(toolDir, { recursive: true });
    writeFileSync(join(toolDir, "acperf.swift"), source);
    execFileSync("swiftc", ["-O", join(toolDir, "acperf.swift"), "-o", bin], { stdio: "inherit" });
    writeFileSync(`${bin}.src`, source);
  }
  return bin;
}
function windowsOf(pid) {
  return JSON.parse(execFileSync("osascript", ["-l", "JavaScript", "-e",
    `ObjC.import("CoreGraphics"); JSON.stringify(ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionAll, 0)))
     .filter((w) => w.kCGWindowOwnerPID === ${pid} && w.kCGWindowBounds.Width >= 600).map((w) => ({ id: w.kCGWindowNumber, on: !!w.kCGWindowIsOnscreen, b: w.kCGWindowBounds })))`], { timeout: 20000 }).toString());
}
const largestGap = (times) => Math.max(0, ...times.slice(1).map((t, i) => t - times[i]));

mkdirSync(out, { recursive: true });
const acperf = acperfBin();
const server = createServer((_, res) => { res.writeHead(200, { "content-type": "text/html", "cache-control": "no-store" }); res.end(PAGE); });
await new Promise((done) => server.listen(pagePort, "127.0.0.1", done));
const data = join(out, "data");
rmSync(data, { recursive: true, force: true });
mkdirSync(data, { recursive: true, mode: 0o700 });
writeGpuiAccess(data);
const rows = [];
let failed = false;
let inst = null;
let interrupted = false;
for (const signal of ["SIGINT", "SIGTERM"]) process.on(signal, () => {
  interrupted = true;
  if (!inst) return;
  inst.kill();
  server.close();
  process.exit(1);
});
try {
  inst = await launch(resolve(opt.app), { data, port: +opt.port, js: "none", ready: false, onboarded: true,
    session: gpuiSeedSession(`http://127.0.0.1:${pagePort}/`, { warnBeforeQuitting: false }),
    files: { "telemetry.json": { sharing: false, installId: null, decidedAt: 1, askDoneAt: 1 } },
    env: { ARDIA_FRAME_TAP: join(out, "frames") } });
  if (interrupted) throw new Error("interrupted while the app was starting");
  let browser = null;
  for (const end = Date.now() + 60000; !browser && Date.now() < end; await sleep(200)) browser = await inst.browser().catch(() => null);
  const control = await GpuiControl.open(data);
  let target = null;
  for (const end = Date.now() + 30000; !target && Date.now() < end; await sleep(200)) target = (await inst.targets()).find((t) => t.type === "page" && t.url.includes(`:${pagePort}`));
  if (!target) throw new Error("the seeded tab never loaded");
  const page = await devtools(target);
  for (const end = Date.now() + 15000; Date.now() < end; await sleep(150)) if (await page.eval("document.readyState === 'complete' && !!window.__take").catch(() => false)) break;
  const shown = await page.eval("({ x: screenX, y: screenY, iw: innerWidth, ih: innerHeight, ow: outerWidth, oh: outerHeight })");
  await control.call("settings.set", { values: { hideToolbarWhileScrolling: true } }, 8000);
  await sleep(800);
  let windows = [];
  for (const end = Date.now() + 30000; !windows.some((w) => w.on) && Date.now() < end; await sleep(500)) windows = windowsOf(inst.pid);
  const win = windows.find((w) => w.on && w.b.X === shown.x && w.b.Y === shown.y) ?? windows.find((w) => w.on) ?? windows[0];
  if (!win) throw new Error(`no window for pid ${inst.pid}`);
  const at = { x: Math.round(shown.x + shown.ow - shown.iw / 2), y: Math.round(shown.y + shown.oh / 2) };
  const post = (...rest) => execFileSync(acperf, ["postscroll", inst.pid, win.id, at.x, at.y, win.b.X, win.b.Y, "fingers", 120, ...rest].map(String), { timeout: 20000 });
  const settle = async () => { await sleep(1500); return page.eval("__take()"); };
  for (let rep = 0; rep < reps; rep++) {
    await page.eval("scrollTo(0, 3000)");
    let before = await settle();
    if (before.ih !== shown.ih) {
      post("reverse");
      await settle();
      await page.eval("scrollTo(0, 3000)");
      before = await settle();
    }
    post();
    const hide = await settle();
    post("reverse");
    const show = await settle();
    for (const [glide, from, to] of [["hide", before, hide], ["show", hide, show]]) {
      const row = { rep, glide, innerHeight: [from.ih, to.ih], resizes: to.resize.length, heights: to.resize, scrollEvents: to.scroll.length, largestScrollGapMs: +largestGap(to.scroll).toFixed(1) };
      if (!row.scrollEvents) row.error = "the gesture never reached the page";
      row.pass = !row.error && row.resizes === 1 && from.ih !== to.ih;
      failed ||= !row.pass;
      rows.push(row);
      console.log(JSON.stringify(row));
    }
  }
  control.close();
  page.close();
  browser.close();
} catch (error) {
  failed = true;
  rows.push({ error: String(error?.stack || error) });
  console.error(error);
} finally {
  writeFileSync(join(out, "results.json"), JSON.stringify(rows, null, 1));
  if (inst) await inst.quit().catch(() => inst.kill());
  server.close();
}
const verdict = !failed ? "PASS: one resize per hide and per show"
  : rows.some((row) => row.error) ? `FAIL: the check could not run (${join(out, "results.json")})`
  : "FAIL: a hide or show did not resize the page exactly once";
console.log(verdict);
process.exit(failed ? 1 : 0);
