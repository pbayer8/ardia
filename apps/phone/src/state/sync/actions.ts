import { createConnectSession } from "./connectSession";
import { haptics } from "../app/haptics";
import { isDemoSession } from "../app/launchFlags";
import { sync, type ConnectResult, type PhraseCheck, type SyncedDevice } from "../../platform/sync";
import { choiceAfterMatchToggle, type ProfileLook } from "../../lib/profileLook";
import { actionWords } from "../../lib/sharedWords";
import { pasteText } from "../../platform/system";
import { openTab, showDeck, useBrowse } from "../browse/store";
import { history } from "../history/store";
import { useOnboarding } from "../onboarding/store";
import { settled } from "../pages/store";
import { webHost } from "../../lib/url";
import { applySearchEngine, feedSources } from "../search/store";
import type { ColorChoice } from "../settings/preferences";
import { setPreference } from "../settings/store";
import { noteStopSyncing } from "../settings/passwords";
import { historyCuts, withoutOwnTabs } from "../tabs/received";
import { labTrace } from "../../platform/lab";
import { currentTabs, openNewTab, receiveSentTabs, setIncognito, updateTabById, useTabs } from "../tabs/store";
import { tabForRemote } from "../tabs/pinnedTabs";
import { isSyncableUrl, type BrowserTab } from "../tabs/tabModels";
import { findTab } from "../tabs/tabsState";
import { moveTargets } from "../tabs/spaces";
import { showToast, TOAST_LONG_DURATION_MS, updateToast } from "../toasts/store";
import { isPinnedOnMac, pinsOnTheirWay } from "./spaces";
import { noteLocalChange, notePinSent, pickSpace, selectedProfile, selectedProfileId, startSyncSources, syncData, useSync } from "./store";
import { copy } from "../../lib/platformCopy";
import { countUsage, usageCountingWindow } from "../telemetry/telemetry";
import {
  CONNECTED_TOAST,
  couldNotSendDetail,
  couldNotSendToast,
  createSendDedupe,
  createSendKey,
  pinAnnouncement,
  type PinOutcome,
  queuedSendDetail,
  queuedSendToast,
  receivedSender,
  receivedToast,
  sendDedupeKey,
  sendDisposition,
  sendingToast,
  sendReceivers,
  sentDetail,
  sentToast,
  SYNC_TO_PIN_TOAST,
} from "./syncRules";

const quietly = (call: () => Promise<unknown>) => void settled(call, undefined);

let applying = false;
let again = false;
let held: BrowserTab[] = [];

function announce(opened: BrowserTab[]) {
  if (useOnboarding.getState().showing) {
    held = [...held, ...opened];
    return;
  }
  const ids = opened.map((tab) => tab.id);
  const sender = receivedSender(opened.map((tab) => tab.receivedFromDevice));
  showToast(receivedToast(sender, ids.length), /iphone|android/i.test(sender) ? "iphone" : "laptop", TOAST_LONG_DURATION_MS, {
    label: ids.length === 1 ? actionWords.open : actionWords.showTabs,
    run: () => {
      if (ids.length === 1 && findTab(currentTabs(), ids[0]!)) openTab(ids[0]!);
      else void showDeck();
    },
  });
  quietly(() => sync.clearIncoming());
}

export async function applyInbox(): Promise<number> {
  if (isDemoSession()) return 0;
  if (applying) {
    again = true;
    return 0;
  }
  applying = true;
  let total = 0;
  try {
    do {
      again = false;
      const entries = await settled(() => sync.inbox(), []);
      if (!entries.length) continue;
      const { kept, own } = withoutOwnTabs(
        entries.flatMap((entry) => entry.received),
        sync.deviceId(),
      );
      for (const tab of own) labTrace(`PAGELAB tab dropped as the phone's own: received key ${tab.key} from device ${tab.fromDeviceId}`);
      const opened = receiveSentTabs(kept);
      for (const removal of entries.flatMap((entry) => entry.removals)) {
        for (const cut of historyCuts(removal)) history().removeVisits(cut.urls, cut.profileSyncId);
      }
      await settled(() => sync.inboxApplied(entries.map((entry) => entry.id)), undefined);
      feedSources();
      total += opened.length;
      if (opened.length) announce(opened);
    } while (again);
  } finally {
    applying = false;
  }
  return total;
}

