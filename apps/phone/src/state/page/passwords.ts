import { Platform } from "react-native";
import { logins } from "../../platform/logins";
import { useBrowse } from "../browse/store";
import { settled, usePages } from "../pages/store";
import { passwordsState, usePasswords } from "../settings/passwords";
import { useSyncEnabled } from "../sync/hooks";
import { useSync } from "../sync/store";
import { useTab } from "../tabs/hooks";
import { currentTabs } from "../tabs/store";
import { findTab } from "../tabs/tabsState";
import { afterPageMenu } from "./actions";

const enabled = () => {
  const state = passwordsState();
  return Platform.OS === "ios" && useSync.getState().status.isEnabled && state?.supported === true && state.providerEnabled;
};

export function usePasswordFillOffered(tabId: string): boolean {
  const tab = useTab(tabId);
  const navigation = usePages((s) => s.navigation[tabId]);
  const optedIn = usePasswords((s) => s.state?.supported === true && s.state.providerEnabled);
  const syncing = useSyncEnabled();
  return Platform.OS === "ios" && optedIn && syncing && navigation !== undefined && navigation.isLive && !navigation.isLoading && !navigation.failure && (navigation.url ?? tab?.url ?? "").startsWith("https://");
}

export function fillCurrentPassword() {
  const tabs = currentTabs();
  const tab = tabs.selectedId ? findTab(tabs, tabs.selectedId) : null;
  const navigation = tab ? usePages.getState().navigation[tab.id] : null;
  const url = navigation?.url ?? tab?.url;
  if (!enabled() || !tab || !navigation?.isLive || navigation.isLoading || navigation.failure || !url?.startsWith("https://")) return;
  afterPageMenu(() => {
    const latest = usePages.getState().navigation[tab.id];
    if (!enabled() || currentTabs().selectedId !== tab.id || useBrowse.getState().surface !== "browsing" || !latest?.isLive || latest.isLoading || latest.failure || latest.document !== navigation.document || (latest.url ?? tab.url) !== url) return;
    void settled(() => logins.fill(tab.id), false);
  });
}
