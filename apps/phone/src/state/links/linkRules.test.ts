import assert from "node:assert/strict";
import test from "node:test";
import { ALL_COVERS, coversToClose, heldAfterOnboarding, keptLinks, linkAction, opensLaunchTray, replayed, restoredLinks, type IncomingLink, type LinkState } from "./linkRules.ts";

const kinds: Record<string, "open" | "private" | "archived"> = { t1: "open", p1: "private", a1: "archived" };
const browsing: LinkState = { onboarding: false, syncEnabled: true, canSearchByVoice: false, sharesAsShare: false, tabKind: (id) => kinds[id] ?? null };

test("a web link from another app opens in a new tab in front; anything else is ignored", () => {
  assert.deepEqual(linkAction({ kind: "open", url: " https://example.com/a " }, browsing), { kind: "openUrl", url: "https://example.com/a", origin: "link", fromAnotherApp: false });
  assert.deepEqual(linkAction({ kind: "open", url: "javascript:alert(1)" }, browsing), { kind: "none" });
  assert.deepEqual(linkAction({ kind: "open", url: "file:///etc/hosts" }, browsing), { kind: "none" });
});

test("a link another app sent is marked so Back can return to that app; Ardia's own links are not", () => {
  for (const source of ["web", "share", "intent"]) {
    assert.deepEqual(linkAction({ kind: "open", url: "https://x.com/jack/status/20", source }, browsing), { kind: "openUrl", url: "https://x.com/jack/status/20", origin: "link", fromAnotherApp: true });
  }
  for (const source of ["system", "shortcut", undefined]) {
    assert.equal((linkAction({ kind: "open", url: "https://example.com/", source }, browsing) as { fromAnotherApp: boolean }).fromAnotherApp, false);
  }
});

test("a link held through onboarding or kept across a failed start is no longer a handoff, so Back won't leave for its app", () => {
  const held = replayed({ kind: "open", url: "https://x.com/jack/status/20", source: "web" });
  assert.deepEqual(linkAction(held, browsing), { kind: "openUrl", url: "https://x.com/jack/status/20", origin: "link", fromAnotherApp: false });
  assert.deepEqual(JSON.parse(keptLinks([held])), [{ kind: "open", url: "https://x.com/jack/status/20", source: "web", replayed: true }]);
  assert.deepEqual(restoredLinks(keptLinks([held])), [{ kind: "open", url: "https://x.com/jack/status/20", source: "web" }]);
});

test("every kind of link survives being kept across a failed start", () => {
  const everyKind: { [Kind in IncomingLink["kind"]]: Extract<IncomingLink, { kind: Kind }> } = {
    open: { kind: "open", url: "https://example.com/", source: "web" },
    search: { kind: "search", query: "otters" },
    voiceSearch: { kind: "voiceSearch" },
    incognito: { kind: "incognito" },
    tab: { kind: "tab", id: "t1" },
    macTabs: { kind: "macTabs" },
    inbox: { kind: "inbox" },
    downloadFile: { kind: "downloadFile", id: "d1" },
  };
  const links = Object.values(everyKind);
  assert.deepEqual(restoredLinks(keptLinks(links)), links);
});

test("search, voice search and incognito open the tray, with the query filled when given", () => {
  assert.deepEqual(linkAction({ kind: "search", query: "otters " }, browsing), { kind: "searchNow", query: "otters" });
  assert.deepEqual(linkAction({ kind: "search", query: null }, browsing), { kind: "tray", query: "", incognito: false });
  assert.deepEqual(linkAction({ kind: "voiceSearch" }, browsing), { kind: "tray", query: "", incognito: false });
  assert.deepEqual(linkAction({ kind: "incognito" }, browsing), { kind: "tray", query: "", incognito: true });
});

test("voice search opens the voice screen once the phone can recognise speech", () => {
  assert.deepEqual(linkAction({ kind: "voiceSearch" }, { ...browsing, canSearchByVoice: true }), { kind: "voice" });
  assert.deepEqual(linkAction({ kind: "voiceSearch" }, { ...browsing, onboarding: true, canSearchByVoice: true }), { kind: "hold" });
});

test("a tab link switches to that tab when it is still open", () => {
  assert.deepEqual(linkAction({ kind: "tab", id: "t1" }, browsing), { kind: "switchTab", id: "t1" });
  assert.deepEqual(linkAction({ kind: "tab", id: "gone" }, browsing), { kind: "none" });
});

test("Mac tabs opens Spaces while syncing and Sync With Mac otherwise; the inbox link applies the inbox", () => {
  assert.deepEqual(linkAction({ kind: "macTabs" }, browsing), { kind: "spaces" });
  assert.deepEqual(linkAction({ kind: "macTabs" }, { ...browsing, syncEnabled: false }), { kind: "syncSettings" });
  assert.deepEqual(linkAction({ kind: "inbox" }, browsing), { kind: "inbox" });
  assert.deepEqual(linkAction({ kind: "downloadFile", id: "d1" }, browsing), { kind: "previewFile", id: "d1" });
});

test("while onboarding is up a link waits, except the inbox, and only the last one runs after it ends", () => {
  const onboarding = { ...browsing, onboarding: true };
  assert.deepEqual(linkAction({ kind: "open", url: "https://example.com/" }, onboarding), { kind: "hold" });
  assert.deepEqual(linkAction({ kind: "macTabs" }, onboarding), { kind: "hold" });
  assert.deepEqual(linkAction({ kind: "inbox" }, onboarding), { kind: "inbox" });
  assert.deepEqual(
    heldAfterOnboarding([
      { kind: "open", url: "https://a.example/" },
      { kind: "search", query: "x" },
      { kind: "open", url: "https://b.example/" },
    ]),
    [{ kind: "open", url: "https://b.example/" }],
  );
  assert.deepEqual(heldAfterOnboarding([]), []);
});

