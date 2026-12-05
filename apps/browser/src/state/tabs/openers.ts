import { linkEdits } from "../browser/changes";
import type { BrowserState } from "../browser/store";
import { withShownTab } from "../groups/shownTabs";
import { inPinnedContainer } from "../browser/model";
import { groupOf, pinnedChildGroup } from "../pins/tabGrouping";
import { splitOf, splitTabIds, splitTabIdsOf, withPinnedPanes } from "../splits/splits";
import type { BrowserWindow, Tab } from "../browser/types";
import { holderOfPage, isAsleep } from "./pageSession";
import { hiddenEmptyCard } from "../omnibox/newTabBarPolicy";
import { isSleeping } from "./sleepingTabs";
import { geniusStrip, newTabPositionIn } from "./stripMode";

const regular = (s: BrowserState, id: string) => !inPinnedContainer(s, id);

export const sleepsNow = (s: BrowserState, id: string) => isAsleep(s.tabs[id]) || isSleeping(holderOfPage(s.tabs[id]) ?? id);

export function insertionIndex(s: BrowserState, w: BrowserWindow, tab: Tab, background: boolean): number {
  const opener = tab.openerId ? s.tabs[tab.openerId] : undefined;
  let index: number;
  if (opener && opener.windowId === w.id && opener.profileId === tab.profileId && regular(s, opener.id)) {
    const panes = splitTabIdsOf(splitOf(s, opener.id)) ?? [opener.id];
    const at = Math.max(...panes.map((id) => w.tabIds.indexOf(id))) + 1;
    const genius = geniusStrip(s, w.id);
    index = background || genius ? afterFamily(s, w, tab, at, opener.id, genius) : at;
  } else if (opener && opener.windowId === w.id && opener.profileId === tab.profileId) {
    const gathered = pinnedChildGroup(s, opener.id, tab.profileId);
    index = gathered
      ? Math.max(...gathered.tabIds.map((id) => w.tabIds.indexOf(id))) + 1
      : afterFamily(s, w, tab, firstRegular(s, w, tab.profileId), opener.id);
  } else {
    index = listStart(s, w, tab.profileId);
    if (opener) index = afterFamily(s, w, tab, index, opener.id);
  }
  return outsideSplit(s, w, index);
}

export function firstRegular(s: BrowserState, w: BrowserWindow, profileId: string): number {
  const first = w.tabIds.findIndex((id) => s.tabs[id]?.profileId === profileId && regular(s, id));
  return first >= 0 ? first : w.tabIds.length;
}

export function newTabPlacement(s: BrowserState, w: BrowserWindow, profileId: string | undefined): { index: number; openerId?: string } {
  const profile = w.kind !== "private" && profileId && s.profiles[profileId] ? profileId : w.profileId;
  const beside = newTabPositionIn(s, w.id) === "nextToCurrent" ? belowCurrent(s, w, profile) : undefined;
  return beside ?? { index: listStart(s, w, profile) };
}

function belowCurrent(s: BrowserState, w: BrowserWindow, profileId: string): { openerId: string; index: number } | undefined {
  const activeId = w.activeTabIds[profileId];
  const active = activeId ? s.tabs[activeId] : undefined;
  if (!active || active.windowId !== w.id) return undefined;
  if (!regular(s, active.id)) return { openerId: active.id, index: firstRegular(s, w, active.profileId) };
  const panes = splitTabIdsOf(splitOf(s, active.id)) ?? [active.id];
  return { openerId: active.id, index: outsideSplit(s, w, Math.max(...panes.map((id) => w.tabIds.indexOf(id))) + 1) };
}

export function joinedWithCurrent(s: BrowserState, ids: string[], openerId: string | undefined): BrowserState {
  const group = openerId && !inPinnedContainer(s, openerId) ? groupOf(s, openerId) : undefined;
  const joining = group ? ids.filter((id) => !inPinnedContainer(s, id) && s.tabs[id]?.profileId === group.profileId) : [];
  if (!group || !joining.length) return s;
  const members = new Set([...group.tabIds, ...joining]);
  const tabIds = s.windows[group.windowId]!.tabIds.filter((id) => members.has(id));
  const groups = joining.reduce(withShownTab, { ...s.groups, [group.id]: { ...group, tabIds } });
  return { ...s, groups };
}

const listStart = (s: BrowserState, w: BrowserWindow, profileId: string) =>
  newTabPositionIn(s, w.id) === "top" ? firstRegular(s, w, profileId) : w.tabIds.length;

