import { useMemo, useRef, useState, type ReactNode } from "react";
import { Pressable, ScrollView, StyleSheet, useWindowDimensions, View, type PressableAndroidRippleConfig, type PressableStateCallbackType, type StyleProp, type ViewStyle } from "react-native";
import { Gesture, GestureDetector } from "react-native-gesture-handler";
import { useMenuTitle } from "../../state/page/hooks";
import { useTab } from "../../state/tabs/hooks";
import { usePressStyle, type PressKind } from "../ui";

const WEB_ADDRESS = /^https?:\/\//i;

export const menuAddress = (url: string | null | undefined, title: string): string => (url && WEB_ADDRESS.test(url) ? url : title);

export function useMenuAddress(tabId: string): string {
  const title = useMenuTitle(tabId);
  const url = useTab(tabId)?.url;
  return menuAddress(url, title);
}

type FrameStyle = StyleProp<ViewStyle> | ((state: PressableStateCallbackType) => StyleProp<ViewStyle>);

type AddressButtonProps = {
  testID: string;
  label: string;
  hint: string;
  onPress: () => void;
  lineHeight: number;
  lines: number;
  style?: FrameStyle;
  pressKind?: PressKind;
  ripple?: PressableAndroidRippleConfig;
  leading?: ReactNode;
  children: ReactNode;
};

export function AddressButton({ testID, label, hint, onPress, lineHeight, lines, style, pressKind, ripple, leading, children }: AddressButtonProps) {
  const { fontScale } = useWindowDimensions();
  const maxHeight = Math.ceil(lineHeight * Math.max(1, fontScale) * lines);
  const [overflows, setOverflows] = useState(false);
  const measured = useRef({ content: 0, viewport: 0 });
  const measureOverflow = () => setOverflows(measured.current.content > (measured.current.viewport || maxHeight) + 1);
  const scrollsAddress = useMemo(() => Gesture.Native().disallowInterruption(true).shouldCancelWhenOutside(false).enabled(overflows), [overflows]);
  const framePressStyle = usePressStyle(pressKind ?? "text", { style });
  const textPressStyle = usePressStyle(pressKind ?? "text", { style: styles.textPress });
  const scroll = (
    <GestureDetector gesture={scrollsAddress}>
      <ScrollView
        style={[styles.scroll, { maxHeight }]}
        contentContainerStyle={styles.content}
        scrollEnabled={overflows}
        nestedScrollEnabled
        keyboardShouldPersistTaps="handled"
        bounces={false}
        overScrollMode="never"
        showsVerticalScrollIndicator={overflows}
        onLayout={(event) => {
          measured.current.viewport = event.nativeEvent.layout.height;
          measureOverflow();
        }}
        onContentSizeChange={(_, height) => {
          measured.current.content = height;
          measureOverflow();
        }}
      >
        <Pressable testID={`${testID}Text`} accessible={false} importantForAccessibility="no" android_ripple={ripple} onPress={onPress} style={pressKind ? textPressStyle : styles.textPress}>
          {children}
        </Pressable>
      </ScrollView>
    </GestureDetector>
  );
  return (
    <Pressable testID={testID} accessibilityRole="button" accessibilityLabel={label} accessibilityHint={hint} android_ripple={ripple} onPress={onPress} style={pressKind ? framePressStyle : style}>
      {leading ? (
        <>
          {leading}
          <View style={styles.fill}>{scroll}</View>
        </>
      ) : (
        scroll
      )}
    </Pressable>
  );
}

const styles = StyleSheet.create({
  scroll: { flexGrow: 0 },
  content: { flexGrow: 1 },
  textPress: { flexGrow: 1, justifyContent: "center" },
  fill: { flex: 1, minWidth: 0 },
});
