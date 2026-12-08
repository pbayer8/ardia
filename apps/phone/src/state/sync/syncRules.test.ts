import assert from "node:assert/strict";
import test from "node:test";
import { NOW, status, view } from "../../../test/syncFixture.ts";
import { idleMacTabs, isPinnedOnMac, macTabIndex, pinKey, pinsOnTheirWay, pinsStillOnTheirWay, mergeSyncedHistory, spaceGroupColor, spaceRows, syncedBookmarks } from "./spaces.ts";
import {
  syncNowFeedback,
  chooseFolderTitle,
  couldNotSendDetail,
  createSendDedupe,
  createSendKey,
  isSyncQueuedOffline,
  pinAnnouncement,
  queuedSendDetail,
  queuedSendToast,
  sendDedupeKey,
  sendDisposition,
  sendingToast,
  connectMessage,
  setupStepLabel,
  abbreviatedAgo,
  deviceIcon,
  deviceSeen,
  isSyncConnected,
  orderedDevices,
  phraseFooter,
  profileOf,
  receivedSender,
  receivedToast,
  sendReceivers,
  shownProfile,
  syncBanner,
  inboxNotice,
  launchSpace,
  startupPatch,
  pickAfterView,
  scanJudge,
  syncedEngineName,
  syncHeroSubtitle,
  syncRowSubtitle,
  syncViewLoaded,
} from "./syncRules.ts";

test("the Sync With Mac row and page say what each phase needs, as SyncStatusWords does", () => {
  const off = status({ phase: "off", isEnabled: false, statusText: "Off" });
  assert.deepEqual(syncRowSubtitle(off), { text: "Every tab, anywhere.", isWarning: false });
  assert.deepEqual(syncHeroSubtitle(off), { text: "Your Mac’s tabs here, and this phone’s on your Mac.", isWarning: false });
  assert.deepEqual(syncRowSubtitle(status()), { text: "Updated just now", isWarning: false });
  assert.deepEqual(syncRowSubtitle(status({ phase: "needsFolderAccess", attention: "folder" })), { text: "Choose Your Sync Folder Again", isWarning: true });
  assert.deepEqual(syncRowSubtitle(status({ phase: "locked", attention: "phrase" })), { text: "Enter Recovery Phrase", isWarning: true });
  assert.deepEqual(syncRowSubtitle(status({ phase: "reset", attention: "reset" })), { text: "Out of Sync", isWarning: true });
  const stalled = status({ phase: "stalled", attention: "stalled", statusText: "Not syncing · Last synced 2 hours ago" });
  assert.deepEqual(syncRowSubtitle(stalled), { text: "Not syncing · Last synced 2 hours ago", isWarning: true });
  assert.equal(syncHeroSubtitle(stalled).isWarning, true);
});

test("connected means enabled and not locked, reset or off", () => {
  assert.equal(isSyncConnected(status()), true);
  assert.equal(isSyncConnected(status({ phase: "needsFolderAccess" })), true);
  assert.equal(isSyncConnected(status({ phase: "locked" })), false);
  assert.equal(isSyncConnected(status({ phase: "reset" })), false);
  assert.equal(isSyncConnected(status({ phase: "updated", isEnabled: false })), false);
});

test("the banner shows for trouble, with Fix only where the user must act", () => {
  assert.equal(syncBanner(status()), null);
  assert.deepEqual(syncBanner(status({ phase: "needsFolderAccess", statusText: "Choose your sync folder again to keep syncing." })), {
    icon: "folder",
    text: "Choose your sync folder again to keep syncing.",
    needsAction: true,
  });
  assert.equal(syncBanner(status({ phase: "locked" }))?.needsAction, true);
  assert.equal(syncBanner(status({ phase: "reset" }))?.icon, "reset");
  assert.equal(syncBanner(status({ phase: "offline" }))?.needsAction, false);
  assert.equal(syncBanner(status({ phase: "stalled" }))?.icon, "warning");
});