function afterFamily(s: BrowserState, w: BrowserWindow, tab: Tab, from: number, openerId: string, byLink = false): number {
  const family = new Set([openerId]);
  const group = s.tabs[openerId]?.windowId === w.id && regular(s, openerId) ? groupOf(s, openerId)?.id : undefined;
  let index = from;
  for (let i = from; i < w.tabIds.length; i++) {
    const t = s.tabs[w.tabIds[i]!];
    if (!t || t.profileId !== tab.profileId) continue;
    const parent = t.openerId ?? (byLink ? t.linkOpenerId : undefined);
    if (!parent || !family.has(parent) || groupOf(s, t.id)?.id !== group) break;
    family.add(t.id);
    index = i + 1;
  }
  return index;
}

function outsideSplit(s: BrowserState, w: BrowserWindow, index: number): number {
  const before = w.tabIds[index - 1], after = w.tabIds[index];
  const split = before && after ? splitOf(s, before) : undefined;
  if (!split || !splitTabIds(split).includes(after!)) return index;
  return Math.max(...splitTabIds(split).map((id) => w.tabIds.indexOf(id))) + 1;
}

export function forgetOpeners(s: BrowserState, windowId: string, profileId: string): BrowserState {
  const ids = s.windows[windowId]?.tabIds.filter((id) => s.tabs[id]?.openerId && s.tabs[id]!.profileId === profileId);
  if (!ids?.length) return s;
  const tabs = { ...s.tabs };
  for (const id of ids) tabs[id] = { ...tabs[id]!, openerId: null };
  return { ...s, tabs: linkEdits(tabs, s.tabs, ids) };
}

export function switchKeepsOpeners(s: BrowserState, from: string, to: string): boolean {
  const a = s.tabs[from]?.openerId ?? null, b = s.tabs[to]?.openerId ?? null;
  return a === b || b === from || a === to;
}

function topAppLeftFor(s: BrowserState, closed: string, order: string[], removed: ReadonlySet<string>): string | undefined {
  const closedTab = s.tabs[closed];
  const topApp = closedTab?.closeReturnTo ? s.tabs[closedTab.closeReturnTo] : undefined;
  if (s.settings.afterClosingTab !== "previouslyActive" || !topApp || removed.has(topApp.id)) return undefined;
  if (topApp.pin?.as !== "tile" || sleepsNow(s, topApp.id) || topApp.page.kind === "frozen" || topApp.windowId !== closedTab!.windowId || topApp.profileId !== closedTab!.profileId) return undefined;
  const shownLast = order.every((id) => id === topApp.id || id === closed || removed.has(id) || s.tabs[id]!.unseen || sleepsNow(s, id) || s.tabs[id]!.page.kind === "frozen" || hiddenEmptyCard(s, s.tabs[id]!) || s.tabs[id]!.lastActiveAt <= topApp.lastActiveAt);
  return shownLast ? topApp.id : undefined;
}

export function closeSuccessor(s: BrowserState, closed: string, order: string[], left: string[], removed: ReadonlySet<string>): string | undefined {
  const topApp = topAppLeftFor(s, closed, order, removed);
  if (topApp) return topApp;
  const at = order.indexOf(closed);
  const nearest = [...left.filter((id) => order.indexOf(id) > at), ...left.filter((id) => order.indexOf(id) < at).reverse()];
  const awake = nearest.filter((id) => !sleepsNow(s, id));
  const open = nearest.filter((id) => !isAsleep(s.tabs[id]));
  const pool = awake.length ? awake : open.length ? open : nearest;
  const seen = pool.filter((id) => !s.tabs[id]!.unseen);
  if (!seen.length) return pool[0];
  return seen.reduce((best, id) => (s.tabs[id]!.lastActiveAt > s.tabs[best]!.lastActiveAt ? id : best));
}

export const pinnedPanesOf = (s: BrowserState, ids: string[]) => new Set(withPinnedPanes(s, ids.filter((id) => inPinnedContainer(s, id))));

export function withoutReturnsTo(s: BrowserState, left: ReadonlySet<string>): BrowserState {
  if (!left.size) return s;
  const ids = Object.values(s.tabs).filter((t) => t.closeReturnTo && left.has(t.closeReturnTo)).map((t) => t.id);
  if (!ids.length) return s;
  const tabs = { ...s.tabs };
  for (const id of ids) {
    const { closeReturnTo: _, ...kept } = tabs[id]!;
    tabs[id] = kept;
  }
  return { ...s, tabs: linkEdits(tabs, s.tabs, ids) };
}
