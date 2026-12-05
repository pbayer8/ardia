import { useEffect, useState, useSyncExternalStore } from "react";
import { Keyboard, Platform, useWindowDimensions } from "react-native";
import { KeyboardState, runOnJS, useAnimatedKeyboard, useAnimatedReaction, useSharedValue, type SharedValue } from "react-native-reanimated";
import { hardwareKeyboardShown, subscribeHardwareKeyboard } from "@ardia/phone-native";
import { whenIdle } from "../../lib/whenIdle";
import { keyboardIsUp, TRAY_LIFT } from "../../lib/trayMotion";
import { pages } from "../../platform/pages";
import { useSearchSession } from "../../state/search/hooks";
import { searchState } from "../../state/search/store";
import { useIncognito } from "../../state/tabs/hooks";
import { useTabs } from "../../state/tabs/store";
import { keyboardTargets } from "../../platform/keyboard";
import { currentPreferences, setPreference } from "../../state/settings/store";

let knownFull = 0;

const KEYBOARD_REMEMBER_STEP = 4;
const REMEMBERED_WINDOWS = 4;

const windowKey = (width: number, height: number) => `${Math.round(width)}x${Math.round(height)}`;

function rememberedHeights(): Map<string, number> {
  const heights = new Map<string, number>();
  for (const entry of currentPreferences().keyboardHeights.split(";")) {
    const [key, height] = entry.split("=");
    if (key && height) heights.set(key, Number(height));
  }
  return heights;
}

export const rememberedKeyboardHeight = (width: number, height: number) => rememberedHeights().get(windowKey(width, height)) ?? 0;

function rememberKeyboardHeight(width: number, height: number, keyboard: number) {
  const key = windowKey(width, height);
  const heights = rememberedHeights();
  if (Math.abs((heights.get(key) ?? 0) - keyboard) < KEYBOARD_REMEMBER_STEP) return;
  heights.delete(key);
  heights.set(key, Math.round(keyboard));
  const kept = [...heights].slice(-REMEMBERED_WINDOWS).map(([at, value]) => `${at}=${value}`);
  setPreference("keyboardHeights", kept.join(";"));
}

export type TrayKeyboard = { height: SharedValue<number>; state: SharedValue<KeyboardState>; full: SharedValue<number>; target: number };

export function useTrayKeyboard(): TrayKeyboard {
  const keyboard = useAnimatedKeyboard({ isStatusBarTranslucentAndroid: true, isNavigationBarTranslucentAndroid: true });
  const window = useWindowDimensions();
  const full = useSharedValue(rememberedKeyboardHeight(window.width, window.height));
  const [target, setTarget] = useState(() => (Keyboard.isVisible() ? knownFull : 0));
  useEffect(() => {
    if (keyboard.height.value > TRAY_LIFT.keyboardThreshold) return;
    full.value = rememberedKeyboardHeight(window.width, window.height);
  }, [window.width, window.height]);
  const remember = (height: number) => {
    if (height <= TRAY_LIFT.keyboardThreshold) return;
    knownFull = height;
    full.value = height;
    rememberKeyboardHeight(window.width, window.height, height);
  };
  useEffect(() => {
    if (Platform.OS === "android" && keyboardTargets.isAvailable()) {
      const now = keyboardTargets.current();
      if (now && now.height > TRAY_LIFT.keyboardThreshold) remember(now.height);
      const willChange = keyboardTargets.addWillChangeListener((change) => {
        remember(change.target);
        setTarget(change.target > TRAY_LIFT.keyboardThreshold ? change.target : 0);
      });
      const didChange = keyboardTargets.addDidChangeListener((change) => {
        remember(change.height);
        setTarget(change.height > TRAY_LIFT.keyboardThreshold ? change.height : 0);
      });
      return () => {
        willChange.remove();
        didChange.remove();
      };
    }
    const shows = Platform.OS === "ios" ? ["keyboardWillShow", "keyboardWillChangeFrame"] : ["keyboardDidShow"];
    const hides = Platform.OS === "ios" ? ["keyboardWillHide"] : ["keyboardDidHide"];
    const subscriptions = [
      ...shows.map((name) =>
        Keyboard.addListener(name as "keyboardWillShow", (event) => {
          remember(event.endCoordinates.height);
          setTarget(event.endCoordinates.height);
        }),
      ),
      ...hides.map((name) => Keyboard.addListener(name as "keyboardWillHide", () => setTarget(0))),
    ];
    return () => subscriptions.forEach((subscription) => subscription.remove());
  }, []);
  useAnimatedReaction(
    () => keyboard.state.value,
    (state, previous) => {
      if (state === previous) return;
      if (state === KeyboardState.OPEN && keyboardIsUp(keyboard.height.value)) {
        full.value = keyboard.height.value;
        runOnJS(remember)(keyboard.height.value);
        runOnJS(setTarget)(keyboard.height.value);
      } else if (state === KeyboardState.OPENING && full.value > 0) runOnJS(setTarget)(full.value);
      else if (state === KeyboardState.CLOSING) runOnJS(setTarget)(0);
    },
  );
  return { height: keyboard.height, state: keyboard.state, full, target };
}

const WEB_VIEW_IDLE_DELAY_MS = 120;
const WEB_VIEW_IDLE_TIMEOUT_MS = 1_000;

export function usePrepareTabPage(enabled: boolean, state: SharedValue<KeyboardState>) {
  const session = useSearchSession();
  const incognito = useIncognito();
  const hardwareKeyboard = useSyncExternalStore(subscribeHardwareKeyboard, hardwareKeyboardShown);
  const [imeOpen, setImeOpen] = useState(false);
  const prepares = Platform.OS === "android" && enabled && !incognito;
  useAnimatedReaction(
    () => prepares && state.value === KeyboardState.OPEN,
    (open, was) => {
      if (open !== was) runOnJS(setImeOpen)(open);
    },
    [prepares, state],
  );
  useEffect(() => {
    if (!prepares || (!imeOpen && !hardwareKeyboard)) return;
    return whenIdle(() => {
      const tray = searchState();
      const ime = state.value;
      const settled = ime === KeyboardState.OPEN || ((ime === KeyboardState.CLOSED || ime === KeyboardState.UNKNOWN) && hardwareKeyboardShown());
      if (settled && tray.open && tray.session === session && !tray.editsPage && !useTabs.getState().incognito) {
        void pages.prepareNewPage()?.catch(() => undefined);
      }
    }, WEB_VIEW_IDLE_DELAY_MS, WEB_VIEW_IDLE_TIMEOUT_MS);
  }, [prepares, state, imeOpen, hardwareKeyboard, session]);
}
