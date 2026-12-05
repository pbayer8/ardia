import { create } from "zustand";
import { beginInteraction, INTERACTION_WINDOW_MS } from "../app/interactionPerf";
import { history } from "../history/store";
import { currentPreferences } from "../settings/store";
import { currentTabs, useTabs } from "../tabs/store";
import { idleMacTabs, macTabIndex, mergeSyncedHistory, syncedBookmarks } from "../sync/spaces";
import { selectedProfile, syncData, useSync } from "../sync/store";
import { idleRows, remoteSuggestions, searchEngineRevision, setSearchEngine, setSources, setSyncedSearch, suggest, whenSearchEngineChanges, type SuggestContext, type TrayRow } from "./omnibox";
import { createIdleRowsCache } from "./idleRowsCache";
import { withPasteRow, type PasteOffer } from "./pasteRow";
import { carriedValues, createRemoteSuggester, type RemoteAnswer } from "./remoteSuggester";
import { clipboardOffer } from "../../platform/system";
import { settled } from "../pages/store";
import { buildSources, recentSearches, searchKey, searchesByQuery, sourcesKey } from "./sources";
import { spaceTabs } from "../tabs/tabsState";
import { browseForMeOffered } from "../browseForMe/offer";
import { markSearchClosing, markSearchLocalRows, markSearchPhase, markSearchPressed, markSearchRemoteRows, markSearchTyped } from "./searchTiming";
import { countUsage } from "../telemetry/telemetry";

export type SearchOrigin = "home" | "start" | "page";

export type SearchEnding = "submitted" | "cancelled";

export type TrayArrival = "rises" | "atRest" | "dockedMenu";

type SearchState = {
  open: boolean;
  ending: SearchEnding;
  origin: SearchOrigin;
  initialText: string;
  text: string;
  rows: TrayRow[];
  completion: string;
  completedFor: string;
  session: number;
  fieldVersion: number;
  incognitoOnCancel: boolean | null;
  arrival: TrayArrival;
  editsPage: boolean;
  coversTone: boolean;
};

export const useSearch = create<SearchState>()(() => ({
  open: false,
  ending: "cancelled",
  origin: "home",
  initialText: "",
  text: "",
  rows: [],
  completion: "",
  completedFor: "",
  session: 0,
  fieldVersion: 0,
  incognitoOnCancel: null,
  arrival: "rises",
  editsPage: false,
  coversTone: false,
}));

const suggester = createRemoteSuggester(remoteSuggestions);
const remoteScope = () => `${useTabs.getState().incognito}:${searchEngineRevision()}`;
const carriedRemote = (text: string) => carriedValues(suggester.shown(remoteScope()), text);
let fedSources = "";
let context: SuggestContext = { currentUrl: null, currentTabId: null };
let paste: PasteOffer | null = null;
let pasteReadIn: number | null = null;

const currentSourcesKey = () => `${sourcesKey(useTabs.getState().listing, history().revision(), syncData().revision)}:${useTabs.getState().spaces.current}`;

let clearsPagePrefill = false;
let refreshFallback: ReturnType<typeof setTimeout> | null = null;
let pendingRefresh: (() => void) | null = null;
let preparing: ReturnType<typeof setTimeout> | null = null;

export const setSearchClearsPagePrefill = (clears: boolean) => {
  clearsPagePrefill = clears;
};

const SEARCH_WARM_AFTER_LAUNCH_MS = 1500;
const REFRESH_WITHOUT_PRESENTATION_MS = 300;

const idleScope = () => `${useTabs.getState().incognito}:${useTabs.getState().spaces.current}:${selectedProfile()?.syncId ?? ""}`;

const idleCache = createIdleRowsCache({
  history,
  scope: idleScope,
  syncRevision: () => syncData().revision,
  engineRevision: searchEngineRevision,
  subscribeSync: (onChange) => useSync.subscribe(onChange),
  subscribeTabs: (onChange) => useTabs.subscribe(onChange),
  subscribeEngine: whenSearchEngineChanges,
  buildRows: () =>
    useTabs.getState().incognito ? [] : markPastSearches(idleRows(recentSearches(history().summary()), idleMacTabs(selectedProfile(), syncData().view.devices))),
});

const idleIsCurrent = () => idleCache.isCurrent();

const idleRowsNow = (): TrayRow[] => idleCache.rows();

export const preparedIdleRows = (): TrayRow[] => idleCache.preparedRows(paste);

export const preparedIdleKey = () => idleCache.preparedKey(paste);

export const subscribeIdleRows = (onChange: () => void): (() => void) => idleCache.subscribe(onChange);

function rowsAtPress(text: string): TrayRow[] {
  if (text.trim()) return rowsFor(text, []);
  return withPasteRow(idleCache.cachedRows(), text, paste);
}

export function searchPresented(session: number) {
  if (useSearch.getState().session !== session) return;
  const refresh = pendingRefresh;
  pendingRefresh = null;
  if (refreshFallback !== null) clearTimeout(refreshFallback);
  refreshFallback = null;
  refresh?.();
}

