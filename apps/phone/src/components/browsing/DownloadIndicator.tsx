import { useEffect, useMemo } from "react";
import { Platform, Pressable, StyleSheet, View } from "react-native";
import { GesturePressable } from "../ui/GesturePressable";
import Animated, { cancelAnimation, Easing, FadeIn, FadeOut, useAnimatedStyle, useSharedValue, withRepeat, withTiming } from "react-native-reanimated";
import Svg, { Circle, Path, Rect } from "react-native-svg";
import { inkChannels, plateLuminance } from "../../lib/readableInk";
import { useDownloadOutcomes } from "../../state/downloads/outcomes";
import { useRunningDownloads } from "../../state/downloads/running";
import { combinedProgress, downloadSlot, indicatorSlop, slotLabel, type DownloadSlot } from "../../state/downloads/runningRules";
import { openDownloadsFromIndicator } from "../../state/page/pageDownloads";
import { haptics } from "../../state/app/haptics";
import { spaceAccentFor, tabsMotion, useDesign, useProfileLook, useReduceMotion, useSurfaceInk } from "../ui";
import { useMaterialTheme } from "../ui/materialTheme";
import { PRIVATE_ACCENT, useIncognitoLook } from "../ui/theme";
import { downloadAccent, downloadBars, downloadIndicatorLayout as L, downloadOutcomeInk, type BarShade, type DownloadAccent } from "./downloadIndicatorTokens";

type BarScheme = { primary: string; onPrimary: string; surfaceContainer: string; surfaceContainerHigh: string };

export type DownloadIndicatorPlace = "bar" | "pill";

const LIGHT_INK_LUMINANCE = 0.2;

const shadeUnder = (ink: string): BarShade => {
  const [red, green, blue] = inkChannels(ink);
  return plateLuminance(red, green, blue) > LIGHT_INK_LUMINANCE ? "dark" : "light";
};


function useDownloadAccent(shade: BarShade, barScheme: BarScheme | undefined): DownloadAccent {
  const material = useDesign() === "material";
  const app = useMaterialTheme().scheme;
  const scheme = barScheme ?? app;
  const look = useProfileLook();
  const incognito = useIncognitoLook();
  return useMemo(() => {
    if (material) return downloadAccent({ fill: scheme.primary, ink: scheme.primary, on: scheme.onPrimary }, [scheme.surfaceContainer, scheme.surfaceContainerHigh]);
    const space = incognito ? PRIVATE_ACCENT : spaceAccentFor(look, shade === "dark");
    return downloadAccent({ fill: space.spaceAccent, ink: space.spaceAccentInk, on: space.onSpaceAccent }, downloadBars[shade]);
  }, [material, scheme, look, incognito, shade]);
}

export function useDownloadSlot(): DownloadSlot {
  const shown = useRunningDownloads((s) => s.indicatorShown);
  const running = useRunningDownloads((s) => s.running);
  const done = useDownloadOutcomes((s) => s.done);
  const failed = useDownloadOutcomes((s) => s.failed);
  return useMemo(() => downloadSlot(shown, running, done, failed), [shown, running, done, failed]);
}

export function DownloadIndicator({ place = "bar", ink, scheme, testID = "downloadIndicator", gesture = false }: { place?: DownloadIndicatorPlace; ink?: string; scheme?: BarScheme; testID?: string; gesture?: boolean }) {
  const slot = useDownloadSlot();
  if (slot.kind === "none") return null;
  return <ShownIndicator slot={slot} place={place} ink={ink} scheme={scheme} testID={testID} gesture={gesture} />;
}

function ShownIndicator({ slot, place, ink, scheme, testID, gesture }: { slot: Exclude<DownloadSlot, { kind: "none" }>; place: DownloadIndicatorPlace; ink?: string; scheme?: BarScheme; testID: string; gesture: boolean }) {
  const plate = useSurfaceInk();
  const reduceMotion = useReduceMotion();
  const look = L[place];
  const color = ink ?? plate.chrome.foreground;
  const shade: BarShade = ink ? shadeUnder(ink) : plate.dark ? "dark" : "light";
  const accent = useDownloadAccent(shade, scheme);
  const Press = (gesture ? GesturePressable : Pressable) as typeof Pressable;
  return (
    <Animated.View entering={INDICATOR_IN} exiting={INDICATOR_OUT} style={[styles.slot, { width: look.slot }]}>
      <Press
        testID={testID}
        accessibilityRole="button"
        accessibilityLabel={slotLabel(slot)}
        accessibilityHint="Opens Downloads."
        accessibilityLiveRegion="polite"
        hitSlop={indicatorSlop(look.ring, Platform.OS)}
        onPressIn={haptics.barPress}
        onPress={openDownloadsFromIndicator}
        style={({ pressed }) => [styles.hit, pressed ? styles.pressed : null]}
      >
        <View testID={`${testID}Glyph`} accessibilityElementsHidden importantForAccessibility="no-hide-descendants" style={{ width: look.ring, height: look.ring }}>
          {slot.kind === "ring" ? (
            <DownloadRing progress={combinedProgress(slot.rows)} size={look.ring} stroke={look.stroke} color={color} arc={accent.arc} reduceMotion={reduceMotion} />
          ) : slot.kind === "done" ? (
            <DownloadCheck key={slot.serial} size={look.ring} accent={accent} reduceMotion={reduceMotion} />
          ) : (
            <Animated.View entering={INDICATOR_IN}>
              <DownloadWarningGlyph size={look.ring} shade={shade} />
            </Animated.View>
          )}
        </View>
      </Press>
    </Animated.View>
  );
}

