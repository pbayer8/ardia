import assert from "node:assert/strict";
import test from "node:test";
import { DECK_ENTER, deckEnterPose, deckEnterReveal } from "./deckEnter.ts";

test("an ordinary Start-to-Deck entrance springs its cards in even though it claimed a live deck turn first", () => {
  const reveal = deckEnterReveal({ pulling: false, warm: false, liveTurn: 7, reveal: 0 });
  assert.equal(reveal, 0);
  assert.deepEqual(deckEnterPose(reveal), { translateY: DECK_ENTER.shift, scale: DECK_ENTER.scale });
});

test("a pull hands the deck over at full size: a pulling or warm deck skips the entrance lift and scale", () => {
  for (const gate of [
    { pulling: true, warm: false, liveTurn: 3, reveal: 0 },
    { pulling: false, warm: true, liveTurn: 0, reveal: 0.4 },
  ]) {
    assert.equal(deckEnterReveal(gate), 1);
    assert.equal(deckEnterPose(deckEnterReveal(gate)), null);
  }
});

test("the entrance pose eases from lifted and shrunk to rest and never overshoots past rest", () => {
  const half = deckEnterPose(deckEnterReveal({ pulling: false, warm: false, liveTurn: 1, reveal: 0.5 }));
  assert.ok(half);
  assert.equal(half.translateY, DECK_ENTER.shift / 2);
  assert.equal(half.scale, (1 + DECK_ENTER.scale) / 2);
  assert.equal(deckEnterReveal({ pulling: false, warm: false, liveTurn: 1, reveal: 1.04 }), 1);
  assert.equal(deckEnterPose(1), null);
});
