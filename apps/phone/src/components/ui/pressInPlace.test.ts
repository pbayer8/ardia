import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const UI_DIR = dirname(fileURLToPath(import.meta.url));
const COMPONENTS_DIR = resolve(UI_DIR, "..");
const PRESS_IN_PLACE_PATH = resolve(UI_DIR, "PressInPlace.tsx");
const START_BAR_BUTTONS_PATH = resolve(COMPONENTS_DIR, "search/StartBarButtons.tsx");
const CHROME_BUTTONS_PATH = resolve(COMPONENTS_DIR, "tabs/ChromeButtons.tsx");
const FLOATING_BAR_PATH = resolve(COMPONENTS_DIR, "browsing/FloatingBar.tsx");

const ABSOLUTE_FILL = { position: "absolute", left: 0, right: 0, top: 0, bottom: 0 } as const;
const SYSTEM_SQUARE_FOCUS_OFF = { color: "transparent", foreground: true } as const;

type ElementNode = {
  type: unknown;
  props: Record<string, unknown>;
};

type HookSlot =
  | { kind: "state"; value: unknown }
  | { kind: "memo"; deps: readonly unknown[] | undefined; value: unknown }
  | { kind: "ref"; current: unknown };

type HookRuntime = {
  react: Record<string, unknown>;
  render: <P>(component: (props: P) => unknown, props: P) => unknown;
};

function createHookRuntime(): HookRuntime {
  const slots: HookSlot[] = [];
  let cursor = 0;
  let dirty = false;

  const nextSlot = <T extends HookSlot>(init: () => T): T => {
    const index = cursor++;
    if (index >= slots.length) slots.push(init());
    return slots[index] as T;
  };

  const depsChanged = (prev: readonly unknown[] | undefined, next: readonly unknown[] | undefined): boolean => {
    if (!prev || !next || prev.length !== next.length) return true;
    return prev.some((value, index) => !Object.is(value, next[index]));
  };

  const createElement = (type: unknown, props: Record<string, unknown> | null, ...children: unknown[]): ElementNode => ({
    type,
    props: {
      ...(props ?? {}),
      ...(children.length === 0 ? {} : { children: children.length === 1 ? children[0] : children }),
    },
  });

  const Fragment = Symbol("Fragment");

  const createContext = <T,>(defaultValue: T) => {
    const context = { current: defaultValue, Provider: Symbol("ContextProvider") };
    return context;
  };

  const react = {
    Fragment,
    createElement,
    createContext,
    useContext: <T,>(context: { current: T }) => context.current,
    useState: <T,>(initial: T | (() => T)): [T, (next: T | ((prev: T) => T)) => void] => {
      const slot = nextSlot(() => ({ kind: "state" as const, value: typeof initial === "function" ? (initial as () => T)() : initial }));
      const setState = (next: T | ((prev: T) => T)) => {
        const resolved = typeof next === "function" ? (next as (prev: T) => T)(slot.value as T) : next;
        if (!Object.is(slot.value, resolved)) {
          slot.value = resolved;
          dirty = true;
        }
      };
      return [slot.value as T, setState];
    },
    useMemo: <T,>(factory: () => T, deps?: readonly unknown[]): T => {
      const index = cursor++;
      const existing = slots[index];
      if (!existing || existing.kind !== "memo" || depsChanged(existing.deps, deps)) {
        const value = factory();
        slots[index] = { kind: "memo", deps, value };
        return value;
      }
      return existing.value as T;
    },
    useCallback: <T extends (...args: never[]) => unknown>(fn: T, deps?: readonly unknown[]): T => {
      const index = cursor++;
      const existing = slots[index];
      if (!existing || existing.kind !== "memo" || depsChanged(existing.deps, deps)) {
        slots[index] = { kind: "memo", deps, value: fn };
        return fn;
      }
      return existing.value as T;
    },
    useRef: <T,>(initial: T): { current: T } => {
      const slot = nextSlot(() => ({ kind: "ref" as const, current: initial }));
      return slot as { current: T };
    },
    useEffect: () => undefined,
    useLayoutEffect: () => undefined,
  };

  const render = <P,>(component: (props: P) => unknown, props: P): unknown => {
    let result: unknown;
    let passes = 0;
    do {
      dirty = false;
      cursor = 0;
      result = component(props);
      passes++;
      if (passes > 10) throw new Error("too many render-phase state updates");
    } while (dirty);
    return result;
  };

  return { react, render };
}

