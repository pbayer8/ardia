import { useContext, useEffect, useState } from "react";
import { Platform, StyleSheet, View } from "react-native";
import { refreshSettings } from "../../state/settings/actions";
import { useSettingsNav, type SettingsRoute } from "../../state/settings/hooks";
import { FilterListDetailPage, FilterListsPage, MyFiltersPage, TrustedSitesPage } from "./BlockingPages";
import { AboutPage, ClearDataPage, LicensesPage } from "./DataPages";
import { AppearancePage } from "./AppearancePage";
import { ThemePage } from "./ThemePage";
import { AppIconPage } from "./AppIconPage";
import { SettingsRoot } from "./SettingsRoot";
import { SearchEnginePage, SiteSettingsPage } from "./SitePages";
import { SyncConnect } from "../sync/SyncConnect";
import { SyncScan } from "../sync/SyncScan";
import { haptics } from "../../state/app/haptics";
import { countUsage } from "../../state/telemetry/telemetry";
import { useTabs } from "../../state/tabs/store";
import { setConnectPhrase } from "../../state/sync/connectDraft";
import { SyncPage } from "../sync/SyncPage";
import { DefaultBrowserPage } from "./DefaultBrowserPage";
import { PasswordsPage } from "./PasswordsPage";
import { WhatsSentPage } from "./WhatsSentPage";
import { popSettings, pushSettings, settingsRouteKey } from "../../state/settings/nav";
import { ExpoSettingsStack } from "./ExpoSettingsStack";
import { BrowseForMePage } from "./BrowseForMePage";
import { TalkToMeNoticesPage } from "./TalkToMeSettings";
import { PageSummaryPage } from "./PageSummaryPage";
import { ExperimentalPane, GeneralPane, PictureInPicturePane, SearchPane, TabsPane } from "./SettingsPanes";
import { DesignProvider, rolesFor, settingsBarInk, SheetHiddenContext, useDesign, useTheme } from "../ui";
import { SettingsFormColorsContext } from "./SettingsKit";
import { SettingsPageOpenedContext } from "./settingsOpened";

export function SettingsPageFor({ route }: { route: SettingsRoute }) {
  switch (route.page) {
    case "root":
      return <SettingsRoot />;
    case "general":
    case "tabs":
    case "search":
    case "experimental":
      return <PaneFor page={route.page} />;
    case "appearance":
      return <AppearancePage />;
    case "theme":
      return <ThemePage />;
    case "appIcon":
      return <AppIconPage />;
    case "searchEngine":
      return <SearchEnginePage />;
    case "siteSettings":
      return <SiteSettingsPage />;
    case "filterLists":
      return <FilterListsPage />;
    case "filterList":
      return <FilterListDetailPage id={route.id} />;
    case "myFilters":
      return <MyFiltersPage />;
    case "trustedSites":
      return <TrustedSitesPage />;
    case "clearData":
      return <ClearDataPage />;
    case "sync":
      return <SyncPage />;
    case "defaultBrowser":
      return <DefaultBrowserPage />;
    case "passwords":
      return <PasswordsPage />;
    case "syncConnect":
      return <SyncConnect onClose={popSettings} onConnected={popSettings} />;
    case "syncWords":
      return <SyncConnect onClose={popSettings} onConnected={popSettings} />;
    case "syncScan":
      return (
        <SyncScan
          onScan={(text) => {
            haptics.success();
            setConnectPhrase(text);
            popSettings();
          }}
          onEnterWords={() => {
            popSettings();
            pushSettings({ page: "syncWords" });
          }}
          onCancel={popSettings}
        />
      );
    case "about":
      return <AboutPage />;
    case "licenses":
      return <LicensesPage />;
    case "talkToMeNotices":
      return <TalkToMeNoticesPage />;
    case "whatsSent":
      return <WhatsSentPage />;
    case "browseForMe":
      return <BrowseForMePage />;
    case "pageSummary":
      return <PageSummaryPage />;
    case "pictureInPicture":
      return <PictureInPicturePane />;
  }
}

function PaneFor({ page }: { page: "general" | "tabs" | "search" | "experimental" }) {
  if (page === "general") return <GeneralPane />;
  if (page === "tabs") return <TabsPane />;
  if (page === "search") return <SearchPane />;
  return <ExperimentalPane />;
}

export function SettingsView() {
  const material = useDesign() === "material";
  if (Platform.OS === "ios") return <ExpoSettingsStack />;
  return (
    <DesignProvider design={material ? "material" : "redesigned"}>
      <HandBuiltSettings material={material} />
    </DesignProvider>
  );
}

type ShownPage = { key: string; route: SettingsRoute };

const shownPageOf = (open: boolean, stack: readonly SettingsRoute[]): ShownPage | null => {
  const route = open ? stack[stack.length - 1] : undefined;
  return route ? { key: `${stack.length}:${settingsRouteKey(route)}`, route } : null;
};

const WARM_ROOT: ShownPage = shownPageOf(true, [{ page: "root" }])!;

function HandBuiltSettings({ material }: { material: boolean }) {
  const dark = useTheme().dark;
  const form = material ? null : { ...rolesFor(dark), formAccent: (dark ? settingsBarInk.dark : settingsBarInk.light).tint };
  const open = useSettingsNav((s) => s.open);
  const stack = useSettingsNav((s) => s.stack);
  const [mountedOnOpen] = useState(() => !material && useSettingsNav.getState().open && !useTabs.getState().incognito);
  useEffect(() => {
    if (mountedOnOpen) countUsage("settings_opened_cold");
  }, [mountedOnOpen]);
  useEffect(() => {
    if (open) void refreshSettings();
  }, [open]);
  const latest = shownPageOf(open, stack);
  const [lastShown, setLastShown] = useState<ShownPage>(latest ?? WARM_ROOT);
  const sheetHidden = useContext(SheetHiddenContext);
  if (latest && latest.key !== lastShown.key) setLastShown(latest);
  else if (!latest && sheetHidden && lastShown.key !== WARM_ROOT.key) setLastShown(WARM_ROOT);
  const shown = latest ?? (sheetHidden ? WARM_ROOT : lastShown);
  return (
    <View testID="settingsStack" style={StyleSheet.absoluteFill}>
      <View key={shown.key} testID="settingsPage" style={StyleSheet.absoluteFill}>
        <SettingsFormColorsContext.Provider value={form}>
          <SettingsPageOpenedContext.Provider value={latest?.key === shown.key}>
            <SettingsPageFor route={shown.route} />
          </SettingsPageOpenedContext.Provider>
        </SettingsFormColorsContext.Provider>
      </View>
    </View>
  );
}