export function prepareSearch() {
  if (preparing !== null) return;
  preparing = setTimeout(() => {
    preparing = null;
    if (useSearch.getState().open) return;
    feedSources();
    idleRowsNow();
  }, 0);
}

export function warmSearchWhenIdle(): () => void {
  const warm = setTimeout(prepareSearch, SEARCH_WARM_AFTER_LAUNCH_MS);
  return () => clearTimeout(warm);
}

function refreshAfterOpening(session: number) {
  const sourcesStale = currentSourcesKey() !== fedSources;
  const idleStale = !idleIsCurrent();
  if (!sourcesStale && !idleStale) return;
  const pressed = useSearch.getState().rows;
  if (refreshFallback !== null) clearTimeout(refreshFallback);
  pendingRefresh = () => {
    const state = useSearch.getState();
    if (!state.open || state.session !== session) return;
    const shown = useSearch.getState();
    if (shown.rows !== pressed) {
      if (sourcesStale) feedSourcesQuietly();
      return;
    }
    if (sourcesStale) feedSourcesQuietly();
    if (shown.text.trim()) useSearch.setState({ rows: suggestionsFor(shown.text, carriedRemote(shown.text)).rows });
    else useSearch.setState({ rows: rowsFor(shown.text, []) });
  };
  refreshFallback = setTimeout(() => searchPresented(session), REFRESH_WITHOUT_PRESENTATION_MS);
}

function feedSourcesQuietly() {
  const key = currentSourcesKey();
  if (key === fedSources) return;
  fedSources = key;
  const profile = selectedProfile();
  const local = history().summary();
  setSources(buildSources(spaceTabs(currentTabs()), profile ? mergeSyncedHistory(local, profile.history) : local, profile ? syncedBookmarks(profile) : undefined));
}

export function feedSources() {
  if (currentSourcesKey() === fedSources) return;
  feedSourcesQuietly();
  const shown = useSearch.getState();
  if (shown.open && !shown.text.trim()) useSearch.setState({ rows: rowsFor(shown.text, []) });
}

function suggestionsFor(text: string, remoteValues: readonly string[]): { rows: TrayRow[]; completion: string } {
  if (!text.trim()) return { rows: rowsFor(text, remoteValues), completion: "" };
  const suggested = suggest(text, remoteValues, context, macTabIndex(selectedProfile(), syncData().view.devices), browseForMeOffered());
  return { ...suggested, rows: markPastSearches(suggested.rows) };
}

function rowsFor(text: string, remoteValues: readonly string[]): TrayRow[] {
  if (text.trim()) return suggestionsFor(text, remoteValues).rows;
  return withPasteRow(idleRowsNow(), text, paste);
}

const markPastSearches = (rows: TrayRow[]): TrayRow[] => rows.map((row) => (row.kind === "query" && canForgetSearch(row.query) ? { ...row, past: true } : row));

function offerPaste(session: number) {
  void settled(() => clipboardOffer(), null).then((offer) => {
    const state = useSearch.getState();
    if (!offer || !state.open || state.session !== session) return;
    paste = offer;
    if (!state.text.trim()) useSearch.setState({ rows: rowsFor(state.text, []) });
  });
}

export function beginPasteRead(): number | null {
  const { open, session } = useSearch.getState();
  if (!open || pasteReadIn === session) return null;
  pasteReadIn = session;
  return session;
}

export function endPasteRead(session: number, pasted: boolean): boolean {
  if (pasteReadIn === session) pasteReadIn = null;
  const state = useSearch.getState();
  if (!state.open || state.session !== session) return false;
  if (!pasted) {
    paste = null;
    if (!state.text.trim()) useSearch.setState({ rows: rowsFor(state.text, []) });
  }
  return true;
}

export const refreshSearchRows = () => useSearch.setState((state) => ({ rows: rowsFor(state.text, []) }));

let searched: { revision: number; byQuery: Map<string, string[]> } | null = null;

function searchedUrls(query: string): readonly string[] {
  const revision = idleCache.searchesRevision();
  if (searched?.revision !== revision) searched = { revision, byQuery: searchesByQuery(history().summary()) };
  return searched.byQuery.get(query.trim().toLowerCase()) ?? [];
}

export const canForgetSearch = (query: string) => searchedUrls(query).length > 0;

export function forgetSearch(query: string) {
  const forgotten = query.trim().toLowerCase();
  if (!forgotten || !history().forget((url) => searchKey(url) === forgotten)) return;
  if (!useTabs.getState().incognito) countUsage("searches_forgotten");
  feedSources();
  const { text } = useSearch.getState();
  if (!text.trim()) return useSearch.setState({ rows: rowsFor(text, []) });
  suggester.forget((value) => value.trim().toLowerCase() === forgotten);
  const suggested = suggestionsFor(text, carriedRemote(text));
  useSearch.setState({ rows: suggested.rows, completion: suggested.completion, completedFor: text });
}

export function applySearchEngine() {
  const { status, view } = syncData();
  if (status.isEnabled && view.search) setSyncedSearch(view.search);
  else setSearchEngine(currentPreferences().searchEngineId);
}