function chainableGesture(): Record<string, unknown> {
  const gesture: Record<string, unknown> = {};
  const chain = () => gesture;
  for (const method of ["withTestId", "enabled", "shouldCancelWhenOutside", "onTouchesDown", "onTouchesUp", "onTouchesCancelled", "onFinalize", "minDuration", "maxDuration", "maxDistance", "onStart", "onBegin", "onEnd"]) {
    gesture[method] = chain;
  }
  return gesture;
}

function createReactNativeStub(os: "android" | "ios") {
  const Pressable = Symbol("Pressable");
  const View = Symbol("View");
  const StyleSheet = {
    create: <T extends Record<string, unknown>>(styles: T): T => styles,
    flatten: flattenStyle,
    absoluteFill: ABSOLUTE_FILL,
    hairlineWidth: 0.5,
  };
  return { Platform: { OS: os }, Pressable, View, StyleSheet };
}

function createReanimatedStub() {
  const AnimatedView = Symbol("Animated.View");
  return {
    __esModule: true,
    default: { View: AnimatedView },
    useAnimatedStyle: (factory: () => Record<string, unknown>) => factory(),
    useAnimatedProps: (factory: () => Record<string, unknown>) => factory(),
    useSharedValue: <T,>(initial: T) => ({ value: initial }),
    withTiming: <T,>(value: T) => value,
    runOnJS: <T extends (...args: never[]) => unknown>(fn: T) => fn,
  };
}

function createGestureHandlerStub() {
  const GestureDetector = Symbol("GestureDetector");
  return {
    GestureDetector,
    Gesture: {
      Manual: chainableGesture,
      LongPress: chainableGesture,
      Tap: chainableGesture,
      Race: () => chainableGesture(),
    },
  };
}

function loadTsxModule(filePath: string, mocks: Record<string, unknown>): Record<string, unknown> {
  const source = readFileSync(filePath, "utf8");
  const transpiled = ts.transpileModule(source, {
    fileName: filePath,
    compilerOptions: {
      jsx: ts.JsxEmit.React,
      module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2022,
      esModuleInterop: true,
    },
  }).outputText;
  const fallbackRequire = createRequire(filePath);
  const exportsObj: Record<string, unknown> = {};
  const moduleObj = { exports: exportsObj };
  const customRequire = (specifier: string): unknown => {
    if (specifier in mocks) return mocks[specifier];
    return fallbackRequire(specifier);
  };
  const fn = new Function("exports", "require", "module", "__filename", "__dirname", "React", transpiled);
  fn(exportsObj, customRequire, moduleObj, filePath, dirname(filePath), mocks.react);
  return moduleObj.exports as Record<string, unknown>;
}

function loadScreenReaderActions(reactNativeStub: Record<string, unknown>) {
  return loadTsxModule(resolve(UI_DIR, "screenReaderActions.ts"), { "react-native": reactNativeStub });
}

function isElement(node: unknown): node is ElementNode {
  return typeof node === "object" && node !== null && "type" in node && "props" in node;
}

function walkElements(node: unknown, visit: (el: ElementNode) => void, invokeRenderProp?: (fn: (arg: Record<string, unknown>) => unknown) => unknown): void {
  if (Array.isArray(node)) {
    for (const child of node) walkElements(child, visit, invokeRenderProp);
    return;
  }
  if (typeof node === "function" && invokeRenderProp) {
    walkElements(invokeRenderProp(node as (arg: Record<string, unknown>) => unknown), visit, invokeRenderProp);
    return;
  }
  if (!isElement(node)) return;
  visit(node);
  walkElements(node.props.children, visit, invokeRenderProp);
}

function findElements(root: unknown, predicate: (el: ElementNode) => boolean, invokeRenderProp?: (fn: (arg: Record<string, unknown>) => unknown) => unknown): ElementNode[] {
  const found: ElementNode[] = [];
  walkElements(
    root,
    (el) => {
      if (predicate(el)) found.push(el);
    },
    invokeRenderProp,
  );
  return found;
}

function flattenStyle(style: unknown): Record<string, unknown> {
  const merged: Record<string, unknown> = {};
  const visit = (entry: unknown) => {
    if (!entry) return;
    if (Array.isArray(entry)) {
      for (const item of entry) visit(item);
      return;
    }
    if (typeof entry === "object") Object.assign(merged, entry as Record<string, unknown>);
  };
  visit(style);
  return merged;
}

