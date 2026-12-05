import assert from "node:assert/strict";
import { test } from "node:test";
import type { TrayRow } from "./omnibox.ts";
import { canCompleteCurrentTabPaste, PASTE_ROW_KEY, pasteTap, withPasteRow } from "./pasteRow.ts";

const recent: TrayRow = { key: "q:otters", kind: "query", title: "otters", url: "https://duckduckgo.com/?q=otters", query: "otters" };

test("Paste and Go leads the empty tray when something was copied", () => {
  const rows = withPasteRow([recent], "", "text");
  assert.equal(rows[0]?.key, PASTE_ROW_KEY);
  assert.equal(rows[0]?.kind === "paste" && rows[0].title, "Paste and Go");
  assert.equal(rows[0]?.kind === "paste" && rows[0].detail, "Text You Copied");
  assert.equal(rows[1], recent);
  const link = withPasteRow([], " ", "link")[0];
  assert.equal(link?.kind === "paste" && link.detail, "Link You Copied");
});

test("the paste row goes once anything is typed, or with nothing copied", () => {
  assert.deepEqual(withPasteRow([recent], "ot", "text"), [recent]);
  assert.deepEqual(withPasteRow([recent], "", null), [recent]);
});

const opensAddress = (text: string) => text.startsWith("https://");

test("a tap goes to what was pasted, counted as a link or text by where it goes, not by what the row offered", () => {
  assert.deepEqual(pasteTap("  https://ardia.dev/ \n", opensAddress), { go: "https://ardia.dev/", count: "paste_and_go_links" });
  assert.deepEqual(pasteTap("sea otters", opensAddress), { go: "sea otters", count: "paste_and_go_texts" });
});

test("a tap that reads nothing, as when the paste prompt is refused, goes nowhere", () => {
  for (const pasted of [null, undefined, "", "  \n"]) assert.deepEqual(pasteTap(pasted, opensAddress), { go: null, count: "paste_and_go_unread" });
});

test("a pending private paste is cancelled when its tab closes or incognito ends, and allowed while that tab remains", () => {
  const privateTab = { id: "p1", isPrivate: true };
  const regularTab = { id: "r1", isPrivate: false };
  assert.equal(canCompleteCurrentTabPaste(privateTab, privateTab, true, true), true);
  assert.equal(canCompleteCurrentTabPaste(privateTab, null, true, false), false);
  assert.equal(canCompleteCurrentTabPaste(privateTab, null, true, true), false);
  assert.equal(canCompleteCurrentTabPaste(privateTab, privateTab, true, false), false);
  assert.equal(canCompleteCurrentTabPaste(null, null, true, false), false);
  assert.equal(canCompleteCurrentTabPaste(null, null, true, true), true);
  assert.equal(canCompleteCurrentTabPaste(regularTab, regularTab, false, false), true);
  assert.equal(canCompleteCurrentTabPaste(regularTab, null, false, false), false);
  assert.equal(canCompleteCurrentTabPaste(null, null, false, false), true);
});