test("every connect result has the Compose wording, and a cancelled pick says nothing", () => {
  assert.equal(connectMessage({ result: "connected" }), null);
  assert.equal(connectMessage({ result: "cancelled" }), null);
  assert.equal(connectMessage({ result: "invalidPhrase", problem: "“zebraa” is not a valid recovery phrase word." }), "“zebraa” is not a valid recovery phrase word.");
  assert.match(connectMessage({ result: "mismatch" })!, /doesn’t match the synced data/);
  assert.match(connectMessage({ result: "noSyncData" })!, /no synced data in this folder yet/);
  assert.match(connectMessage({ result: "folderUnavailable" })!, /can’t open this folder/);
  assert.equal(connectMessage({ result: "keyStoreFailed" }), "Couldn’t save the sync key on this phone.");
  assert.equal(connectMessage({ result: "busy" }), "Ardia is still turning off sync. Try again in a moment.");
});

test("the phrase footer shows the problem, the all-clear, or where to find the words", () => {
  const check = { wordCount: 3, counterText: "3/24 words", isTooLong: false, problem: null, isValid: false };
  assert.equal(phraseFooter(check).tone, "hint");
  assert.equal(phraseFooter({ ...check, wordCount: 24, isValid: true }).text, "All 24 words check out.");
  assert.deepEqual(phraseFooter({ ...check, problem: "This recovery phrase is not valid. Please check for typos." }).tone, "problem");
});

test("devices list the others newest first and this phone last, with when each was seen", () => {
  const devices = orderedDevices(view().devices);
  assert.deepEqual(
    devices.map((d) => d.id),
    ["air", "studio", "phone"],
  );
  assert.equal(deviceSeen(devices[0]!, NOW, true), "Just Now");
  assert.equal(deviceSeen(devices[1]!, NOW, true), "3 hr. ago", "Compose's abbreviated relative time");
  assert.equal(deviceSeen(devices[2]!, NOW, true), "This Phone");
  assert.equal(deviceSeen({ ...devices[1]!, lastSeen: null }, NOW, true), "Not Yet Synced");
  assert.equal(deviceSeen(devices[1]!, NOW, false), "", "SwiftUI shows nothing for the other devices");
  assert.equal(deviceIcon("mac", "Shivam’s MacBook Air", false), "laptop");
  assert.equal(deviceIcon("mac", "Mac Studio", false), "desktop");
  assert.equal(deviceIcon("phone", "Pixel", false), "phone");
});

test("on iPhone a Mac's symbol follows its model, as SwiftUI's SyncDeviceSymbol does", () => {
  assert.equal(deviceIcon("mac", "Shivam’s MacBook Pro", true), "laptop");
  assert.equal(deviceIcon("mac", "Studio iMac", true), "desktop");
  assert.equal(deviceIcon("mac", "Mac Studio", true), "studio");
  assert.equal(deviceIcon("mac", "Mac mini", true), "mini");
  assert.equal(deviceIcon("mac", "Office", true), "desktop");
});

test("Android's abbreviated relative time: minutes, hours, calendar days within a week, then the date", () => {
  const now = new Date(2026, 10, 15, 14, 0).getTime();
  assert.equal(abbreviatedAgo(now - 5 * 60_000, now), "5 min. ago");
  assert.equal(abbreviatedAgo(now - 59 * 60_000, now), "59 min. ago");
  assert.equal(abbreviatedAgo(now - 2 * 3_600_000, now), "2 hr. ago");
  assert.equal(abbreviatedAgo(new Date(2026, 10, 14, 9, 0).getTime(), now), "1 day ago");
  assert.equal(abbreviatedAgo(new Date(2026, 10, 11, 9, 0).getTime(), now), "4 days ago");
  assert.equal(abbreviatedAgo(new Date(2026, 10, 3, 9, 0).getTime(), now), "Nov 3");
  assert.equal(abbreviatedAgo(new Date(2025, 11, 30, 9, 0).getTime(), now), "Dec 30, 2025");
});

test("a tab goes only to the profile's send targets that can take it, never to this phone", () => {
  assert.deepEqual(
    sendReceivers(view(), "work").map((d) => d.id),
    ["air"],
  );
  assert.deepEqual(
    sendReceivers(view(), "personal").map((d) => d.id),
    ["studio"],
  );
  assert.deepEqual(sendReceivers(view(), "missing"), []);
  const offline = view({ devices: view().devices.map((d) => (d.id === "air" ? { ...d, canReceiveTabs: false } : d)) });
  assert.deepEqual(sendReceivers(offline, "work"), []);
});

test("the selected profile falls back to the default, then the first", () => {
  assert.equal(profileOf(view(), "work")?.name, "Work");
  assert.equal(profileOf(view(), "gone")?.name, "Personal");
  assert.equal(profileOf(view({ profiles: [] }), "work"), null);
});