type PressInPlaceHarness = {
  PressInPlace: (props: Record<string, unknown>) => unknown;
  Pressable: symbol;
  View: symbol;
  runtime: HookRuntime;
  setRowPressed: (color: string) => void;
};

function createPressInPlaceHarness(os: "android" | "ios", initialRowPressed = "rgba(0,0,0,0.06)"): PressInPlaceHarness {
  const runtime = createHookRuntime();
  const rn = createReactNativeStub(os);
  const reanimated = createReanimatedStub();
  const gestureHandler = createGestureHandlerStub();
  const screenReader = loadScreenReaderActions(rn);
  let rowPressed = initialRowPressed;

  const mod = loadTsxModule(PRESS_IN_PLACE_PATH, {
    react: runtime.react,
    "react-native": rn,
    "react-native-gesture-handler": gestureHandler,
    "react-native-reanimated": reanimated,
    "./contrast": { useReduceMotion: () => false },
    "./motion": { pressMotion: { down: { duration: 80 }, up: { duration: 150 } } },
    "./pressFeedback": {},
    "./screenReaderActions": screenReader,
    "./theme": { useTheme: () => ({ rowPressed }) },
    "./tokens": { ink: { clear: "#00000000" }, press: { textOpacity: 0.35, iconOpacity: 0.35, filledOpacity: 0.8, textScale: 0.96, iconScale: 0.92, filledScale: 0.97, glyphScale: 0.9 } },
  });

  return {
    PressInPlace: mod.PressInPlace as (props: Record<string, unknown>) => unknown,
    Pressable: rn.Pressable,
    View: rn.View,
    runtime,
    setRowPressed: (color: string) => {
      rowPressed = color;
    },
  };
}

function directChildrenOf(node: ElementNode): unknown[] {
  const children = node.props.children;
  return Array.isArray(children) ? children : children === undefined ? [] : [children];
}

test("Android round PressInPlace suppresses native square focus, shows a non-intercepting capsule overlay on focus, and hides it on blur", () => {
  const harness = createPressInPlaceHarness("android", "rgba(0,0,0,0.06)");
  const props = { label: "Tabs", round: true, onPress: () => undefined, children: "icon" };

  const unfocusedTree = harness.runtime.render(harness.PressInPlace, props);
  const pressable = findElements(unfocusedTree, (el) => el.type === harness.Pressable)[0];
  assert.ok(pressable, "renders Pressable");
  assert.deepEqual(pressable.props.android_ripple, SYSTEM_SQUARE_FOCUS_OFF);
  assert.equal(typeof pressable.props.onFocus, "function");
  assert.equal(typeof pressable.props.onBlur, "function");
  assert.deepEqual(findElements(unfocusedTree, (el) => el.props.testID === "pressInPlaceRoundFocus"), []);

  (pressable.props.onFocus as () => void)();
  const focusedTree = harness.runtime.render(harness.PressInPlace, props);
  const face = findElements(focusedTree, (el) => el.props.testID === "pressInPlaceFace")[0];
  assert.ok(face, "renders pressInPlaceFace");
  const overlays = findElements(face, (el) => el.props.testID === "pressInPlaceRoundFocus");
  assert.equal(overlays.length, 1);
  const overlay = overlays[0]!;
  assert.equal(overlay.type, harness.View);
  assert.equal(overlay.props.pointerEvents, "none");
  assert.deepEqual(flattenStyle(overlay.props.style), {
    ...ABSOLUTE_FILL,
    borderRadius: 9999,
    backgroundColor: "rgba(0,0,0,0.06)",
  });
  const faceChildren = directChildrenOf(face);
  assert.equal(faceChildren.at(-1), overlay);

  harness.setRowPressed("rgba(255,255,255,0.1)");
  const darkFocusedTree = harness.runtime.render(harness.PressInPlace, props);
  const darkOverlay = findElements(darkFocusedTree, (el) => el.props.testID === "pressInPlaceRoundFocus")[0];
  assert.ok(darkOverlay);
  assert.equal(flattenStyle(darkOverlay.props.style).backgroundColor, "rgba(255,255,255,0.1)");

  const focusedPressable = findElements(darkFocusedTree, (el) => el.type === harness.Pressable)[0]!;
  (focusedPressable.props.onBlur as () => void)();
  const blurredTree = harness.runtime.render(harness.PressInPlace, props);
  assert.deepEqual(findElements(blurredTree, (el) => el.props.testID === "pressInPlaceRoundFocus"), []);
});

