import assert from "node:assert/strict";
import test from "node:test";
import { launchSheetClosesSearch, manyTabTitle, sampleToast, whenStarted } from "./launchRules.ts";

test("ArdiaToast's sample names give Compose's sample toasts, and an unknown name gives none", () => {
  assert.deepEqual(sampleToast("copied"), { title: "Copied Link", icon: "link" });
  assert.deepEqual(sampleToast("received"), { title: "Tab from MacBook Pro", icon: "laptop" });
  assert.deepEqual(sampleToast("receivedSeveral"), { title: "3 Tabs from MacBook Pro", icon: "laptop" });
  assert.deepEqual(sampleToast("sent"), { title: "Sent to MacBook Pro", detail: "example.com", icon: "sent" });
  assert.equal(sampleToast("pinned")?.icon, "star");
  assert.equal(sampleToast("cleared")?.title, "Cleared Browsing Data");
  for (const name of ["downloading", "downloaded", "downloadFailed", "downloadsGrouped"]) assert.equal(sampleToast(name), null, name);
  assert.equal(sampleToast("party"), null);
});

test("the deck script's many tabs give every seventh a title long enough to truncate", () => {
  assert.equal(manyTabTitle(1), "Article 2");
  assert.ok(manyTabTitle(7).length > 80);
});

test("a launch sheet or Settings closes the search panel first, as a link does, so its field can't take the keyboard back under the sheet", () => {
  const none = { opensSettings: false, settingsPage: null, openSheet: null };
  assert.equal(launchSheetClosesSearch(none), false);
  for (const openSheet of ["spaces", "archive", "settings", "history", "bookmarks", "downloads"]) assert.equal(launchSheetClosesSearch({ ...none, openSheet }), true, openSheet);
  assert.equal(launchSheetClosesSearch({ ...none, opensSettings: true }), true);
  assert.equal(launchSheetClosesSearch({ ...none, settingsPage: "sync" }), true);
  assert.equal(launchSheetClosesSearch({ ...none, openSheet: "nothing" }), false);
});

test("the app is ready at once when nothing holds the start, and only after a held start finishes", async () => {
  let ready = 0;
  whenStarted(undefined, () => ready++);
  whenStarted(null, () => ready++);
  assert.equal(ready, 2);
  let finish: () => void = () => undefined;
  whenStarted(new Promise<void>((resolve) => (finish = resolve)), () => ready++);
  await Promise.resolve();
  assert.equal(ready, 2);
  finish();
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(ready, 3);
});
