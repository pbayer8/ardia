import { useCallback, useMemo, useRef, useSyncExternalStore } from "react";
import { Platform } from "react-native";
import type { StoreApi } from "zustand";
import { setRootSize, useRootSize, type RootSize } from "../app/rootSize";
import { shownPageTone, usePages, type PageTone } from "../pages/store";
import { useSearch } from "../search/store";
import { tabsInSpace } from "../tabs/spaces";
import { useTabs } from "../tabs/store";
import { recencyOrder, type BrowserTab } from "../tabs/tabModels";
import { findTab } from "../tabs/tabsState";
import { refreshHiddenDeck, useDeckStandby } from "./deckStandby";
import { deckPullInFlight, useBrowse } from "./store";

export { refreshHiddenDeck };

export const deckIsShown = () => useBrowse.getState().surface === "deck";

const sameItems = <T extends readonly unknown[]>(a: T, b: T) => a.length === b.length && a.every((item, index) => Object.is(item, b[index]));

const noSubscription = () => () => {};

export function useHeldWhileDeckHidden<S, T>(store: StoreApi<S>, select: (state: S) => T, same: (a: T, b: T) => boolean = Object.is, enabled = true): T {
  const held = useRef<{ value: T; round: number } | null>(null);
  const subscribe = useCallback(
    (changed: () => void) => {
      if (!enabled) return () => {};
      const stops = [store.subscribe(changed), useBrowse.subscribe(changed), useDeckStandby.subscribe(changed)];
      return () => stops.forEach((stop) => stop());
    },
    [store, enabled],
  );
  const snapshot = () => {
    if (!enabled) {
      held.current = null;
      return select(store.getState());
    }
    const round = useDeckStandby.getState().round;
    const now = held.current;
    if (now && now.round === round && !deckIsShown()) return now.value;
    const value = select(store.getState());
    if (now && same(now.value, value)) {
      now.round = round;
      return now.value;
    }
    held.current = { value, round };
    return value;
  };
  return useSyncExternalStore(enabled ? subscribe : noSubscription, snapshot);
}

const deckOrderParts = (state: ReturnType<typeof useTabs.getState>) => [state.open, state.privates, state.selectedId, state.spaces] as const;

type DeckOrderParts = ReturnType<typeof deckOrderParts>;

function sameTabExceptPicture(a: BrowserTab, b: BrowserTab): boolean {
  const keys = Object.keys(a) as (keyof BrowserTab)[];
  if (keys.length !== Object.keys(b).length) return false;
  for (const key of keys) if (key !== "snapshotFileName" && !Object.is(a[key], b[key])) return false;
  return true;
}

function sameDeckTabs(before: readonly BrowserTab[], after: readonly BrowserTab[], selected: string | null): boolean {
  if (before === after) return true;
  if (before.length !== after.length) return false;
  for (let index = 0; index < before.length; index += 1) {
    const tab = before[index]!;
    const changed = after[index]!;
    if (tab === changed) continue;
    if (tab.id !== selected || changed.id !== selected || tab.snapshotFileName === changed.snapshotFileName) return false;
    if (!sameTabExceptPicture(tab, changed)) return false;
  }
  return true;
}

function sameDeckOrder(before: DeckOrderParts, after: DeckOrderParts): boolean {
  if (Platform.OS !== "android") return sameItems(before, after);
  const [open, privates, selected, spaces] = before;
  return selected === after[2] && spaces === after[3] && sameDeckTabs(open, after[0], selected) && sameDeckTabs(privates, after[1], selected);
}

function useAndroidDeckPicture(tab: BrowserTab, selected = false): string | null {
  return useHeldWhileDeckHidden(
    useTabs,
    (state) => {
      if (!selected || state.selectedId !== tab.id) return tab.snapshotFileName;
      const current = findTab(state, tab.id);
      return current ? current.snapshotFileName : tab.snapshotFileName;
    },
    Object.is,
    selected,
  );
}

export const useHeldDeckPicture = Platform.OS === "android" ? useAndroidDeckPicture : (tab: BrowserTab, _selected = false) => tab.snapshotFileName;

export function useHeldDeckOrder(): { tabs: BrowserTab[]; selectedId: string | null } {
  const [open, privates, selectedId, spaces] = useHeldWhileDeckHidden(useTabs, deckOrderParts, sameDeckOrder);
  const tabs = useMemo(() => recencyOrder([...tabsInSpace(open, spaces), ...privates], selectedId), [open, privates, selectedId, spaces]);
  return { tabs, selectedId };
}

export const useHeldPageTone = (id: string): PageTone | null => useHeldWhileDeckHidden(usePages, (s) => shownPageTone(s, id));

export const useHeldSearchOpen = () => useHeldWhileDeckHidden(useSearch, (s) => s.open);

export const useHeldRootSize = (): RootSize => useHeldWhileDeckHidden(useRootSize, (s) => s);

export function resizeRoot(width: number, height: number) {
  if (setRootSize(width, height) && !deckIsShown() && !deckPullInFlight()) refreshHiddenDeck();
}