test("disabled suppresses Android round focus overlay both initially and when disabled while focused, without reviving stale focus on re-enable", () => {
  const initiallyDisabled = createPressInPlaceHarness("android");
  const disabledTree = initiallyDisabled.runtime.render(initiallyDisabled.PressInPlace, {
    label: "New Tab",
    round: true,
    disabled: true,
    onPress: () => undefined,
    children: "icon",
  });
  const disabledPressable = findElements(disabledTree, (el) => el.type === initiallyDisabled.Pressable)[0]!;
  assert.equal(disabledPressable.props.disabled, true);
  assert.deepEqual(disabledPressable.props.android_ripple, SYSTEM_SQUARE_FOCUS_OFF);
  assert.equal(disabledPressable.props.onFocus, undefined);
  assert.equal(disabledPressable.props.onBlur, undefined);
  assert.deepEqual(findElements(disabledTree, (el) => el.props.testID === "pressInPlaceRoundFocus"), []);

  const transitioning = createPressInPlaceHarness("android");
  const baseProps = { label: "Page Menu", round: true, onPress: () => undefined, children: "icon" };
  const initialTree = transitioning.runtime.render(transitioning.PressInPlace, { ...baseProps, disabled: false });
  const initialPressable = findElements(initialTree, (el) => el.type === transitioning.Pressable)[0]!;
  (initialPressable.props.onFocus as () => void)();

  const focusedTree = transitioning.runtime.render(transitioning.PressInPlace, { ...baseProps, disabled: false });
  assert.equal(findElements(focusedTree, (el) => el.props.testID === "pressInPlaceRoundFocus").length, 1);

  const afterDisableTree = transitioning.runtime.render(transitioning.PressInPlace, { ...baseProps, disabled: true });
  const afterDisablePressable = findElements(afterDisableTree, (el) => el.type === transitioning.Pressable)[0]!;
  assert.equal(afterDisablePressable.props.disabled, true);
  assert.equal(afterDisablePressable.props.onFocus, undefined);
  assert.equal(afterDisablePressable.props.onBlur, undefined);
  assert.deepEqual(findElements(afterDisableTree, (el) => el.props.testID === "pressInPlaceRoundFocus"), []);

  const reenabledTree = transitioning.runtime.render(transitioning.PressInPlace, { ...baseProps, disabled: false });
  assert.deepEqual(findElements(reenabledTree, (el) => el.props.testID === "pressInPlaceRoundFocus"), []);
  const reenabledPressable = findElements(reenabledTree, (el) => el.type === transitioning.Pressable)[0]!;
  (reenabledPressable.props.onFocus as () => void)();
  const refocusedTree = transitioning.runtime.render(transitioning.PressInPlace, { ...baseProps, disabled: false });
  assert.equal(findElements(refocusedTree, (el) => el.props.testID === "pressInPlaceRoundFocus").length, 1);
});