test("received tabs name their sender when there is one, else Your Mac", () => {
  assert.equal(receivedSender(["Mac Studio", "Mac Studio"]), "Mac Studio");
  assert.equal(receivedSender(["Mac Studio", "MacBook Air"]), "Your Mac");
  assert.equal(receivedSender([null, " "]), "Your Mac");
  assert.equal(receivedToast("Mac Studio", 1), "Tab from Mac Studio");
  assert.equal(receivedToast("Your Mac", 3), "3 Tabs from Your Mac");
});

test("Spaces lists tiles, pinned tabs and groups, bookmarks, then each device's tabs", () => {
  const work = view().profiles[1]!;
  const closed = spaceRows(work, new Set(), new Set());
  assert.deepEqual(
    closed.map((r) => r.kind),
    ["tiles", "tab", "group", "header", "folder", "header", "tab", "header", "tab"],
  );
  assert.equal(closed[1]!.kind === "tab" && closed[1]!.title, "github.com");
  const open = spaceRows(work, new Set(["group:g1", "folder:b1"]), new Set());
  assert.ok(open.some((r) => r.kind === "tab" && r.url === "https://plan.example/" && r.depth === 1));
  assert.ok(open.some((r) => r.kind === "tab" && r.url === "https://essay.example/" && r.depth === 1));
});

test("a device with many tabs shows eight and Show All until expanded", () => {
  const personal = view().profiles[0]!;
  const collapsed = spaceRows(personal, new Set(), new Set());
  assert.equal(collapsed.filter((r) => r.kind === "tab").length, 8);
  assert.equal(collapsed.at(-1)!.kind, "showAll");
  const expanded = spaceRows(personal, new Set(), new Set(["studio"]));
  assert.equal(expanded.filter((r) => r.kind === "tab").length, 12);
  const empty = spaceRows({ ...personal, deviceTabs: [] }, new Set(), new Set());
  assert.deepEqual(empty, [{ kind: "empty", key: "empty", name: "Personal" }]);
});

test("a page counts as pinned when the profile's bookmarks hold it, or a pin from this phone is on its way", () => {
  const work = view().profiles[1]!;
  assert.equal(isPinnedOnMac(work, "https://essay.example"), true);
  assert.equal(isPinnedOnMac(work, "http://essay.example/"), true);
  assert.equal(isPinnedOnMac(work, "https://mail.example/"), false);
  assert.equal(isPinnedOnMac(null, "https://essay.example/"), false);
  const sent = [pinKey("work", "https://new.example/a")];
  assert.equal(isPinnedOnMac(work, "https://new.example/a/", sent), true);
  assert.equal(isPinnedOnMac(view().profiles[0]!, "https://new.example/a", sent), false);
  assert.deepEqual(pinsStillOnTheirWay(sent, { profiles: view().profiles }), sent);
  const arrived = { ...work, bookmarks: [...work.bookmarks, { key: "b9", title: "A", url: "https://new.example/a", added: 3, root: null, children: null }] };
  assert.deepEqual(pinsStillOnTheirWay(sent, { profiles: [arrived] }), []);
});

test("the module's pending pins answer once a view carries them; the phone's own list only bridges until then", () => {
  const work = view().profiles[1]!;
  const sent = [pinKey("work", "https://new.example/a")];
  const pending = { profiles: [work], pendingPins: [{ profileSyncId: "work", url: "https://new.example/a" }] };
  assert.deepEqual(pinsStillOnTheirWay(sent, pending), []);
  assert.deepEqual(pinsStillOnTheirWay(sent, { profiles: [work], pendingPins: [] }), []);
  assert.equal(isPinnedOnMac(work, "https://new.example/a", pinsOnTheirWay(pending, [])), true);
  assert.equal(isPinnedOnMac(work, "https://new.example/a", pinsOnTheirWay({ pendingPins: [] }, [])), false);
  assert.equal(isPinnedOnMac(work, "https://new.example/a", pinsOnTheirWay({}, sent)), true);
});