test("a link waiting at the end of onboarding is what shows, not the launch tray", () => {
  assert.equal(opensLaunchTray(true, []), true);
  assert.equal(opensLaunchTray(false, []), false);
  assert.equal(opensLaunchTray(true, [{ kind: "open", url: "https://example.com/" }]), false);
  assert.equal(opensLaunchTray(true, [{ kind: "inbox" }]), true);
});

test("a link leaves one surface: Spaces, Sync With Mac, a page or a tab close the tray, the voice screen and any sheet or menu first", () => {
  for (const link of [{ kind: "macTabs" }, { kind: "open", url: "https://example.com" }, { kind: "tab", id: "t1" }] as const) {
    assert.deepEqual(coversToClose(linkAction(link, browsing)), ALL_COVERS, link.kind);
    assert.deepEqual(coversToClose(linkAction(link, { ...browsing, syncEnabled: false })), ALL_COVERS, link.kind);
  }
  assert.ok(coversToClose(linkAction({ kind: "macTabs" }, browsing)).includes("tray"));
});

test("a link never lands behind History, Bookmarks or Downloads: a page, a tab, a search and voice search all close the library", () => {
  const closing = [
    linkAction({ kind: "open", url: "https://example.com" }, browsing),
    linkAction({ kind: "tab", id: "t1" }, browsing),
    linkAction({ kind: "search", query: null }, browsing),
    linkAction({ kind: "search", query: "otters" }, browsing),
    linkAction({ kind: "voiceSearch" }, { ...browsing, canSearchByVoice: true }),
  ];
  for (const action of closing) assert.ok(coversToClose(action).includes("library"), action.kind);
  assert.ok(!coversToClose(linkAction({ kind: "open", url: "https://example.com" }, { ...browsing, onboarding: true })).includes("library"));
});

test("an empty search link keeps the tray it reopens, voice keeps its screen, and links that do nothing close nothing", () => {
  assert.ok(!coversToClose(linkAction({ kind: "search", query: null }, browsing)).includes("tray"));
  assert.ok(coversToClose(linkAction({ kind: "search", query: null }, browsing)).includes("voice"));
  assert.ok(coversToClose(linkAction({ kind: "search", query: "otters" }, browsing)).includes("tray"));
  assert.ok(!coversToClose(linkAction({ kind: "voiceSearch" }, { ...browsing, canSearchByVoice: true })).includes("voice"));
  assert.deepEqual(coversToClose(linkAction({ kind: "tab", id: "gone" }, browsing)), []);
  assert.deepEqual(coversToClose(linkAction({ kind: "macTabs" }, { ...browsing, onboarding: true })), []);
  assert.deepEqual(coversToClose(linkAction({ kind: "inbox" }, browsing)), []);
});

test("words from a link search at once, a page shared on iPhone keeps the share origin, and a tab link restores an archived tab but never opens a private one", () => {
  assert.deepEqual(linkAction({ kind: "search", query: "   " }, browsing), { kind: "tray", query: "", incognito: false });
  assert.deepEqual(linkAction({ kind: "open", url: "https://example.com/", source: "share" }, { ...browsing, sharesAsShare: true }), { kind: "openUrl", url: "https://example.com/", origin: "share", fromAnotherApp: true });
  assert.deepEqual(linkAction({ kind: "open", url: "https://example.com/", source: "share" }, browsing), { kind: "openUrl", url: "https://example.com/", origin: "link", fromAnotherApp: true });
  assert.deepEqual(linkAction({ kind: "tab", id: "a1" }, browsing), { kind: "restoreTab", id: "a1" });
  assert.deepEqual(linkAction({ kind: "tab", id: "p1" }, browsing), { kind: "none" });
});

test("a voice link keeps the tray under the voice screen, so Cancel lands on it", () => {
  const covers = coversToClose(linkAction({ kind: "voiceSearch" }, { ...browsing, canSearchByVoice: true }));
  assert.ok(!covers.includes("tray") && !covers.includes("voice"));
  assert.deepEqual(coversToClose({ kind: "searchNow", query: "otters" }), ALL_COVERS);
});

test("links kept across launches come back as they were, at most ten, newest kept, and anything malformed is dropped", () => {
  const kept = [
    { kind: "open", url: "https://example.com/held", source: "web" },
    { kind: "search", query: "otters", source: "system" },
    { kind: "tab", id: "t1", source: "system" },
    { kind: "open", url: 42 },
    { kind: "launchMissiles" },
    "nope",
  ];
  assert.deepEqual(restoredLinks(JSON.stringify(kept)), [
    { kind: "open", url: "https://example.com/held", source: "web" },
    { kind: "search", query: "otters", source: "system" },
    { kind: "tab", id: "t1", source: "system" },
  ]);
  assert.deepEqual(restoredLinks(undefined), []);
  assert.deepEqual(restoredLinks("{"), []);
  const many = Array.from({ length: 14 }, (_, i) => ({ kind: "open", url: `https://example.com/${i}`, source: "web" }));
  assert.deepEqual(restoredLinks(keptLinks(many as never)).map((link) => (link as { url: string }).url), many.slice(4).map((link) => link.url));
});