test("non-round buttons on Android and round buttons on iOS leave native focus untouched and render no round focus overlay", () => {
  const androidSquare = createPressInPlaceHarness("android");
  const squareTree = androidSquare.runtime.render(androidSquare.PressInPlace, {
    label: "Square",
    onPress: () => undefined,
    children: "icon",
  });
  const squarePressable = findElements(squareTree, (el) => el.type === androidSquare.Pressable)[0]!;
  assert.equal(squarePressable.props.android_ripple, undefined);
  assert.equal(squarePressable.props.onFocus, undefined);
  assert.equal(squarePressable.props.onBlur, undefined);
  assert.deepEqual(findElements(squareTree, (el) => el.props.testID === "pressInPlaceRoundFocus"), []);

  const iosRound = createPressInPlaceHarness("ios");
  const iosTree = iosRound.runtime.render(iosRound.PressInPlace, {
    label: "Tabs",
    round: true,
    onPress: () => undefined,
    children: "icon",
  });
  const iosPressable = findElements(iosTree, (el) => el.type === iosRound.Pressable)[0]!;
  assert.equal(iosPressable.props.android_ripple, undefined);
  assert.equal(iosPressable.props.onFocus, undefined);
  assert.equal(iosPressable.props.onBlur, undefined);
  assert.deepEqual(findElements(iosTree, (el) => el.props.testID === "pressInPlaceRoundFocus"), []);

  const roundToggle = createPressInPlaceHarness("android");
  const first = roundToggle.runtime.render(roundToggle.PressInPlace, { label: "Toggle", round: true, onPress: () => undefined, children: "icon" });
  (findElements(first, (el) => el.type === roundToggle.Pressable)[0]!.props.onFocus as () => void)();
  assert.equal(findElements(roundToggle.runtime.render(roundToggle.PressInPlace, { label: "Toggle", round: true, onPress: () => undefined, children: "icon" }), (el) => el.props.testID === "pressInPlaceRoundFocus").length, 1);
  assert.deepEqual(findElements(roundToggle.runtime.render(roundToggle.PressInPlace, { label: "Toggle", round: false, onPress: () => undefined, children: "icon" }), (el) => el.props.testID === "pressInPlaceRoundFocus"), []);
  assert.deepEqual(findElements(roundToggle.runtime.render(roundToggle.PressInPlace, { label: "Toggle", round: true, onPress: () => undefined, children: "icon" }), (el) => el.props.testID === "pressInPlaceRoundFocus"), []);
});

test("pressing, press-in, long-pressing, and screen-reader activation all work while an Android round button is focused", () => {
  const harness = createPressInPlaceHarness("android");
  let presses = 0;
  let pressIns = 0;
  let longPresses = 0;
  let extraActions = 0;
  const props = {
    label: "Tabs",
    round: true,
    onPress: () => {
      presses++;
    },
    onPressIn: () => {
      pressIns++;
    },
    onLongPress: () => {
      longPresses++;
    },
    actions: [
      {
        name: "nextTab",
        label: "Next Tab",
        run: () => {
          extraActions++;
        },
      },
    ],
    children: "icon",
  };

  const initial = harness.runtime.render(harness.PressInPlace, props);
  (findElements(initial, (el) => el.type === harness.Pressable)[0]!.props.onFocus as () => void)();

  const focusedTree = harness.runtime.render(harness.PressInPlace, props);
  const overlay = findElements(focusedTree, (el) => el.props.testID === "pressInPlaceRoundFocus")[0];
  assert.ok(overlay);
  assert.equal(overlay.props.pointerEvents, "none");

  const pressable = findElements(focusedTree, (el) => el.type === harness.Pressable)[0]!;
  (pressable.props.onPressIn as () => void)();
  (pressable.props.onPress as () => void)();
  (pressable.props.onLongPress as () => void)();
  (pressable.props.onAccessibilityAction as (event: { nativeEvent: { actionName: string } }) => void)({ nativeEvent: { actionName: "activate" } });
  (pressable.props.onAccessibilityAction as (event: { nativeEvent: { actionName: string } }) => void)({ nativeEvent: { actionName: "nextTab" } });

  assert.equal(pressIns, 1);
  assert.equal(presses, 2);
  assert.equal(longPresses, 1);
  assert.equal(extraActions, 1);
});

