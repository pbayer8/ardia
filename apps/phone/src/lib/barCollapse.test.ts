import assert from "node:assert/strict";
import { test } from "node:test";
import { BAR_SHOWN, barShown, bottomBarCollapses, fittedBottom, followScroll, obscuredBottom, pageInsets } from "./barCollapse.ts";

test("bottom bar collapse defaults on for both phone designs, off for the original, and keeps any explicit choice", () => {
  assert.equal(bottomBarCollapses("material", null), true);
  assert.equal(bottomBarCollapses("redesigned", null), true);
  assert.equal(bottomBarCollapses("original", null), false);
  assert.equal(bottomBarCollapses("material", false), false);
  assert.equal(bottomBarCollapses("redesigned", true), true);
  assert.equal(bottomBarCollapses("original", true), true);
});

test("the bar hides when the page scrolls down and comes back when it scrolls up", () => {
  const opened = followScroll(BAR_SHOWN, "a", "p", "up", true);
  assert.equal(opened.hidden, false);
  const down = followScroll(opened, "a", "p", "down", true);
  assert.equal(down.hidden, true);
  assert.equal(followScroll(down, "a", "p", "down", true), down);
  assert.equal(followScroll(down, "a", "p", "up", true).hidden, false);
});

test("the bar stays put with the setting off", () => {
  const opened = followScroll(BAR_SHOWN, "a", "p", "up", false);
  assert.equal(followScroll(opened, "a", "p", "down", false).hidden, false);
});

test("turning the setting off brings a hidden bar back", () => {
  const down = followScroll(followScroll(BAR_SHOWN, "a", "p", "up", true), "a", "p", "down", true);
  assert.equal(followScroll(down, "a", "p", "down", false).hidden, false);
});

test("another tab starts with the bar shown, even one left scrolled down", () => {
  const down = followScroll(followScroll(BAR_SHOWN, "a", "p", "up", true), "a", "p", "down", true);
  const other = followScroll(down, "b", "p", "down", true);
  assert.equal(other.hidden, false);
  assert.equal(followScroll(other, "b", "p", "down", true).hidden, false);
  assert.equal(followScroll(followScroll(other, "b", "p", "up", true), "b", "p", "down", true).hidden, true);
});

test("showing the bar keeps the direction, so it hides again only on the next scroll down", () => {
  const down = followScroll(followScroll(BAR_SHOWN, "a", "p", "up", true), "a", "p", "down", true);
  const shown = barShown(down);
  assert.equal(shown.hidden, false);
  assert.equal(followScroll(shown, "a", "p", "down", true).hidden, false);
});

test("a collapsing bar lays the page under the bar and samples its tone under the whole bar", () => {
  assert.deepEqual(pageInsets(false, 90, 12), { pageBottom: 78, toneBottom: 12 });
  assert.deepEqual(pageInsets(true, 90, 12), { pageBottom: 0, toneBottom: 90 });
});

test("a new page in the same tab, Back included, starts with the bar shown", () => {
  const down = followScroll(followScroll(BAR_SHOWN, "a", "https://one/", "up", true), "a", "https://one/", "down", true);
  assert.equal(down.hidden, true);
  const back = followScroll(down, "a", "https://zero/", "down", true);
  assert.equal(back.hidden, false);
  assert.equal(followScroll(back, "a", "https://zero/", "down", true).hidden, false);
  assert.equal(followScroll(followScroll(back, "a", "https://zero/", "up", true), "a", "https://zero/", "down", true).hidden, true);
});

test("where the page view can't scroll past the bar, the page runs under a bar that collapses, and under nothing at all for full-screen video, Find or the search tray", () => {
  const cover = { insetsScroll: false, bar: 75, collapses: true, cleared: false };
  assert.equal(obscuredBottom(cover), 0);
  assert.equal(obscuredBottom({ ...cover, cleared: true }), 0);
  assert.equal(obscuredBottom({ ...cover, collapses: false, cleared: true }), 0);
});

test("a bar that never collapses keeps the page above it, so the last lines and fixed footers stay reachable", () => {
  assert.equal(obscuredBottom({ insetsScroll: false, bar: 75, collapses: false, cleared: false }), 75);
});

test("where the page view scrolls past the bar, as on iPhone, the bottom stays the bar's height", () => {
  assert.equal(obscuredBottom({ insetsScroll: true, bar: 75, collapses: true, cleared: true }), 75);
});

const room = { bar: 75, cleared: false, underBar: true, collapses: true, overlap: 12 };

test("a page that fits the screen gets the whole bar's height as room below it on both phones, so a fixed footer it can't scroll out from under the bar stays reachable", () => {
  assert.equal(fittedBottom(room), 75);
  assert.equal(fittedBottom({ ...room, collapses: false }), 75);
  assert.equal(fittedBottom({ ...room, bar: 90 }), 90);
});

test("full-screen video, Find and the search tray clear the bar, so a page that fits keeps the whole screen", () => {
  assert.equal(fittedBottom({ ...room, cleared: true }), 0);
  assert.equal(fittedBottom({ ...room, underBar: false, cleared: true }), 0);
  assert.equal(fittedBottom({ ...room, bar: -4 }), 0);
});

test("the original design with Collapse Bottom Bar on runs the page under its bar, so a page that fits gets room where the bar would stop it", () => {
  assert.equal(fittedBottom({ ...room, underBar: false }), 63);
  assert.equal(pageInsets(true, 75, 12).pageBottom + fittedBottom({ ...room, underBar: false }), pageInsets(false, 75, 12).pageBottom);
});

test("the original design with the bar that never collapses already stops the page above it and needs no more room", () => {
  assert.equal(fittedBottom({ ...room, underBar: false, collapses: false }), 0);
});