export function DownloadRing({ progress, size, stroke, color, arc = color, reduceMotion }: { progress: number | null; size: number; stroke: number; color: string; arc?: string; reduceMotion: boolean }) {
  const turn = useSharedValue(0);
  const spins = progress === null && !reduceMotion;
  useEffect(() => {
    if (!spins) {
      cancelAnimation(turn);
      turn.value = 0;
      return;
    }
    turn.value = 0;
    turn.value = withRepeat(withTiming(1, { duration: L.spinMs, easing: Easing.linear }), -1, false);
    return () => cancelAnimation(turn);
  }, [spins]);
  const spin = useAnimatedStyle(() => ({ transform: [{ rotate: `${turn.value * 360}deg` }] }));
  const radius = (size - stroke) / 2 - L.glyphInset;
  const around = 2 * Math.PI * radius;
  const shown = progress === null ? L.indeterminateShare : Math.min(1, Math.max(0, progress));
  const centre = size / 2;
  const arrow = size * L.arrowShare;
  const top = centre - arrow / 2;
  const bottom = centre + arrow / 2;
  const wing = arrow * L.wingShare;
  return (
    <View testID="downloadRing" style={{ width: size, height: size }}>
      <Svg width={size} height={size} style={StyleSheet.absoluteFill}>
        <Circle cx={centre} cy={centre} r={radius} stroke={color} strokeOpacity={L.trackOpacity} strokeWidth={stroke} fill="none" />
        <Path d={`M${centre} ${top}L${centre} ${bottom}M${centre - wing} ${bottom - wing}L${centre} ${bottom}L${centre + wing} ${bottom - wing}`} stroke={color} strokeWidth={stroke * L.arrowStroke} strokeLinecap="round" strokeLinejoin="round" fill="none" />
      </Svg>
      <Animated.View style={[StyleSheet.absoluteFill, spin]}>
        <Svg width={size} height={size}>
          <Circle testID="downloadRingArc" cx={centre} cy={centre} r={radius} stroke={arc} strokeWidth={stroke} strokeLinecap="round" fill="none" strokeDasharray={`${around} ${around}`} strokeDashoffset={around * (1 - shown)} transform={`rotate(-90 ${centre} ${centre})`} />
        </Svg>
      </Animated.View>
    </View>
  );
}

function DownloadCheck({ size, accent, reduceMotion }: { size: number; accent: DownloadAccent; reduceMotion: boolean }) {
  const grown = useSharedValue(reduceMotion ? 1 : 0);
  useEffect(() => {
    if (reduceMotion) return;
    grown.value = withTiming(1, { duration: tabsMotion.surfaceFade, easing: Easing.out(Easing.cubic) });
  }, []);
  const grow = useAnimatedStyle(() => ({ transform: [{ scale: L.checkFromScale + (1 - L.checkFromScale) * grown.value }] }));
  const unit = size / L.glyphGrid;
  const [first, corner, last] = L.checkTick;
  return (
    <Animated.View testID="downloadCheck" entering={INDICATOR_IN} style={grow}>
      <Svg width={size} height={size}>
        <Circle testID="downloadCheckFill" cx={size / 2} cy={size / 2} r={size / 2 - L.glyphInset} fill={accent.checkFill} />
        <Path d={`M${first[0] * unit} ${first[1] * unit}L${corner[0] * unit} ${corner[1] * unit}L${last[0] * unit} ${last[1] * unit}`} stroke={accent.checkMark} strokeWidth={L.tickStroke * unit} strokeLinecap="round" strokeLinejoin="round" fill="none" />
      </Svg>
    </Animated.View>
  );
}

export function DownloadWarningGlyph({ size, shade }: { size: number; shade: BarShade }) {
  const ink = downloadOutcomeInk.warning[shade];
  const unit = size / L.glyphGrid;
  const edge = ink.edge ? L.warningEdge : 0;
  return (
    <View testID="downloadWarning">
      <Svg width={size} height={size}>
        <Rect testID="downloadWarningFill" x={edge / 2 + L.glyphInset} y={edge / 2 + L.glyphInset} width={size - edge - L.glyphInset * 2} height={size - edge - L.glyphInset * 2} rx={L.warningCorner * unit} fill={ink.fill} stroke={ink.edge ?? "none"} strokeWidth={edge} />
        <Path d={`M${size / 2} ${L.warningBar.top * unit}L${size / 2} ${L.warningBar.bottom * unit}`} stroke={ink.glyph} strokeWidth={L.tickStroke * unit} strokeLinecap="round" />
        <Circle cx={size / 2} cy={L.warningDot.y * unit} r={L.warningDot.r * unit} fill={ink.glyph} />
      </Svg>
    </View>
  );
}

const INDICATOR_IN = FadeIn.duration(tabsMotion.surfaceFade);
const INDICATOR_OUT = FadeOut.duration(tabsMotion.surfaceFade);

const styles = StyleSheet.create({
  slot: { alignSelf: "stretch", alignItems: "center", justifyContent: "center" },
  hit: { alignItems: "center", justifyContent: "center" },
  pressed: { opacity: 0.5 },
});