function createConsumerHarness() {
  const PressInPlaceTag = Symbol("PressInPlace");
  const Stub = (name: string) => Symbol(name);
  const rn = createReactNativeStub("android");
  const reanimated = createReanimatedStub();
  const gestureHandler = createGestureHandlerStub();
  const haptics = { barPress: () => undefined };
  const newTabCalls = { count: 0 };
  const pageMenuOpens = { count: 0 };

  const uiBarrel = {
    BarPlusGlyph: Stub("BarPlusGlyph"),
    ChromeSurface: Stub("ChromeSurface"),
    LoadWash: Stub("LoadWash"),
    PlateInk: Stub("PlateInk"),
    PlatePlusGlyph: Stub("PlatePlusGlyph"),
    PlateSymbol: Stub("PlateSymbol"),
    PlateSystemGlyph: Stub("PlateSystemGlyph"),
    PressInPlace: PressInPlaceTag,
    Symbol: Stub("Symbol"),
    barGlyphLayout: { circle: { pointSize: 16, weight: "medium", side: 18 } },
    capsule: (size: number) => size / 2,
    chromeLayout: { barCastsShadow: true, barSideInset: 16 },
    controlSize: { bar: 44 },
    floatingBarLayout: { control: 44, gap: 10, menuSymbol: 18, siteIcon: 14, addressSpacing: 8, addressLead: 14 },
    iconRoles: { newTab: "plus" },
    startLayout: { circleGlyph: 18 },
    useWashTint: () => "rgba(0,0,0,0.08)",
  };

  const renderComponent = (filePath: string, exportName: string, extraMocks: Record<string, unknown>, props: Record<string, unknown>): ElementNode[] => {
    const runtime = createHookRuntime();
    const mod = loadTsxModule(filePath, {
      react: runtime.react,
      "react-native": rn,
      "react-native-reanimated": reanimated,
      "react-native-gesture-handler": gestureHandler,
      "../../state/app/haptics": { haptics },
      "../ui": uiBarrel,
      "../ui/PressInPlace": { PressedGlyph: Stub("PressedGlyph") },
      ...extraMocks,
    });
    const component = mod[exportName] as (p: Record<string, unknown>) => unknown;
    const tree = runtime.render(component, props);
    return findElements(
      tree,
      (el) => el.type === PressInPlaceTag,
      (renderProp) => renderProp({ onLongPress: () => undefined, screenReaderActions: [], chrome: { foreground: "#000000", notSecure: "#FF3B30" }, roles: {} }),
    );
  };

  return { renderComponent, newTabCalls, pageMenuOpens, Stub };
}