test("the omnibox gets the Mac's history, bookmarks and open tabs for the selected profile", () => {
  const work = view().profiles[1]!;
  const merged = mergeSyncedHistory([{ url: "https://linear.example/", title: "", favicon: null, visits: 1, lastVisit: NOW }], work.history);
  assert.deepEqual(merged, [{ url: "https://linear.example/", title: "Linear", favicon: null, visits: 10, lastVisit: NOW }]);
  assert.deepEqual(
    syncedBookmarks(work).map((b) => b.url),
    ["https://essay.example/", "https://mail.example/", "https://docs.example/", "https://docs.example/spec"],
  );
  assert.equal(macTabIndex(work, view().devices).get("linear.example"), "Shivam’s MacBook Air");
  assert.equal(macTabIndex(work, view().devices).has("phone.example"), false);
  assert.deepEqual(idleMacTabs(work, view().devices), [{ url: "https://linear.example/", title: "Linear", deviceName: "Shivam’s MacBook Air" }]);
});

test("the Mac's search engine carries over", () => {
  const engines = [
    { id: "google", name: "Google" },
    { id: "duckduckgo", name: "DuckDuckGo" },
  ];
  assert.equal(syncedEngineName({ engineId: "duckduckgo", customEngines: [] }, engines), "DuckDuckGo");
  assert.equal(syncedEngineName({ engineId: "k", customEngines: [{ id: "k", name: "Kagi Work" }] }, engines), "Kagi Work");
  assert.equal(syncedEngineName({ engineId: "custom", customEngines: [] }, engines), "Custom");
});

test("a set-aside inbox shows the module's message and that Sync Now tries again", () => {
  assert.equal(inboxNotice(status()), null);
  assert.equal(inboxNotice(status({ inboxProblem: "  " })), null);
  assert.deepEqual(inboxNotice(status({ inboxProblem: "Ardia set aside some tabs and history changes from your Mac it couldn’t read." })), {
    message: "Ardia set aside some tabs and history changes from your Mac it couldn’t read.",
    footer: "Sync couldn’t read some changes your Mac sent and set that file aside. Sync Now tries again.",
  });
});

test("a scanned code is used when it is a valid phrase, rejected once otherwise, and the same code twice is ignored", () => {
  const judge = scanJudge((payload) => payload.trim().split(/\s+/).length === 24);
  const phrase = Array.from({ length: 24 }, (_, i) => `word${i}`).join(" ");
  assert.deepEqual(judge("https://ardia.dev"), { kind: "reject" });
  assert.deepEqual(judge("https://ardia.dev"), { kind: "repeat" });
  assert.deepEqual(judge(` ${phrase} `), { kind: "accept", phrase });
  assert.deepEqual(judge(` ${phrase} `), { kind: "repeat" });
});

test("the switcher marks the profile the view shows, even before the user has picked one", () => {
  const unpicked = view({ selectedProfileId: null, shownProfileId: "personal" });
  assert.equal(shownProfile(unpicked, status({ selectedProfileId: null }))?.syncId, "personal");
  assert.equal(shownProfile(view({ shownProfileId: "work" }), status({ selectedProfileId: null }))?.syncId, "work");
  assert.equal(shownProfile(view({ shownProfileId: "gone", selectedProfileId: null }), status({ selectedProfileId: null }))?.syncId, "personal");
  assert.equal(shownProfile(view({ shownProfileId: undefined }), status({ selectedProfileId: "work" }))?.syncId, "work");
  assert.equal(shownProfile(view({ shownProfileId: "work" }), status({ isEnabled: false })), null);
});

test("the launch look follows the space just picked while sync's view still shows the one before", () => {
  const before = view({ selectedProfileId: "work", shownProfileId: "work" });
  assert.equal(launchSpace(before, status({ selectedProfileId: "work" }), "personal")?.syncId, "personal");
  assert.equal(launchSpace(before, status({ selectedProfileId: "personal" }), "personal")?.syncId, "personal");
  assert.equal(launchSpace(before, status({ selectedProfileId: "work" }), null)?.syncId, "work");
  assert.equal(launchSpace(before, status({ selectedProfileId: "work" }), "gone")?.syncId, "work");
  assert.equal(launchSpace(before, status({ isEnabled: false }), "personal"), null);
});

test("once sync's view confirms the picked space, a status that hasn't caught up never takes the launch look back", () => {
  const confirmed = view({ selectedProfileId: "personal", shownProfileId: "personal" });
  assert.equal(launchSpace(confirmed, status({ selectedProfileId: "work" }), pickAfterView("personal", confirmed))?.syncId, "personal");
});

