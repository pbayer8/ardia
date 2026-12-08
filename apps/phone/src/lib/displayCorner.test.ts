import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { test } from "node:test";
import { resolveScreenCornerRadius } from "./displayCorner.ts";

const repo = resolve(import.meta.dirname, "../../../..");

test("resolveScreenCornerRadius uses the measured display corner and falls back for missing or invalid values", () => {
  assert.equal(resolveScreenCornerRadius(62, 55), 62);
  assert.equal(resolveScreenCornerRadius(47.33, 55), 47.33);
  assert.equal(resolveScreenCornerRadius(null, 55), 55);
  assert.equal(resolveScreenCornerRadius(0, 55), 55);
  assert.equal(resolveScreenCornerRadius(-4, 55), 55);
  assert.equal(resolveScreenCornerRadius(Number.NaN, 55), 55);
});

test("both iOS and Android SystemModule expose displayCornerRadius", () => {
  const ios = readFileSync(resolve(repo, "packages/phone/ios/PhoneSystem.swift"), "utf8");
  const android = readFileSync(resolve(repo, "packages/phone/android/src/main/java/com/ardia/phone/SystemModule.kt"), "utf8");
  assert.match(ios, /Function\("displayCornerRadius"\)/);
  assert.match(android, /Function\("displayCornerRadius"\)/);
});