test("all glass bar button consumers wire round={true} to PressInPlace and activate the Android round focus overlay", () => {
  const { renderComponent, newTabCalls, pageMenuOpens, Stub } = createConsumerHarness();
  let startPressed = 0;
  let glassPressed = 0;
  let tabsPressed = 0;
  let plusPressed = 0;

  const startButtons = renderComponent(
    START_BAR_BUTTONS_PATH,
    "StartCircleButton",
    {
      "../ui/sfSymbolNames": { SF_SYMBOL_NAMES: { gearshape: "gearshape" } },
      "../settings/UpdateDot": { NoticeDot: Stub("NoticeDot"), dotBesideGlyph: () => ({}), withUpdateWords: (label: string) => label },
    },
    { icon: "gearshape", label: "Settings", testID: "startSettings", dark: false, incognito: false, onPress: () => { startPressed++; } },
  );
  assert.equal(startButtons.length, 1);

  const chromeExtras = {
    "../../state/browse/store": {
      newIncognitoTab: () => undefined,
      newRegularTab: () => undefined,
      newTab: () => { newTabCalls.count++; },
      reopenLastClosed: () => undefined,
    },
    "../../state/browse/tabMenus": { menuOpenedHaptic: () => undefined },
    "../../state/tabs/hooks": { useCanReopen: () => false, useIncognito: () => false },
    "../../lib/sharedWords": { actionWords: { newTab: "New Tab", newIncognitoTab: "New Incognito Tab" } },
    "../ui/MenuTrigger": { MenuTrigger: Stub("MenuTrigger") },
  };

  const glassCircleButtons = renderComponent(
    CHROME_BUTTONS_PATH,
    "GlassCircleButton",
    chromeExtras,
    { icon: "magnifyingglass", label: "Search", testID: "deckSearch", dark: false, onPress: () => { glassPressed++; } },
  );
  assert.equal(glassCircleButtons.length, 1);

  const plusMenuButtons = renderComponent(
    CHROME_BUTTONS_PATH,
    "PlusMenuButton",
    chromeExtras,
    { width: 44, label: "New Tab", testID: "deckPlus", dark: false, place: {} },
  );
  assert.equal(plusMenuButtons.length, 1);

  const floatingBarExtras = {
    "../../state/search/store": { searchState: () => ({ open: false }) },
    "../../platform/lab": { markShownFrame: () => undefined },
    "../../state/browse/tabSwitch": { tabSwitchCuts: () => false },
    "../../state/browse/deckPull": {
      pageBarPreviewShown: { value: 0 },
      barReturnedToPage: () => undefined,
      deckPull: { cut: { value: false }, warm: { value: false }, barBack: { value: 0 }, shrink: { value: 0 }, stage: { value: 0 } },
    },
    "../../state/browse/store": {
      canCutDeckFromTap: () => false,
      cutDeckFromTabsTap: () => undefined,
      tabsPressedOnPhone: (_phone: number, run: () => void) => run(),
      useBrowse: { getState: () => ({ surface: "browsing" }) },
    },
    "../../state/browse/deckTurn": { deckTurn: { phone: { value: 0 } } },
    "../ui/coverFocus": { focusForScreenReader: () => () => undefined },
    "../../state/search/standbyReveal": {
      IDLE_PLUS_TOUCH: {},
      isTouchRelease: () => false,
      NO_EARLY_REVEAL: {},
      plusTouchDown: (touch: unknown) => touch,
      plusTouchUp: (touch: unknown) => ({ touch, accepted: false }),
      pressWithReveal: (_reveal: unknown, run: () => void) => run(),
      revealStandbyOnPress: () => ({}),
      useStandbyLayout: () => ({}),
    },
    "../../state/tabs/store": { currentTabs: () => ({ selectedId: "t1" }) },
    "./barReturn": {
      useBarReturn: () => ({
        centreGlass: { shown: true, shownMs: 0 },
        sidesGlass: { shown: true, shownMs: 0 },
        ids: { anchor: "a", face: "f" },
        leading: {},
        trailing: {},
        sidesShown: true,
        centreShown: true,
        leadingGlyphs: {},
        trailingGlyphs: {},
        centreGlyphs: {},
      }),
    },
    "./AddressFace": { AddressFace: Stub("AddressFace"), AddressLeaf: Stub("AddressLeaf"), DestinationFallbackLeaf: Stub("DestinationFallbackLeaf") },
    "./DownloadIndicator": { DownloadIndicator: Stub("DownloadIndicator") },
    "../../state/browse/destination": {
      destination: { id: { value: "" } },
      destinationAddresses: { value: {} },
      destinationLeafShows: () => false,
      destinationStandsIn: () => false,
    },
    "../ui/UiFrameMark": { UiFrameMark: Stub("UiFrameMark"), uiFrameMarkStyle: {} },
    "./NotSecureLock": { NotSecureLock: Stub("NotSecureLock") },
    "./tabsMenu": { TabsMenuTrigger: Stub("TabsMenuTrigger") },
    "./addressMenu": { AddressMenuTrigger: Stub("AddressMenuTrigger"), BrowsingPlusMenuTrigger: Stub("BrowsingPlusMenuTrigger") },
    "../../state/search/omnibox": { display: () => ({ host: "example.com" }) },
    "./barWords": { newTabLabel: (isPrivate: boolean) => (isPrivate ? "New Incognito Tab" : "New Tab") },
    "./pageMenuOpener": {
      openPageMenuFrom: (_getRef: () => unknown, onMore: () => void) => {
        pageMenuOpens.count++;
        onMore();
      },
    },
    "../ui/IncognitoSpecs": { privateMark: {} },
    "../ui/motion": { glassFadeMs: 180 },
    "./HostPill": { useFoldGlyphs: () => ({}) },
    "../../state/search/searchTiming": { useGlassTrace: () => undefined },
    "./BottomBar": { TabStack: Stub("TabStack") },
    "../ui/FabricCatchUp": { FabricCatchUp: Stub("FabricCatchUp") },
    "../../state/browse/hooks": { useDeckOwnsBar: () => false },
    "../../state/page/hooks": { usePageBusy: () => false },
    "./PagePull": { PullGhost: Stub("PullGhost"), PullGlyphs: Stub("PullGlyphs") },
    "../tabs/DeckBarGlyphs": {
      DeckLeadingGlyph: Stub("DeckLeadingGlyph"),
      PlusGlyph: Stub("PlusGlyph"),
      SearchTabsGlyph: Stub("SearchTabsGlyph"),
      SearchTabsGlyphs: Stub("SearchTabsGlyphs"),
    },
    "../../lib/bottomBarSpan": { DUO_PLUS_ABOVE: 54 },
    "../../lib/sharedWords": { pageWords: { untitledTab: "Untitled" } },
  };

  const tab = { id: "t1", url: "https://example.com", title: "Example", isPrivate: false, faviconUrl: null };
  let morePressed = 0;

  const floatingBarMenuButtons = renderComponent(
    FLOATING_BAR_PATH,
    "FloatingBar",
    floatingBarExtras,
    {
      tab,
      order: [tab],
      roles: {},
      dark: false,
      showsPlus: true,
      onTabs: () => undefined,
      onTabsMenu: () => undefined,
      onStep: () => undefined,
      onAddress: () => undefined,
      onPlus: () => undefined,
      onMore: () => { morePressed++; },
    },
  );
  assert.equal(floatingBarMenuButtons.length, 1);
  assert.equal(floatingBarMenuButtons[0]!.props.label, "Page Menu");

  const floatingTabsButtons = renderComponent(
    FLOATING_BAR_PATH,
    "FloatingTabsButton",
    floatingBarExtras,
    {
      tab,
      order: [tab],
      roles: {},
      dark: false,
      testID: "floatingBarTabs",
      onTabs: () => { tabsPressed++; },
      onTabsMenu: () => undefined,
      onStep: () => undefined,
    },
  );
  assert.equal(floatingTabsButtons.length, 1);
  assert.equal(floatingTabsButtons[0]!.props.label, "Tabs");

  const floatingPlusButtons = renderComponent(
    FLOATING_BAR_PATH,
    "FloatingPlusButton",
    floatingBarExtras,
    {
      tab,
      dark: false,
      testID: "floatingBarPlus",
      onPlus: () => { plusPressed++; },
    },
  );
  assert.equal(floatingPlusButtons.length, 1);
  assert.equal(floatingPlusButtons[0]!.props.label, "New Tab");

  const consumers = [
    { name: "StartCircleButton", element: startButtons[0]!, readCalls: () => startPressed },
    { name: "GlassCircleButton", element: glassCircleButtons[0]!, readCalls: () => glassPressed },
    { name: "PlusMenuButton", element: plusMenuButtons[0]!, readCalls: () => newTabCalls.count },
    { name: "FloatingBar Page Menu", element: floatingBarMenuButtons[0]!, readCalls: () => morePressed },
    { name: "FloatingTabsButton", element: floatingTabsButtons[0]!, readCalls: () => tabsPressed },
    { name: "FloatingPlusButton", element: floatingPlusButtons[0]!, readCalls: () => plusPressed },
  ];

  for (const consumer of consumers) {
    assert.equal(consumer.element.props.round, true, `${consumer.name} must pass round to PressInPlace`);
    const harness = createPressInPlaceHarness("android");
    const unfocused = harness.runtime.render(harness.PressInPlace, consumer.element.props);
    const pressable = findElements(unfocused, (el) => el.type === harness.Pressable)[0]!;
    assert.deepEqual(pressable.props.android_ripple, SYSTEM_SQUARE_FOCUS_OFF, `${consumer.name} disables native square focus`);

    (pressable.props.onFocus as () => void)();
    const focused = harness.runtime.render(harness.PressInPlace, consumer.element.props);
    const overlay = findElements(focused, (el) => el.props.testID === "pressInPlaceRoundFocus")[0];
    assert.ok(overlay, `${consumer.name} renders round focus overlay on Android focus`);
    assert.equal(overlay.props.pointerEvents, "none", `${consumer.name} focus overlay does not intercept touches`);
    assert.equal(flattenStyle(overlay.props.style).borderRadius, 9999, `${consumer.name} focus overlay uses capsule radius`);

    const beforePress = consumer.readCalls();
    (findElements(focused, (el) => el.type === harness.Pressable)[0]!.props.onPress as () => void)();
    assert.equal(consumer.readCalls(), beforePress + 1, `${consumer.name} still activates while focused`);

    (findElements(focused, (el) => el.type === harness.Pressable)[0]!.props.onBlur as () => void)();
    const blurred = harness.runtime.render(harness.PressInPlace, consumer.element.props);
    assert.deepEqual(findElements(blurred, (el) => el.props.testID === "pressInPlaceRoundFocus"), [], `${consumer.name} clears overlay on blur`);
  }
  assert.equal(pageMenuOpens.count, 1);
});

test("PressInPlace composes caller transforms with press scale instead of replacing them", () => {
  const harness = createPressInPlaceHarness("ios");
  const tree = harness.runtime.render(harness.PressInPlace, {
    label: "Back",
    onPress: () => undefined,
    style: [{ opacity: 0.9 }, { transform: [{ translateX: 12 }, { rotate: "90deg" }] }],
    children: "icon",
  });
  const face = findElements(tree, (el) => el.props.testID === "pressInPlaceFace")[0];
  assert.ok(face, "renders pressInPlaceFace");
  const flat = flattenStyle(face.props.style);
  assert.deepEqual(flat.transform, [{ translateX: 12 }, { rotate: "90deg" }, { scale: 1 }]);
});