export function startSync() {
  startSyncSources(() => void applyInbox());
  let listing = useTabs.getState().listing;
  useTabs.subscribe((tabs) => {
    if (tabs.listing === listing) return;
    listing = tabs.listing;
    noteLocalChange();
  });
  let enabled = syncData().status.isEnabled;
  let profile = selectedProfileId();
  let view = syncData().view;
  useSync.subscribe((state) => {
    const nowProfile = selectedProfileId();
    if (state.status.isEnabled === enabled && nowProfile === profile && state.view === view) return;
    enabled = state.status.isEnabled;
    profile = nowProfile;
    view = state.view;
    applySearchEngine();
    feedSources();
  });
  useOnboarding.subscribe((state) => {
    if (state.showing || !held.length) return;
    const waiting = held.filter((tab) => findTab(currentTabs(), tab.id));
    held = [];
    if (waiting.length) announce(waiting);
  });
}

const OFF_CHECK: PhraseCheck = { wordCount: 0, counterText: "0/24 words", isTooLong: false, problem: null, isValid: false };

export function checkPhrase(phrase: string): PhraseCheck {
  try {
    return sync.check(phrase);
  } catch {
    const count = phrase.trim() ? phrase.trim().split(/\s+/).length : 0;
    return { ...OFF_CHECK, wordCount: count, counterText: count > 24 ? "too many words" : `${count}/24 words`, isTooLong: count > 24 };
  }
}

export async function connectSync(phrase: string): Promise<ConnectResult> {
  const result = await settled(() => sync.connect(phrase), { result: "folderUnavailable" } as ConnectResult);
  if (result.result === "connected") showToast(CONNECTED_TOAST, "checkmark");
  return result;
}

export const canPickSyncFolderFirst = () => {
  try {
    return sync.canPickFolderFirst();
  } catch {
    return false;
  }
};

export const syncConnectSession = () =>
  createConnectSession<ConnectResult>(
    {
      pickFolder: () => sync.pickFolder(),
      connect: async (phrase, folder) => {
        const result = await sync.connect(phrase, folder);
        if (result.result === "connected") showToast(CONNECTED_TOAST, "checkmark");
        return result;
      },
      forgetFolder: (folder) => sync.forgetFolder(folder),
    },
    (phrase) => checkPhrase(phrase).isValid,
  );

export const offersGoogleDrive = (): boolean => {
  try {
    return sync.offersGoogleDrive();
  } catch {
    return false;
  }
};

export async function useGoogleDrive(phrase: string | null = null): Promise<ConnectResult> {
  const result = await settled(() => sync.useGoogleDrive(phrase), { result: "folderUnavailable" } as ConnectResult);
  if (phrase && result.result === "connected") showToast(CONNECTED_TOAST, "checkmark");
  return result;
}

export const changeSyncFolder = (): Promise<ConnectResult> => settled(() => sync.changeFolder(), { result: "folderUnavailable" } as ConnectResult);

export const pastedText = () => settled(() => pasteText(), "");

export const stopSyncing = async () => {
  const removed = await settled(() => sync.stopSyncing(), undefined);
  await noteStopSyncing(removed);
};

export const acknowledgeSyncReset = () => settled(() => sync.acknowledgeReset(), undefined);

export const syncNow = () => settled(() => sync.syncNow(), undefined);

export const setDeviceName = (name: string) => quietly(() => sync.setDeviceName(name));

export const selectProfile = (profileSyncId: string) => pickSpace(profileSyncId);

export function matchMyMac(on: boolean, look: ProfileLook) {
  const choice = choiceAfterMatchToggle(on, look, "plum") as ColorChoice | null;
  if (choice === "custom" && look.custom) setPreference("customTheme", look.custom.theme);
  setPreference("colorChoice", choice);
}

export function sendTargetsFor(tab: BrowserTab | null): SyncedDevice[] {
  if (!tab || tab.isPrivate || !syncData().status.isEnabled || !isSyncableUrl(tab.url)) return [];
  return sendReceivers(syncData().view, tab.profileSyncId ?? selectedProfileId());
}

export const spaceMoveTargets = (tab: BrowserTab) => moveTargets(currentTabs().spaces, syncData().view.profiles, tab);

const sendDedupe = createSendDedupe(3000);

