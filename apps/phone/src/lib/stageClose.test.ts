import assert from "node:assert/strict";
import test from "node:test";
import { closeStageBeforeKeyboard } from "./stageClose.ts";

test("Search tells the native stage it is closing before it puts the keyboard away, so the stage holds its lift before the keyboard starts to hide", () => {
  const calls: string[] = [];
  closeStageBeforeKeyboard({ closeStage: () => calls.push("close"), putKeyboardAway: () => calls.push("keyboard") });
  assert.deepEqual(calls, ["close", "keyboard"]);
});
