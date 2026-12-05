import { useMemo, type ReactElement } from "react";
import type { GestureResponderEvent, StyleProp, ViewStyle } from "react-native";
import { actionWords } from "../../lib/sharedWords";
import { pasteAndGoCurrentTab } from "../../state/browse/store";
import { canShareTab, copyTabLink, menuOpenedHaptic, shareTab } from "../../state/browse/tabMenus";
import { retryPage } from "../../state/page/actions";
import { useCanReopen } from "../../state/tabs/hooks";
import type { BrowserTab } from "../../state/tabs/tabModels";
import { plusMenu } from "../tabs/ChromeButtons";
import { iconRoles, type MenuItem } from "../ui";
import { MenuTrigger, nativeMenus } from "../ui/MenuTrigger";

export type AddressMenuActions = { onPasteAndGo: () => void; onReload: () => void; onMore?: () => void };

export function addressMenuItems(tab: BrowserTab, { onPasteAndGo, onReload, onMore }: AddressMenuActions): MenuItem[] {
  const linkItems: MenuItem[] = canShareTab(tab)
    ? [
        { label: actionWords.copyLink, icon: iconRoles.copyLink, systemImage: "link", onPress: () => copyTabLink(tab) },
        { label: actionWords.share, icon: iconRoles.share, systemImage: "square.and.arrow.up", onPress: () => shareTab(tab) },
      ]
    : [];
  const pageItems: MenuItem[] = [
    { label: actionWords.reload, icon: "arrowClockwise", systemImage: "arrow.clockwise", onPress: onReload },
    ...(onMore ? [{ label: "Page Menu", icon: "ellipsis" as const, systemImage: "ellipsis.circle", onPress: onMore }] : []),
  ];
  return [
    ...linkItems,
    { label: "Paste and Go", icon: "docOnDoc", systemImage: "doc.on.clipboard", onPress: onPasteAndGo },
    "divider",
    ...pageItems,
  ];
}

export type LongPressMenuHandlers = {
  onLongPress?: (event?: GestureResponderEvent) => void;
  screenReaderActions: { name: string; label: string; run: () => void }[];
};

export function AddressMenuTrigger({
  tab,
  onMore,
  style,
  children,
}: {
  tab: BrowserTab;
  onMore?: () => void;
  style?: StyleProp<ViewStyle>;
  children: (handlers: LongPressMenuHandlers) => ReactElement;
}) {
  const items = useMemo(
    () => addressMenuItems(tab, { onPasteAndGo: pasteAndGoCurrentTab, onReload: () => retryPage(tab.id), onMore }),
    [tab, onMore],
  );
  const actions = useMemo(
    () => [
      ...(canShareTab(tab) ? [{ name: "copyLink", label: actionWords.copyLink, run: () => copyTabLink(tab) }] : []),
      { name: "pasteAndGo", label: "Paste and Go", run: pasteAndGoCurrentTab },
      { name: "reload", label: actionWords.reload, run: () => retryPage(tab.id) },
      ...(onMore ? [{ name: "pageMenu", label: "Page Menu", run: onMore }] : []),
    ],
    [tab, onMore],
  );
  if (!nativeMenus())
    return (
      <MenuTrigger testID="addressBarMenu" items={items} trigger="longPress" frost={null} haptic={menuOpenedHaptic} privately={tab.isPrivate} style={style}>
        {({ onLongPress }) => children({ onLongPress, screenReaderActions: actions })}
      </MenuTrigger>
    );
  return (
    <MenuTrigger testID="addressBarMenu" items={items} trigger="longPress" frost={null} privately={tab.isPrivate} style={style}>
      {() => children({ screenReaderActions: actions })}
    </MenuTrigger>
  );
}

export function BrowsingPlusMenuTrigger({
  incognito,
  style,
  children,
}: {
  incognito: boolean;
  style?: StyleProp<ViewStyle>;
  children: (handlers: LongPressMenuHandlers) => ReactElement;
}) {
  const canReopen = useCanReopen();
  const items = useMemo(() => plusMenu(incognito, canReopen), [incognito, canReopen]);
  if (!nativeMenus())
    return (
      <MenuTrigger testID="browsingPlusMenu" items={items} trigger="longPress" frost={null} haptic={menuOpenedHaptic} privately={incognito} style={style}>
        {({ onLongPress }) => children({ onLongPress, screenReaderActions: [] })}
      </MenuTrigger>
    );
  return (
    <MenuTrigger testID="browsingPlusMenu" items={items} trigger="longPress" frost={null} privately={incognito} style={style}>
      {() => children({ screenReaderActions: [] })}
    </MenuTrigger>
  );
}