export type SearchPresenting = { text: string; origin: SearchOrigin; incognito: boolean; editsPage: boolean; prepared: string };

let presentsWith: ((presenting: SearchPresenting) => string | null) | null = null;

export function whenSearchPresents(hook: ((presenting: SearchPresenting) => string | null) | null) {
  presentsWith = hook;
}

export function presentSearch(origin: SearchOrigin, text = "", incognitoOnCancel: boolean | null = null, page: SuggestContext | null = null, arrival: TrayArrival = "rises") {
  markSearchPressed(Date.now(), useTabs.getState().incognito);
  if (arrival !== "atRest") beginInteraction("tray open", INTERACTION_WINDOW_MS.trayOpen);
  dropQueuedDraft();
  context = page ?? { currentUrl: null, currentTabId: null };
  paste = null;
  const editsPage = page?.currentUrl != null;
  const asked = editsPage && clearsPagePrefill ? "" : text;
  const adopted = useSearch.getState().open ? null : (presentsWith?.({ text: asked, origin, incognito: useTabs.getState().incognito, editsPage, prepared: preparedIdleKey() }) ?? null);
  const shownText = asked === "" && adopted ? adopted : asked;
  if (!shownText.trim() && !idleCache.hasScope() && !useTabs.getState().incognito) countUsage("search_opens_cold");
  useSearch.setState((state) => ({
    open: true,
    ending: "cancelled",
    origin,
    initialText: text,
    text: shownText,
    rows: rowsAtPress(shownText),
    completion: "",
    completedFor: "",
    session: state.session + 1,
    fieldVersion: 0,
    incognitoOnCancel,
    arrival,
    editsPage,
  }));
  markSearchPhase("open");
  if (shownText !== asked) typeSearch(shownText);
  offerPaste(useSearch.getState().session);
  refreshAfterOpening(useSearch.getState().session);
}

export function dismissSearch(ending: SearchEnding = "cancelled") {
  const current = useSearch.getState();
  if (current.open) markSearchClosing();
  if (current.open || ending !== current.ending || current.incognitoOnCancel !== null) {
    useSearch.setState({ open: false, ending, incognitoOnCancel: null });
  }
  paste = null;
  dropQueuedDraft();
}

type Draft = { text: string; session: number; incognito: boolean; typedAt: number };

let typed: Draft | null = null;
let frame: ReturnType<typeof requestAnimationFrame> | null = null;

const draftNow = (text: string, typedAt: number = Date.now()): Draft => ({ text, session: useSearch.getState().session, incognito: useTabs.getState().incognito, typedAt });

const ownsSearch = (draft: Draft) => {
  const state = useSearch.getState();
  return state.open && state.session === draft.session && useTabs.getState().incognito === draft.incognito;
};

function dropQueuedDraft() {
  if (frame !== null) cancelAnimationFrame(frame);
  frame = null;
  typed = null;
  suggester.reset();
}

function showRows(text: string, typedAt: number = Date.now()) {
  const draft = draftNow(text, typedAt);
  if (text.trim()) markSearchTyped(typedAt, draft.incognito);
  catchUpSources();
  const suggested = suggestionsFor(text, carriedRemote(text));
  useSearch.setState({ text, rows: suggested.rows, completion: suggested.completion, completedFor: text });
  const scope = remoteScope();
  if (!text.trim() || !currentPreferences().searchSuggestions) {
    suggester.prune(scope, "");
    if (text.trim()) markSearchLocalRows(typedAt);
    return;
  }
  markSearchLocalRows(typedAt);
  const sentAt = Date.now();
  suggester.ask({
    scope,
    text,
    remembers: !draft.incognito,
    current: () => (ownsSearch(draft) && remoteScope() === scope ? useSearch.getState().text : null),
    show: (answer: RemoteAnswer, cached: boolean) => {
      const now = useSearch.getState().text;
      const merged = suggestionsFor(now, carriedValues(answer, now));
      useSearch.setState({ rows: merged.rows, completion: merged.completion, completedFor: now });
      if (answer.values.length) markSearchRemoteRows(typedAt, sentAt, cached, draft.incognito);
    },
  });
}

export function typeSearch(text: string) {
  typed = draftNow(text, typed?.typedAt ?? Date.now());
  if (frame !== null) return;
  frame = requestAnimationFrame(() => {
    frame = null;
    const next = typed;
    typed = null;
    if (next !== null && ownsSearch(next)) showRows(next.text, next.typedAt);
  });
}

export function searchFieldText(): string {
  const { text, session } = useSearch.getState();
  return typed !== null && typed.session === session ? typed.text : text;
}

export function settleSearchAsSubmitted() {
  if (!useSearch.getState().open) useSearch.setState({ ending: "submitted" });
}

export function setSearchText(text: string) {
  if (frame !== null) cancelAnimationFrame(frame);
  frame = null;
  typed = null;
  useSearch.setState((state) => ({ fieldVersion: state.fieldVersion + 1 }));
  showRows(text);
}

function catchUpSources() {
  if (pendingRefresh === null) return;
  feedSourcesQuietly();
}

export const searchState = () => useSearch.getState();
