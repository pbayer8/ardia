import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const PAGE_DIR = dirname(fileURLToPath(import.meta.url));
const ACTIONS_PATH = resolve(PAGE_DIR, "actions.ts");
const PAGE_MENU_WORDS_PATH = resolve(PAGE_DIR, "..", "..", "components", "browsing", "PageMenuWords.tsx");

type StoreState = Record<string, unknown>;

function createStore<T extends StoreState>(initial: T) {
  let state = { ...initial };
  const listeners = new Set<(next: T, prev: T) => void>();
  return {
    getState: () => state,
    setState: (patch: Partial<T> | ((cur: T) => Partial<T>)) => {
      const prev = state;
      const delta = typeof patch === "function" ? patch(prev) : patch;
      state = { ...prev, ...delta };
      for (const listener of listeners) listener(state, prev);
    },
    subscribe: (listener: (next: T, prev: T) => void) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

function loadActions({ os, sharesWithPrint }: { os: "ios" | "android"; sharesWithPrint: boolean }) {
  const tab = { id: "tab-1", url: "https://example.com/article", title: "Example", isPrivate: false };
  const pageUiStore = createStore({
    menuOpen: false,
    menuOpening: 0,
    menuPage: "main",
    menuDocked: false,
    titleFeedback: null,
    menuSite: null,
    menuTranslation: null,
    zoomLevels: [0.5, 1, 2],
    translationAsk: null,
    findOpen: false,
    findIsPrivate: false,
    findQuery: "",
    readerTabId: null,
    press: null,
  });
  const tabsStore = createStore({ selectedId: tab.id, tabs: [tab] });
  const pagesStore = createStore({ navigation: { [tab.id]: { url: tab.url, isLoading: false } } });
  const browseStore = createStore({ surface: "browsing" });
  const libraryStore = createStore({ open: false });

  const sharePageCalls: Array<{ pageId: string; url: string; title: string }> = [];
  const shareLinkCalls: Array<{ url: string; title: string }> = [];

  const mocks: Record<string, unknown> = {
    "react-native": { Platform: { OS: os } },
    "@ardia/core/src/cleanUrl.ts": { cleanUrl: (u: string) => u, cleanLinkTitle: (t: string, u: string) => t || u },
    "../../platform/blocking": { blocking: { isEnabledForSite: async () => true, setEnabledForSite: async () => undefined } },
    "../media/store": { returnToMediaTab: () => undefined, startMediaSettings: () => undefined, takeMediaEvent: () => undefined, webVideoCount: () => 0 },
    "../../platform/downloads": { downloads: {} },
    "../../platform/pages": {
      pages: {
        nightShade: async () => ({ mode: "disabled" }),
        capabilities: async () => ({ pageZoomLevels: [0.5, 1, 2] }),
        translation: async () => null,
        sharesWithPrint: () => sharesWithPrint,
        canPrint: () => true,
        canAddToHomeScreen: () => false,
        canSummarize: () => false,
        hasSystemFind: () => false,
      },
    },
    "../privacy/pageTrips": { whileAwayForPage: async <T,>(fn: () => Promise<T>) => fn() },
    "../../platform/system": {
      copyLink: async () => undefined,
      openExternal: async () => true,
      preferredLanguage: () => "en",
      pressHaptic: () => undefined,
      shareLink: async (url: string, title: string) => {
        shareLinkCalls.push({ url, title });
      },
      sharePageWithPrint: async (pageId: string, url: string, title: string) => {
        sharePageCalls.push({ pageId, url, title });
        return null;
      },
      successHaptic: () => undefined,
      syncOffered: () => false,
    },
    "../browse/store": {
      cancelSearch: () => undefined,
      closeArchive: () => undefined,
      closeTabBackToOpeningApp: () => false,
      deckPullCommitted: () => undefined,
      openTab: () => undefined,
      showDeck: () => undefined,
      takeSheetFromSettings: () => undefined,
      useBrowse: browseStore,
    },
    "../search/omnibox": { display: (url: string) => ({ host: new URL(url).host }) },
    "../search/store": { prepareSearch: () => undefined, presentSearch: () => undefined, searchState: () => ({}) },
    "../settings/store": { setPreference: () => undefined },
    "../pages/store": {
      listenToPages: () => () => undefined,
      openPageInBackground: () => undefined,
      pageHandle: () => null,
      pageIsFullscreen: () => false,
      pageRequest: () => null,
      settled: async <T,>(fn: () => Promise<T>, fallback: T) => {
        try {
          return await fn();
        } catch {
          return fallback;
        }
      },
      storeFind: () => undefined,
      storeFullscreen: () => undefined,
      storeRequest: () => undefined,
      usePages: pagesStore,
    },
    "../tabs/store": {
      closeTabById: () => undefined,
      currentTabs: () => tabsStore.getState(),
      openNewTab: () => undefined,
      useTabs: tabsStore,
    },
    "../tabs/tabModels": { isSyncableUrl: (u: string) => u.startsWith("http://") || u.startsWith("https://") },
    "../tabs/tabsState": { findTab: (s: { tabs: Array<typeof tab> }, id: string) => s.tabs.find((t) => t.id === id) },
    "./pageMenu": { blockersToast: () => "", searchQuery: () => null, translationAsks: () => false, translationUrl: (u: string) => u },
    "./pagePrompts": { backLayer: () => null, pressPlan: () => null },
    "./pageDownloads": {
      downloadCancelledElsewhere: () => undefined,
      downloadDropped: () => undefined,
      downloadFinished: () => undefined,
      downloadRetryRequested: () => undefined,
      downloadsProgressed: () => undefined,
      downloadStarted: () => undefined,
      watchDownloadSlot: () => undefined,
    },
    "../onboarding/store": { onboardingBack: () => false },
    "../settings/sitePermissions": { refreshSitePermissions: () => undefined },
    "../settings/actions": { refreshSettings: () => undefined },
    "../settings/appearance": { notePageDark: () => undefined },
    "../settings/nav": { openSettings: () => undefined, openSettingsPage: () => undefined, popSettings: () => undefined, pushSettings: () => undefined },
    "../sync/actions": { pinToMac: async () => "failed", sendTab: async () => false },
    "./linkCopy": { linkToCopy: (u: string) => u },
    "./store": { pageUi: () => pageUiStore.getState(), usePageUi: pageUiStore },
    "./menuTiming": { endMenuTiming: () => undefined, markMenuPhase: () => undefined, markMenuPressed: () => undefined },
    "./findTiming": { markFindPhase: () => undefined, markFindPressed: () => undefined },
    "../voice/store": { closeVoiceSearch: () => undefined, useVoice: createStore({ open: false }) },
    "../../platform/network": { addOnlineAgainListener: () => () => undefined },
    "../telemetry/telemetry": { countUsage: () => undefined, usageCountingWindow: () => 0 },
    "../../lib/telemetrySchema": { geminiNanoMissingCount: () => undefined, pageSummaryOpenedCount: () => undefined, pageSummarySettledCounts: () => [] },
    "../pageSummary/enabled": { pageSummariesEnabled: () => false, pageSummariesRevision: () => 0, refreshPageSummariesEnabled: () => undefined },
    "../browse/archiveCard": { dismissArchiveCard: () => undefined },
    "../../lib/platformCopy": { copy: () => ({ pinFeedbackInMenu: false, alreadyPinnedToast: "" }) },
    "../../platform/launch": { launchValues: () => ({}) },
    "../sync/store": { syncData: () => ({}) },
    "../library/store": { libraryBack: () => false, useLibrary: libraryStore, closeLibrary: () => undefined },
    "../toasts/store": { showToast: () => undefined },
  };

  const source = readFileSync(ACTIONS_PATH, "utf8");
  const transpiled = ts.transpileModule(source, {
    fileName: ACTIONS_PATH,
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
  }).outputText;
  const fallbackRequire = createRequire(ACTIONS_PATH);
  const exportsObj: Record<string, unknown> = {};
  const moduleObj = { exports: exportsObj };
  const customRequire = (specifier: string): unknown => (specifier in mocks ? mocks[specifier] : fallbackRequire(specifier));
  const fn = new Function("exports", "require", "module", "__filename", "__dirname", transpiled);
  fn(exportsObj, customRequire, moduleObj, ACTIONS_PATH, dirname(ACTIONS_PATH));
  return {
    actions: moduleObj.exports as {
      openPageMenu: () => Promise<void>;
      shareCurrentPage: () => void;
      pageMenuPresentation: (event: { phase: "appear" | "disappear" | "release" | "dismiss"; token: number }) => void;
      pageMenuHidden: (token?: number | null) => void;
      shareOverPageMenu?: unknown;
    },
    pageUiStore,
    sharePageCalls,
    shareLinkCalls,
    tab,
  };
}

test("iPhone sharing from the page menu dismisses the menu first, then opens the share sheet once hidden", async () => {
  const { actions, pageUiStore, sharePageCalls, tab } = loadActions({ os: "ios", sharesWithPrint: true });
  assert.equal("shareOverPageMenu" in actions, false);
  const wordsSource = readFileSync(PAGE_MENU_WORDS_PATH, "utf8");
  assert.equal(wordsSource.includes("shareOverPageMenu"), false);

  await actions.openPageMenu();
  const token = pageUiStore.getState().menuOpening as number;
  assert.equal(pageUiStore.getState().menuOpen, true);

  actions.shareCurrentPage();
  assert.equal(pageUiStore.getState().menuOpen, false);
  assert.equal(sharePageCalls.length, 0);

  actions.pageMenuPresentation({ phase: "disappear", token });
  await Promise.resolve();
  assert.deepEqual(sharePageCalls, [{ pageId: tab.id, url: tab.url, title: tab.title }]);
});

test("sharing when the page menu is already closed presents immediately", async () => {
  const { actions, pageUiStore, sharePageCalls, tab } = loadActions({ os: "ios", sharesWithPrint: true });
  assert.equal(pageUiStore.getState().menuOpen, false);

  actions.shareCurrentPage();
  await Promise.resolve();
  assert.deepEqual(sharePageCalls, [{ pageId: tab.id, url: tab.url, title: tab.title }]);
});

test("Android sharing from the page menu dismisses the menu first, then opens the share sheet once hidden", async () => {
  const { actions, pageUiStore, shareLinkCalls, tab } = loadActions({ os: "android", sharesWithPrint: false });
  await actions.openPageMenu();
  const token = pageUiStore.getState().menuOpening as number;
  assert.equal(pageUiStore.getState().menuOpen, true);

  actions.shareCurrentPage();
  assert.equal(pageUiStore.getState().menuOpen, false);
  assert.equal(shareLinkCalls.length, 0);

  actions.pageMenuHidden(token);
  await Promise.resolve();
  assert.deepEqual(shareLinkCalls, [{ url: tab.url, title: tab.title }]);
});
