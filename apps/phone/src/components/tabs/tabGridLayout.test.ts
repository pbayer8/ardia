import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { tabGridCloseSlotFor } from "./tabGridSlot.ts";

describe("tabGridCloseSlotFor", () => {
  it("keeps spacing non-negative for both iOS (44) and Android (48) hit targets", () => {
    const ios = tabGridCloseSlotFor(44);
    assert.equal(ios.side, 44);
    assert.equal(ios.reach, 7);
    assert.equal(ios.cellSpacing, 1);
    assert.equal(ios.rowSpacing, 11);
    assert.equal(ios.topPadding, 7);

    const android = tabGridCloseSlotFor(48);
    assert.equal(android.side, 48);
    assert.equal(android.reach, 9);
    assert.equal(android.cellSpacing, 0);
    assert.equal(android.rowSpacing, 9);
    assert.equal(android.topPadding, 5);
  });
});
