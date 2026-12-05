import assert from "node:assert/strict";
import test from "node:test";
import { navRowAccessibility } from "./navRowAccessibility.ts";

test("Android voice rows replace their spoken label when the voice changes", () => {
  assert.deepEqual(
    [
      navRowAccessibility("Harper, American", "Chosen", "android"),
      navRowAccessibility("Harper, American", undefined, "android"),
      navRowAccessibility("Juniper, American", "Chosen", "android"),
    ],
    [
      { accessibilityLabel: "Harper, American, Chosen", accessibilityValue: undefined },
      { accessibilityLabel: "Harper, American", accessibilityValue: undefined },
      { accessibilityLabel: "Juniper, American, Chosen", accessibilityValue: undefined },
    ],
  );
});