test("a picked space is let go once sync's view shows it", () => {
  assert.equal(pickAfterView("personal", view({ selectedProfileId: "work" })), "personal");
  assert.equal(pickAfterView("personal", view({ selectedProfileId: "personal" })), null);
  assert.equal(pickAfterView(null, view()), null);
});

test("sync's view counts as loaded only once a real view has come and native has read its cached spaces", () => {
  assert.equal(syncViewLoaded(view({ profiles: [], selectedProfileId: null, cacheRead: false }), true), false);
  assert.equal(syncViewLoaded(view({ cacheRead: true }), true), true);
  assert.equal(syncViewLoaded(view(), true), true);
  assert.equal(syncViewLoaded(view({ cacheRead: true }), false), false);
});

test("the startup fetch never replaces a status or view an event already brought", () => {
  const fetchedView = view({ cacheRead: false, profiles: [] });
  const fetchedStatus = status({ selectedProfileId: "personal" });
  assert.deepEqual(startupPatch(fetchedStatus, fetchedView, { status: false, view: false }), { status: fetchedStatus, view: fetchedView });
  assert.deepEqual(startupPatch(fetchedStatus, fetchedView, { status: true, view: true }), {});
  assert.deepEqual(startupPatch(fetchedStatus, null, { status: false, view: false }), { status: fetchedStatus });
  assert.deepEqual(startupPatch(null, fetchedView, { status: false, view: true }), {});
});

test("a synced group takes its Mac colour by name or hex", () => {
  assert.equal(spaceGroupColor("Teal"), "#30B0C7");
  assert.equal(spaceGroupColor("grey"), "#8E8E93");
  assert.equal(spaceGroupColor("#a1b2c3"), "#A1B2C3");
  assert.equal(spaceGroupColor("#abc"), null);
  assert.equal(spaceGroupColor("chartreuse"), null);
  assert.equal(spaceGroupColor(null), null);
});

test("a setup step tells a screen reader whether it is done, now or later", () => {
  assert.equal(setupStepLabel(1, true, false), "Step 1, done");
  assert.equal(setupStepLabel(2, false, true), "Step 2");
  assert.equal(setupStepLabel(2, false, false), "Step 2, later");
});

test("after a folder was picked and didn't connect, the button offers another folder", () => {
  assert.equal(chooseFolderTitle(null), "Choose Folder…");
  assert.equal(chooseFolderTitle("invalidPhrase"), "Choose Folder…");
  assert.equal(chooseFolderTitle("folderUnavailable"), "Choose Folder…");
  assert.equal(chooseFolderTitle("noSyncData"), "Choose Another Folder…");
  assert.equal(chooseFolderTitle("mismatch"), "Choose Another Folder…");
});

test("pinning from the iPhone page menu answers in its title; elsewhere, and on Android, with a toast", () => {
  const ios = { pinFeedbackInMenu: true, alreadyPinnedToast: "Already Pinned to Your Mac" };
  const android = { pinFeedbackInMenu: false, alreadyPinnedToast: "Pinned to Your Mac" };
  assert.deepEqual(pinAnnouncement("pinned", true, ios), { where: "title", text: "Pinned to Mac" });
  assert.deepEqual(pinAnnouncement("alreadyPinned", true, ios), { where: "title", text: "Already Pinned to Mac" });
  assert.deepEqual(pinAnnouncement("alreadyPinned", false, ios), { where: "toast", text: "Already Pinned to Your Mac", icon: "star" });
  assert.deepEqual(pinAnnouncement("failed", true, ios), { where: "toast", text: "Couldn’t Pin to Your Mac", icon: "warning" });
  assert.deepEqual(pinAnnouncement("pinned", true, android), { where: "toast", text: "Pinned to Your Mac", icon: "star" });
  assert.deepEqual(pinAnnouncement("alreadyPinned", true, android), { where: "toast", text: "Pinned to Your Mac", icon: "star" });
});

test("Sync Now answers with a success tap once updated and an error tap when it stalls, goes offline or needs the user, as Compose's SyncPage", () => {
  assert.equal(syncNowFeedback("updated"), "success");
  for (const phase of ["stalled", "offline", "needsFolderAccess", "locked", "reset"] as const) assert.equal(syncNowFeedback(phase), "error");
  for (const phase of ["off", "starting", "updating"] as const) assert.equal(syncNowFeedback(phase), null);
});

