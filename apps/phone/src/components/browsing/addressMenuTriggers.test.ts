import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const BROWSING_DIR = dirname(fileURLToPath(import.meta.url));
const ADDRESS_FACE_PATH = resolve(BROWSING_DIR, "AddressFace.tsx");
const PERSISTENT_MATERIAL_BAR_PATH = resolve(BROWSING_DIR, "PersistentMaterialBar.tsx");

type ElementNode = { type: unknown; props: Record<string, unknown> };

function createReactStub() {
  const Fragment = Symbol("Fragment");
  const createElement = (type: unknown, props: Record<string, unknown> | null, ...children: unknown[]): ElementNode => ({
    type,
    props: {
      ...(props ?? {}),
      ...(children.length === 0 ? {} : { children: children.length === 1 ? children[0] : children }),
    },
  });
  return {
    Fragment,
    createElement,
    createContext: <T,>(value: T) => ({ current: value, Provider: Symbol("Provider") }),
    useContext: <T,>(ctx: { current: T }) => ctx.current,
    useState: <T,>(initial: T | (() => T)) => [typeof initial === "function" ? (initial as () => T)() : initial, () => undefined],
    useMemo: <T,>(factory: () => T) => factory(),
    useCallback: <T,>(fn: T) => fn,
    useRef: <T,>(current: T) => ({ current }),
    useEffect: () => undefined,
    useLayoutEffect: () => undefined,
  };
}

