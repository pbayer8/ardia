#!/usr/bin/env node
// Checks that a glass plate in a screenshot keeps its ink readable: fails on a see-through plate.
//
//   node apps/phone/scripts/glass-plate-check.mjs <screenshot.png> <light|dark> <x0,y0,x1,y1>... [--min 4.5]
//
// Each box is a text-free strip of the plate, in the screenshot's pixels. The mini player's inks for that tone
// (miniPlayerInk, lifted to 4.5:1) are composited over every pixel of the strips, and the fifth percentile of
// their contrast must reach --min (default 4.5). A see-through plate shows the page under it, so a busy picture
// drags the fifth percentile far below (the owner's 22.145 screenshot reads 1.1:1). Needs ffmpeg and ffprobe.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { miniPlayerInk } from "../src/components/media/miniPlayerLook.ts";
import { inkChannels } from "../src/lib/readableInk.ts";

export function plateBox(text, width, height) {
  const parts = text.split(",");
  if (parts.length !== 4 || !parts.every((part) => /^-?\d+$/.test(part))) throw new Error(`a box is four whole pixel coordinates x0,y0,x1,y1, got "${text}"`);
  const [x0, y0, x1, y1] = parts.map(Number);
  if (x0 >= x1 || y0 >= y1) throw new Error(`box ${text} has no area: it needs x0 < x1 and y0 < y1`);
  if (x0 < 0 || y0 < 0 || x1 > width || y1 > height) throw new Error(`box ${text} reaches outside the ${width}x${height} screenshot`);
  return [x0, y0, x1, y1];
}

const linear = (value) => {
  const c = value / 255;
  return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
};
const luminance = ([r, g, b]) => 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
const contrast = (a, b) => (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);

function main() {
  const args = process.argv.slice(2);
  if (args.length < 3 || args.includes("--help")) {
    const header = readFileSync(new URL(import.meta.url), "utf8").split("\n").slice(1).filter((line) => line.startsWith("//")).map((line) => line.replace(/^\/\/ ?/, ""));
    process.stdout.write(`${header.join("\n")}\n`);
    process.exit(args.includes("--help") ? 0 : 64);
  }
  const minAt = args.indexOf("--min");
  const minimum = minAt >= 0 ? Number(args[minAt + 1]) : 4.5;
  const positional = args.filter((_, index) => minAt < 0 || (index !== minAt && index !== minAt + 1));
  const [path, tone, ...boxes] = positional;
  if (tone !== "light" && tone !== "dark") throw new Error(`tone must be light or dark, got ${tone}`);
  const [width, height] = execFileSync("ffprobe", ["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0", path], { encoding: "utf8" }).trim().split(",").map(Number);
  const regions = boxes.map((box) => plateBox(box, width, height));
  const raw = execFileSync("ffmpeg", ["-v", "error", "-i", path, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], { maxBuffer: 1 << 28 });

  const plate = [];
  for (const [x0, y0, x1, y1] of regions) {
    for (let y = y0; y < y1; y++) {
      for (let x = x0; x < x1; x++) {
        const at = (y * width + x) * 3;
        plate.push([raw[at], raw[at + 1], raw[at + 2]]);
      }
    }
  }
  if (plate.length === 0) throw new Error("no plate pixels in the boxes");
  const ink = miniPlayerInk(tone === "dark");
  let failed = false;
  for (const [role, color] of [["foreground", ink.foreground], ["secondary", ink.secondary]]) {
    const [r, g, b, a] = inkChannels(color).map((value, index) => (index < 3 ? value * 255 : value));
    const ratios = plate.map((pixel) => contrast(luminance([r, g, b].map((c, i) => a * c + (1 - a) * pixel[i])), luminance(pixel))).sort((x, y) => x - y);
    const fifth = ratios[Math.floor(ratios.length / 20)];
    const reads = fifth >= minimum;
    failed ||= !reads;
    process.stdout.write(`${role} ${color}: fifth percentile ${fifth.toFixed(2)}:1, median ${ratios[Math.floor(ratios.length / 2)].toFixed(2)}:1 ${reads ? "ok" : `below ${minimum}:1`}\n`);
  }
  process.exit(failed ? 1 : 0);
}

if (process.argv[1] && existsSync(process.argv[1]) && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) main();