test("merging the Mac's history keeps row objects between feeds, so search caches keyed on rows still hit", () => {
  const work = view().profiles[1]!;
  const linear = { url: "https://linear.example/", title: "", favicon: null, visits: 1, lastVisit: NOW };
  const own = { url: "https://own.example/", title: "Own", favicon: null, visits: 2, lastVisit: NOW };
  const first = mergeSyncedHistory([linear, own], work.history);
  const second = mergeSyncedHistory([linear, own], work.history);
  assert.notEqual(second, first);
  assert.deepEqual(second, first);
  for (let i = 0; i < first.length; i++) assert.equal(second[i], first[i]);
  assert.equal(first.find((row) => row.url === own.url), own);
  assert.equal(linear.visits, 1);
  const revisited = { ...linear, visits: 2 };
  const third = mergeSyncedHistory([revisited, own], work.history);
  assert.equal(third.find((row) => row.url === linear.url)!.visits, 11);
  assert.equal(syncedBookmarks(work), syncedBookmarks(work));
  const devices = view().devices;
  assert.equal(macTabIndex(work, devices), macTabIndex(work, devices));
});

test("queued send feedback names each offline, stalled, or folder-access state honestly", () => {
  assert.equal(isSyncQueuedOffline("offline"), true);
  assert.equal(isSyncQueuedOffline("stalled"), true);
  assert.equal(isSyncQueuedOffline("needsFolderAccess"), true);
  assert.equal(isSyncQueuedOffline("updated"), false);
  assert.equal(queuedSendToast("MacBook"), "Queued for MacBook");
  assert.equal(queuedSendDetail("offline"), "Will send when online.");
  assert.equal(queuedSendDetail("stalled"), "Will send when sync catches up.");
  assert.equal(queuedSendDetail("needsFolderAccess"), "Choose your sync folder to send.");
  assert.equal(couldNotSendDetail("needsFolderAccess"), "Choose your sync folder in Settings and try again.");
  assert.equal(couldNotSendDetail("offline"), "Check your connection and try again.");
});

test("send dedupe blocks rapid repeats, retries failures, separates profiles, and prunes expired entries", () => {
  const dedupe = createSendDedupe(3000);
  const personal = sendDedupeKey("t1", "mac", "personal", "https://ardia.dev");
  const work = sendDedupeKey("t1", "mac", "work", "https://ardia.dev");
  assert.equal(dedupe.tryStart(personal, 1000), true);
  assert.equal(dedupe.tryStart(personal, 1050), false);
  dedupe.finish(personal, false, 1100);
  assert.equal(dedupe.tryStart(personal, 1200), true);
  dedupe.finish(personal, true, 1250);
  assert.equal(dedupe.tryStart(personal, 4000), false);
  assert.equal(dedupe.tryStart(work, 4000), true);
  dedupe.finish(work, true, 4010);
  assert.equal(dedupe.size(), 2);
  assert.equal(dedupe.tryStart(personal, 4250), true);
  assert.equal(dedupe.size(), 1);
  dedupe.finish(personal, true, 7500);
  assert.equal(dedupe.size(), 1);
});

test("sendDisposition distinguishes published, queued, missingSpace, oversized, and unknown states", () => {
  assert.equal(sendingToast("MacBook"), "Sending to MacBook…");
  assert.equal(sendDisposition("updated", false, "queued", false), "queued");
  assert.equal(sendDisposition("updated", false, null, false), "queued");
  assert.equal(sendDisposition("updated", false, "missingSpace", false), "failed");
  assert.equal(sendDisposition("updated", false, "oversized", false), "failed");
  assert.equal(sendDisposition("updated", true, "queued", false), "sending");
  assert.equal(sendDisposition("offline", false, "queued", false), "queued");
  assert.equal(sendDisposition("offline", false, "published", false), "sent");
  assert.equal(sendDisposition("stalled", false, "queued", false), "queued");
  assert.equal(sendDisposition("updated", false, "published", false), "sent");
  assert.equal(sendDisposition("updated", false, "queued", true), "sent");
  assert.equal(queuedSendDetail("updated"), "Will send when sync catches up.");
  assert.equal(couldNotSendDetail("updated", "missingSpace"), "This Space isn’t synced on your Mac anymore.");
  assert.equal(couldNotSendDetail("updated", "oversized"), "This link is too large for Google Drive sync.");
  assert.match(createSendKey(), /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
});