export async function sendTab(tab: BrowserTab, device: SyncedDevice) {
  if (!isSyncableUrl(tab.url)) return;
  const profileSyncId = tab.profileSyncId ?? selectedProfileId();
  const key = sendDedupeKey(tab.id, device.id, profileSyncId, tab.url);
  if (!sendDedupe.tryStart(key, Date.now())) {
    haptics.selection();
    return;
  }
  let sent = false;
  try {
    const countUsage = usageCountingWindow();
    const sendKey = createSendKey();
    sent = await settled(() => sync.send({ url: tab.url, title: tab.title, deviceId: device.id, profileSyncId, fromPrivateTab: tab.isPrivate, key: sendKey }), false);
    const afterEnqueue = (await settled(() => sync.status(), null)) ?? syncData().status;
    if (sent) {
      if (!tab.isPrivate) countUsage("tabs_sent");
      const toastKey = `send-tab:${sendKey}`;
      const detail = sentDetail(webHost(tab.url), tab.isPrivate);
      if (afterEnqueue.isDemo) {
        showToast({ key: toastKey, stage: "sent", title: sentToast(device.name), detail, icon: "sent" });
      } else {
        const queuedInitially = afterEnqueue.phase === "offline" || afterEnqueue.phase === "stalled" || afterEnqueue.phase === "needsFolderAccess";
        const toastId = queuedInitially
          ? showToast({ key: toastKey, stage: "queued", title: queuedSendToast(device.name), detail: queuedSendDetail(afterEnqueue.phase), icon: "sent" })
          : showToast({ key: toastKey, stage: "sending", title: sendingToast(device.name), detail, icon: "sent" });
        void settled(() => sync.syncNow(), undefined).then(async () => {
          const [state, confirmed] = await Promise.all([
            settled(() => sync.sendState(sendKey), null),
            settled(() => sync.status(), null),
          ]);
          const status = confirmed ?? syncData().status;
          const disposition = sendDisposition(status.phase, false, state, status.isDemo);
          if (disposition === "sent") {
            updateToast(toastId, { key: toastKey, stage: "sent", title: sentToast(device.name), detail, icon: "sent" });
          } else if (disposition === "failed") {
            updateToast(toastId, { key: toastKey, stage: "failed", title: couldNotSendToast(device.name), detail: couldNotSendDetail(status.phase, state), icon: "warning" });
          } else if (!queuedInitially || status.phase !== afterEnqueue.phase) {
            updateToast(toastId, { key: toastKey, stage: "queued", title: queuedSendToast(device.name), detail: queuedSendDetail(status.phase), icon: "sent" });
          }
        });
      }
    } else showToast({ title: couldNotSendToast(device.name), detail: couldNotSendDetail(afterEnqueue.phase), icon: "warning" });
  } finally {
    sendDedupe.finish(key, sent, Date.now());
  }
}

export const isTabPinned = (tab: BrowserTab | null) => Boolean(tab && syncData().status.isEnabled && isPinnedOnMac(selectedProfile(), tab.url, pinsOnTheirWay(syncData().view, syncData().pinsOnTheirWay)));

export async function pinToMac(tab: BrowserTab, onSetup: () => void, showInTitle: ((text: string) => void) | null = null) {
  if (tab.isPrivate || !isSyncableUrl(tab.url)) return;
  if (!syncData().status.isEnabled) {
    showToast(SYNC_TO_PIN_TOAST, "laptop", undefined, { label: actionWords.setUp, run: onSetup });
    return;
  }
  const announce = (outcome: PinOutcome) => {
    const said = pinAnnouncement(outcome, showInTitle !== null, copy());
    if (said.where === "title") {
      showInTitle?.(said.text);
      if (outcome === "pinned") haptics.success();
    }
    else showToast(said.text, said.icon);
  };
  if (isTabPinned(tab)) {
    announce("alreadyPinned");
    return;
  }
  const countUsage = usageCountingWindow();
  const pinned = await settled(() => sync.pinToMac({ url: tab.url, title: tab.title, profileSyncId: tab.profileSyncId }), false);
  if (pinned) {
    notePinSent(tab.profileSyncId ?? selectedProfileId(), tab.url);
    countUsage("pins_to_mac");
  }
  announce(pinned ? "pinned" : "failed");
}

export const opensRemotely = (url: string) => /^https?:\/\//i.test(url);

export function openRemote(url: string, title: string, profileSyncId: string | null, pinnedKey: string | null = null) {
  if (!opensRemotely(url)) return;
  useBrowse.setState({ sheet: null });
  setIncognito(false);
  if (profileSyncId && syncData().status.isEnabled && profileSyncId !== selectedProfileId()) selectProfile(profileSyncId);
  const profile = profileSyncId ?? selectedProfileId();
  const existing = tabForRemote(currentTabs().open, url, profile, pinnedKey);
  if (existing) {
    if (existing.how === "sameAddress" && pinnedKey) updateTabById(existing.tab.id, { pinnedKey });
    if (existing.how === "movedOn") countUsage("pinned_tabs_refound");
    openTab(existing.tab.id);
    return;
  }
  const tab = openNewTab({ url, title, origin: "sync", profileSyncId: profile, isPrivate: false, pinnedKey });
  openTab(tab.id);
}