function loadTsx(filePath: string, mocks: Record<string, unknown>): Record<string, unknown> {
  const source = readFileSync(filePath, "utf8");
  const transpiled = ts.transpileModule(source, {
    fileName: filePath,
    compilerOptions: { jsx: ts.JsxEmit.React, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
  }).outputText;
  const fallbackRequire = createRequire(filePath);
  const exportsObj: Record<string, unknown> = {};
  const moduleObj = { exports: exportsObj };
  const customRequire = (specifier: string): unknown => (specifier in mocks ? mocks[specifier] : fallbackRequire(specifier));
  const fn = new Function("exports", "require", "module", "__filename", "__dirname", "React", transpiled);
  fn(exportsObj, customRequire, moduleObj, filePath, dirname(filePath), mocks.react);
  return moduleObj.exports as Record<string, unknown>;
}

function findElements(node: unknown, predicate: (el: ElementNode) => boolean): ElementNode[] {
  const found: ElementNode[] = [];
  const visit = (cur: unknown) => {
    if (Array.isArray(cur)) {
      for (const item of cur) visit(item);
      return;
    }
    if (typeof cur !== "object" || cur === null || !("type" in cur) || !("props" in cur)) return;
    const el = cur as ElementNode;
    if (predicate(el)) found.push(el);
    visit(el.props.children);
  };
  visit(node);
  return found;
}

test("AddressFace only announces link options when hasMenu is true, even without onLongPress", () => {
  const react = createReactStub();
  const Pressable = Symbol("Pressable");
  const Text = Symbol("Text");
  const TextInput = Symbol("TextInput");
  const View = Symbol("View");
  const rn = {
    Pressable,
    Text,
    TextInput,
    View,
    StyleSheet: { create: <T,>(s: T) => s, absoluteFill: {} },
  };
  const mod = loadTsx(ADDRESS_FACE_PATH, {
    react,
    "react-native": rn,
    "react-native-reanimated": {
      __esModule: true,
      default: { View, createAnimatedComponent: (c: unknown) => c },
      useAnimatedProps: () => ({}),
      useAnimatedStyle: () => ({}),
    },
    "../../state/browse/destination": { destination: { id: { value: "" } }, destinationAddresses: { value: {} }, destinationStandsIn: () => false },
    "../../state/browse/deckPull": { pageBarPreviewShown: { value: 0 } },
    "../../state/page/hooks": { usePageBusy: () => false },
    "../ui": {
      Favicon: Symbol("Favicon"),
      floatingBarLayout: { privateSymbol: 14, siteIcon: 16, maxTextScale: 1.3, hostText: 15 },
      screenReaderActions: (actions: unknown[]) => ({ accessibilityActions: actions }),
      Symbol: Symbol("Symbol"),
      usePressStyle: () => ({}),
      useSurfaceInk: () => ({ chrome: { secondary: "#666", notSecure: "#c00", foreground: "#000" } }),
    },
    "../ui/IncognitoSpecs": { privateMark: "eyes" },
    "./FloatingBar": { spokenAddress: () => "example.com" },
    "./NotSecureLock": { NotSecureLock: Symbol("NotSecureLock") },
  });
  const AddressFace = mod.AddressFace as (props: Record<string, unknown>) => unknown;
  const address = { tabId: "t1", host: "example.com", pageUrl: "https://example.com", iconUrl: null, isPrivate: false, insecure: false };

  const withoutMenu = AddressFace({ address, testIDPrefix: "duo", style: {}, onPress: () => undefined });
  const withoutPressable = findElements(withoutMenu, (el) => el.type === Pressable)[0]!;
  assert.equal(withoutPressable.props.accessibilityHint, "Opens search with this page’s address.");

  const withNativeMenu = AddressFace({ address, testIDPrefix: "floatingBar", style: {}, onPress: () => undefined, hasMenu: true });
  const withPressable = findElements(withNativeMenu, (el) => el.type === Pressable)[0]!;
  assert.equal(withPressable.props.accessibilityHint, "Opens search with this page’s address. Touch and hold for link options.");
});

test("MaterialBarPill exposes the address long-press menu and screen-reader actions while preserving tap-to-expand", () => {
  const react = createReactStub();
  const Pressable = Symbol("Pressable");
  const Text = Symbol("Text");
  const View = Symbol("View");
  const AddressMenuTrigger = Symbol("AddressMenuTrigger");
  const rn = {
    Pressable,
    Text,
    View,
    StyleSheet: { create: <T,>(s: T) => s, absoluteFill: {} },
  };
  const mod = loadTsx(PERSISTENT_MATERIAL_BAR_PATH, {
    react,
    "react-native": rn,
    "react-native-gesture-handler": { Gesture: { Pan: () => ({ enabled: () => ({ onStart: () => ({}) }) }) }, GestureDetector: Symbol("GestureDetector") },
    "react-native-reanimated": {
      __esModule: true,
      default: { View },
      useAnimatedProps: () => ({}),
      useAnimatedStyle: () => ({}),
      useSharedValue: <T,>(v: T) => ({ value: v }),
    },
    "react-native-safe-area-context": { useSafeAreaInsets: () => ({ top: 0, right: 0, bottom: 0, left: 0 }) },
    zustand: { useStore: () => null },
    "zustand/vanilla": { createStore: () => ({ getState: () => ({}), setState: () => undefined }) },
    "../../state/app/haptics": { haptics: { barPress: () => undefined } },
    "../../state/browse/hooks": { useSurface: () => "browsing" },
    "../../state/search/hooks": { useSearchOpen: () => false },
    "../../state/tabs/hooks": { useSelectedTab: () => null },
    "../../state/toasts/store": { noteDeckBarTop: () => undefined, watchDeckBar: () => undefined },
    "../ui": {
      Favicon: Symbol("Favicon"),
      LoadWash: Symbol("LoadWash"),
      materialWashTint: () => "#000",
      screenReaderActions: (actions: unknown[]) => ({ accessibilityActions: actions }),
      Symbol: Symbol("Symbol"),
      useReduceMotion: () => false,
    },
    "../ui/MaterialBottomBar": { MaterialBottomBar: Symbol("MaterialBottomBar") },
    "./addressMenu": { AddressMenuTrigger },
    "./FloatingBar": { barAddress: (tab: { id: string; url: string; isPrivate: boolean }) => ({ tabId: tab.id, host: "example.com", pageUrl: tab.url, iconUrl: null, isPrivate: tab.isPrivate, insecure: false }), spokenAddress: () => "example.com" },
    "./NotSecureLock": { NotSecureLock: Symbol("NotSecureLock") },
    "./DownloadIndicator": { DownloadIndicator: Symbol("DownloadIndicator") },
    "../ui/materialTheme": { useMaterialTheme: () => ({ scheme: {} }) },
    "../ui/materialTokens": {
      materialBarPill: { height: 36, shadowRoom: 12, maxWidth: 240, sideInset: 14, spacing: 8, siteIcon: 16, collapsedScale: 0.62 },
      materialBottomBar: { height: 56, inset: 8, edge: 12 },
      materialShape: { full: 9999 },
      materialType: { labelLarge: {} },
    },
  });

  const MaterialBarPill = mod.MaterialBarPill as (props: Record<string, unknown>) => unknown;
  const tab = { id: "t1", url: "https://example.com", isPrivate: false };
  const onExpand = () => undefined;
  const onMore = () => undefined;
  const tree = MaterialBarPill({
    tab,
    scheme: { onSurface: "#000", surfaceContainer: "#fff", onSurfaceVariant: "#666", error: "#c00" },
    onExpand,
    onMore,
  });
  const trigger = findElements(tree, (el) => el.type === AddressMenuTrigger)[0];
  assert.ok(trigger, "wraps pill in AddressMenuTrigger");
  assert.equal(trigger.props.tab, tab);
  assert.equal(trigger.props.onMore, onMore);

  const onLongPress = () => undefined;
  const menuActions = [
    { name: "copyLink", label: "Copy Link", run: () => undefined },
    { name: "pasteAndGo", label: "Paste and Go", run: () => undefined },
  ];
  const rendered = (trigger.props.children as (h: Record<string, unknown>) => unknown)({ onLongPress, screenReaderActions: menuActions });
  const pressable = findElements(rendered, (el) => el.type === Pressable)[0]!;
  assert.equal(pressable.props.onPress, onExpand);
  assert.equal(pressable.props.onLongPress, onLongPress);
  assert.equal(pressable.props.accessibilityHint, "Touch and hold for link options.");
  const actions = pressable.props.accessibilityActions as { name: string }[];
  assert.deepEqual(actions.map((a) => a.name), ["activate", "copyLink", "pasteAndGo"]);
});
