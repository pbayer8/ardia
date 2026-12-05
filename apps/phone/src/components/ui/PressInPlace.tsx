import { createContext, useContext, useMemo, useState, type ComponentProps, type ReactNode, type Ref } from "react";
import { Platform, Pressable, StyleSheet, View, type StyleProp, type ViewInstance, type ViewStyle } from "react-native";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import Animated, { useAnimatedStyle, useSharedValue, withTiming, type SharedValue } from "react-native-reanimated";
import { useReduceMotion } from "./contrast";
import { pressMotion } from "./motion";
import { type PressKind } from "./pressFeedback";
import { screenReaderActions } from "./screenReaderActions";
import { useTheme } from "./theme";
import { ink, press } from "./tokens";

type Props = {
  label: string;
  hint?: string;
  value?: string;
  longPressLabel?: string;
  actions?: { name: string; label: string; run: () => void }[];
  onPress: () => void;
  onLongPress?: () => void;
  onPressIn?: () => void;
  disabled?: boolean;
  checked?: boolean;
  busy?: boolean;
  grow?: boolean;
  kind?: PressKind;
  dims?: PressDims;
  round?: boolean;
  ref?: Ref<ViewInstance>;
  style?: StyleProp<ViewStyle>;
  children: ReactNode;
};

export type PressDims = "button" | "glyph";

const HeldDown = createContext<SharedValue<number> | null>(null);

const SYSTEM_SQUARE_FOCUS_OFF = { color: "transparent", foreground: true } as const;

const PRESSED_OPACITY: Record<Exclude<PressKind, "row">, number> = { text: press.textOpacity, icon: press.iconOpacity, filled: press.filledOpacity };

const PRESSED_SCALE: Record<Exclude<PressKind, "row"> | "glyph", number> = {
  text: press.textScale,
  icon: press.iconScale,
  filled: press.filledScale,
  glyph: press.glyphScale,
};

export function pressedOpacity(kind: Exclude<PressKind, "row">, held: number): number {
  "worklet";
  return 1 - (1 - PRESSED_OPACITY[kind]) * held;
}

export function pressedScale(kind: Exclude<PressKind, "row"> | "glyph", held: number, reduceMotion = false): number {
  "worklet";
  if (reduceMotion) return 1;
  return 1 - (1 - PRESSED_SCALE[kind]) * held;
}

export function usePressTouch(testID: string, disabled: boolean, reduceMotion = false) {
  const held = useSharedValue(0);
  const touch = useMemo(
    () =>
      Gesture.Manual()
        .withTestId(testID)
        .enabled(!disabled)
        .shouldCancelWhenOutside(true)
        .onTouchesDown(() => {
          held.value = reduceMotion ? 1 : withTiming(1, pressMotion.down);
        })
        .onTouchesUp((_event, manager) => {
          held.value = reduceMotion ? 0 : withTiming(0, pressMotion.up);
          manager.fail();
        })
        .onTouchesCancelled((_event, manager) => {
          held.value = reduceMotion ? 0 : withTiming(0, pressMotion.up);
          manager.fail();
        })
        .onFinalize(() => {
          held.value = reduceMotion ? 0 : withTiming(0, pressMotion.up);
        }),
    [held, testID, disabled, reduceMotion],
  );
  return { held, touch };
}

export function PressInPlace({ label, hint, value, longPressLabel, actions, onPress, onLongPress, onPressIn, disabled = false, checked, busy, grow, kind = "icon", dims = "button", round = false, ref, style, children }: Props) {
  const { rowPressed } = useTheme();
  const reduceMotion = useReduceMotion();
  const drawsRoundFocus = round && Platform.OS === "android";
  const tracksRoundFocus = drawsRoundFocus && !disabled;
  const [keyboardFocused, setKeyboardFocused] = useState(false);
  if (keyboardFocused && !tracksRoundFocus) setKeyboardFocused(false);
  const { held, touch } = usePressTouch(`pressInPlace:${label}`, disabled, reduceMotion);
  const dimsButton = dims === "button";
  const callerTransform = StyleSheet.flatten(style)?.transform;
  const rowLook = useAnimatedStyle(() => (dimsButton && kind === "row" ? { backgroundColor: !disabled && held.value > 0 ? rowPressed : ink.clear } : {}), [disabled, dimsButton, kind, rowPressed]);
  const buttonLook = useAnimatedStyle(() => {
    if (kind === "row") return {};
    const down = disabled ? 0 : held.value;
    const scale = pressedScale(dimsButton ? kind : "glyph", down, reduceMotion);
    const transform = Array.isArray(callerTransform) ? [...callerTransform, { scale }] : [{ scale }];
    if (!dimsButton) return { transform };
    return { opacity: pressedOpacity(kind, down), transform };
  }, [disabled, dimsButton, kind, reduceMotion, callerTransform]);
  const exposed = actions
    ? screenReaderActions([{ name: "activate", run: onPress }, ...(onLongPress ? [{ name: "longpress", label: longPressLabel, run: onLongPress }] : []), ...actions])
    : {};
  return (
    <Pressable
      ref={ref}
      accessibilityRole={checked === undefined ? "button" : "switch"}
      accessibilityLabel={label}
      accessibilityHint={hint}
      accessibilityValue={value ? { text: value } : undefined}
      {...exposed}
      accessibilityState={{ disabled, ...(checked === undefined ? null : { checked }), ...(busy === undefined ? null : { busy }) }}
      disabled={disabled}
      style={grow ? styles.grow : undefined}
      onPress={onPress}
      onLongPress={onLongPress}
      onPressIn={onPressIn}
      android_ripple={drawsRoundFocus ? SYSTEM_SQUARE_FOCUS_OFF : undefined}
      onFocus={tracksRoundFocus ? () => setKeyboardFocused(true) : undefined}
      onBlur={tracksRoundFocus ? () => setKeyboardFocused(false) : undefined}
    >
      <GestureDetector gesture={touch}>
        <Animated.View testID="pressInPlaceFace" collapsable={false} style={[style, rowLook, buttonLook]}>
          <HeldDown.Provider value={dimsButton ? null : held}>{children}</HeldDown.Provider>
          {tracksRoundFocus && keyboardFocused ? <View testID="pressInPlaceRoundFocus" pointerEvents="none" style={[StyleSheet.absoluteFill, styles.roundFocus, { backgroundColor: rowPressed }]} /> : null}
        </Animated.View>
      </GestureDetector>
    </Pressable>
  );
}

export function GlyphPressFace({ testID, disabled = false, children }: { testID: string; disabled?: boolean; children: ReactNode }) {
  const reduceMotion = useReduceMotion();
  const { held, touch } = usePressTouch(testID, disabled, reduceMotion);
  const scaleLook = useAnimatedStyle(() => ({ transform: [{ scale: pressedScale("glyph", disabled ? 0 : held.value, reduceMotion) }] }), [disabled, reduceMotion]);
  return (
    <GestureDetector gesture={touch}>
      <Animated.View testID="glyphPressFace" collapsable={false} style={scaleLook}>
        <HeldDown.Provider value={held}>{children}</HeldDown.Provider>
      </Animated.View>
    </GestureDetector>
  );
}

export function PressedGlyph({ style, ...rest }: ComponentProps<typeof Animated.View>) {
  const held = useContext(HeldDown);
  const idle = useSharedValue(0);
  const from = held ?? idle;
  const dim = useAnimatedStyle(() => ({ opacity: pressedOpacity("icon", from.value) }));
  return <Animated.View {...rest} style={[style, dim]} />;
}

const styles = StyleSheet.create({ grow: { flex: 1 }, roundFocus: { borderRadius: 9999 } });
