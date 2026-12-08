import { Platform } from "react-native";
import { labTrace } from "../../platform/lab";
import { pages } from "../../platform/pages";
import { showStartAfterClearing } from "../browse/store";
import { history } from "../history/store";
import { forgetHiddenHistory } from "../library/store";
import { useMedia } from "../media/store";
import { currentPreferences, setPreference } from "../settings/store";
import { readPreferences, writePreference } from "../store/browserDatabase";
import { browserDatabase } from "../store/database";
import { listenToPages, pageIsFullscreen } from "../pages/store";
import { forgetEveryTab } from "../tabs/store";
import { countUsage } from "../telemetry/telemetry";
import { showToast } from "../toasts/store";
import { launchClearWarning } from "./copy";
import { exitClear, leavingSignal, pictureInPictureHoldsClear, settledOrLongest, type ClearResult } from "./exitClear";
import { awayForPage } from "./pageTrips";

export const EXIT_CLEAR_SESSION_KEY = "privacy.clearDataOnExitPending";

let marked: boolean | null = null;

const sessionMarked = () => (marked ??= readPreferences(browserDatabase())[EXIT_CLEAR_SESSION_KEY] === "true");

function markSession(next: boolean) {
  writePreference(browserDatabase(), EXIT_CLEAR_SESSION_KEY, next ? "true" : null);
  marked = next;
}

function pictureInPictureOpen() {
  const media = Object.values(useMedia.getState().shelf).map((item) => ({ ...item, fullscreen: pageIsFullscreen(item.pageId) }));
  return pictureInPictureHoldsClear(media, currentPreferences().autoPictureInPicture, pages.pictureInPictureShown, waitFor);
}

const clearer = exitClear({
  enabled: () => currentPreferences().clearsDataOnExit,
  sessionMarked,
  markSession,
  markFailed: (error) => labTrace(`PAGELAB clear data on exit mark not saved: ${error instanceof Error ? error.message : String(error)}`),
  mustWait: () => awayForPage() || pictureInPictureOpen(),
  clearTabsAndHistory: () => {
    const tabsForgotten = forgetEveryTab();
    history().clear(null);
    forgetHiddenHistory(null);
    showStartAfterClearing();
    return tabsForgotten;
  },
  clearWebsiteData: async (stillCurrent) => {
    await pages.forgetNightShadeVerdicts(null);
    if (!stillCurrent()) return false;
    await pages.clearWebsiteData(["cache", "cookiesAndSiteData"], null);
    return pages.confirmsWebsiteDataDeletion();
  },
  cleared: (moment) => countUsage(moment === "launch" ? "data_cleared_at_launch" : "data_cleared_on_leaving"),
});

let launchClearing: Promise<ClearResult> | null = null;

export function clearDataLeftFromLastSession() {
  launchClearing = clearer.launched();
}

const waitFor = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

export function afterLaunchClear(run: () => void): Promise<void> | null {
  const clearing = launchClearing;
  launchClearing = null;
  if (!clearing) {
    run();
    return null;
  }
  return settledOrLongest(clearing, waitFor, clearer.launchTimedOut).then((outcome) => {
    run();
    const warning = launchClearWarning(outcome);
    if (warning) showToast({ ...warning, icon: "warning" });
  });
}

export const exitClearBecameActive = () => clearer.becameActive();

const SIGNAL = leavingSignal(Platform.OS);

export function clearDataOnLeaving() {
  if (SIGNAL === "appState") void clearer.left();
}

export function listenForLeaving() {
  if (SIGNAL !== "hostHidden") return;
  listenToPages((event) => {
    if (event.name === "pages.hostHidden") void clearer.left();
  });
}

export function setClearsDataOnExit(on: boolean) {
  setPreference("clearsDataOnExit", on);
  if (on) clearer.turnedOn();
  else clearer.turnedOff();
}
