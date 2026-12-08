import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const repository = fileURLToPath(new URL("../../../", import.meta.url));

const captureQueueCode = [
  { name: "the closure GlassCapture.start runs on ardia.glass.capture", path: "packages/phone/ios/GlassCapture.swift", opening: /Self\.queue\.async\s*\{/ },
  { name: "GlassCapture.render", path: "packages/phone/ios/GlassCapture.swift", opening: /nonisolated private static func render\(_ steps: GlassSteps[^{]*\{/ },
  { name: "GlassSteps.draw(in:)", path: "packages/phone/ios/GlassSteps.swift", opening: /\n  func draw\(in context: CGContext\)\s*\{/ },
  { name: "GlassSteps.draw(_:in:clip:transform:context:)", path: "packages/phone/ios/GlassSteps.swift", opening: /static func draw\(_ image: CGImage[^{]*\{/ },
  { name: "GlassLayerTree.render(in:)", path: "packages/phone/ios/ArdiaKit/Sources/ArdiaDesign/GlassLayerCopy.swift", opening: /public func render\(in context: CGContext\)\s*\{/ },
];

const mainThreadOnly = [
  { name: "a Core Animation transaction", pattern: /\bCATransaction\b/ },
  { name: "a UIKit layout pass", pattern: /\blayoutIfNeeded\b|\bsetNeedsLayout\b/ },
  { name: "a UIKit snapshot", pattern: /\bdrawHierarchy\b|\bsnapshotView\b/ },
];

function codeOnly(source) {
  return source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/[^\n]*/g, "");
}

function bodyAfter(source, opening) {
  const found = opening.exec(source);
  if (!found) return null;
  const start = found.index + found[0].length;
  let depth = 1;
  for (let at = start; at < source.length; at += 1) {
    if (source[at] === "{") depth += 1;
    if (source[at] === "}") depth -= 1;
    if (depth === 0) return source.slice(start, at);
  }
  return null;
}

test("every function the glass capture queue runs is still found, so the check below keeps guarding it", () => {
  for (const { name, path, opening } of captureQueueCode) {
    const body = bodyAfter(codeOnly(readFileSync(join(repository, path), "utf8")), opening);
    assert.ok(body && body.trim().length > 0, `${name} is not in ${path} any more: update captureQueueCode to where the capture queue draws now`);
  }
});

test("the glass capture queue opens no transaction and runs no layout, because a worker thread's commit is the outermost one", () => {
  const offenders = [];
  for (const { name, path, opening } of captureQueueCode) {
    const body = bodyAfter(codeOnly(readFileSync(join(repository, path), "utf8")), opening);
    for (const { name: what, pattern } of mainThreadOnly) {
      if (body && pattern.test(body)) offenders.push(`${name} in ${path} uses ${what}`);
    }
  }
  assert.deepEqual(
    offenders,
    [],
    "GlassCapture draws the Liquid Glass copies on the ardia.glass.capture queue. A CATransaction.commit there is the outermost " +
      "commit on that thread, so Core Animation commits every live window and runs layoutSubviews on the worker, and " +
      "CoreAutoLayout aborts the app (_AssertAutoLayoutOnAllowedThreadsOnly under GlassSteps.draw, GlassCapture.render). The copy " +
      "is detached and never animates: render it with CGContext and CALayer.render(in:) alone, and keep transactions in " +
      "GlassLayerCopy.tree(of:), which runs on the main thread.",
  );
});
