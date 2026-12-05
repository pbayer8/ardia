import { useState } from "react";
import { Pressable, StyleSheet, Text, View, type LayoutChangeEvent } from "react-native";
import { withAlpha } from "../../lib/color";
import { linearGradientCss } from "../../lib/gradient";
import { barIsDark } from "../../lib/pageTone";
import { BAR_MATCH_WORDS, barMatchOffered, INTERFACE_STYLE_NAMES, INTERFACE_STYLES, type InterfaceStyleChoice } from "../../lib/appearance";
import { setInterfaceStyle } from "../../state/settings/actions";
import { useChromeStyle } from "../../state/settings/appearance";
import { usePreferences } from "../../state/settings/hooks";
import { capsule, ChromeSurface, font, FrostSource, GlassPrivacy, GlassSource, PlateInk, smoothCorners, Symbol, useDesign, useProfileLook, useTheme } from "../ui";
import { APPEARANCE_PREVIEW_FROST, APPEARANCE_PREVIEW_WORDS, appearancePreviewInk, appearancePreviewLayout as L, stylePictureInk, stylePictureLayout as P } from "./appearancePreviewTokens";
import { GLASS_CLARITY_WORDS, glassClarityText, useGlassClarityOffer } from "./glassClarity";

const usePreviewPage = () => {
  const theme = useTheme();
  const pageDark = !theme.dark;
  return { pageDark, ink: pageDark ? appearancePreviewInk.dark : appearancePreviewInk.light };
};

function useBandColors() {
  const look = useProfileLook();
  const theme = useTheme();
  return look.isNeutral ? [theme.tertiaryFill, theme.secondaryFill] : look.theme.length ? look.theme : [look.swatch];
}

function usePreviewSpoken() {
  const surface = useChromeStyle();
  const clarity = usePreferences((p) => p.glassClarity);
  const matches = usePreferences((p) => p.barMatchesPage);
  const glass = useGlassClarityOffer();
  const barMatch = barMatchOffered(useDesign());
  return [
    APPEARANCE_PREVIEW_WORDS.preview,
    INTERFACE_STYLE_NAMES[surface],
    glass === "adjustable" ? `${GLASS_CLARITY_WORDS.clarity} ${glassClarityText(clarity)}` : null,
    barMatch ? `${BAR_MATCH_WORDS.title} ${matches ? "on" : "off"}` : null,
  ]
    .filter(Boolean)
    .join(", ");
}

export function AppearancePreview({ radius = L.radius }: { radius?: number }) {
  const design = useDesign();
  const theme = useTheme();
  const look = useProfileLook();
  const matches = usePreferences((p) => p.barMatchesPage);
  const { pageDark, ink } = usePreviewPage();
  const band = useBandColors();
  const spoken = usePreviewSpoken();
  const [width, setWidth] = useState(0);
  const laidOut = (event: LayoutChangeEvent) => setWidth(event.nativeEvent.layout.width);
  const dark = barIsDark({ design, matchesPage: matches, glassTone: pageDark, toneBottom: ink.page, themeDark: theme.dark, bottomDark: pageDark });
  return (
    <View testID="appearancePreview" accessible accessibilityRole="image" accessibilityLabel={spoken} onLayout={laidOut} style={[styles.preview, { backgroundColor: ink.page, borderRadius: radius }]}>
      <FrostSource name={APPEARANCE_PREVIEW_FROST} style={StyleSheet.absoluteFill} pointerEvents="none" collapsable={false}>
        <View style={[StyleSheet.absoluteFill, { backgroundColor: ink.page }]} />
        <View style={styles.page}>
          <View style={[styles.heading, { backgroundColor: ink.heading }]} />
          <View style={[styles.rule, { backgroundColor: ink.rule }]} />
          {L.lineWidths.map((lineWidth, index) => (
            <View key={lineWidth} style={[styles.line, { width: lineWidth, backgroundColor: index === 1 ? withAlpha(look.swatch, L.linkShare) : ink.line }]} />
          ))}
        </View>
        <View style={[styles.band, { experimental_backgroundImage: linearGradientCss(band, true, width, L.band) }]} />
      </FrostSource>
      <GlassPrivacy value={false}>
        <GlassSource name={APPEARANCE_PREVIEW_FROST}>
          <View style={styles.bar} pointerEvents="none">
            <ChromeSurface shape="circle" cornerRadius={capsule(L.control)} incognito={false} dark={dark} barShadow interactive={false} tellsTone={false} style={styles.circle}>
              <PlateInk>{(plate) => <Symbol name="chevronLeft" size={L.glyph} color={plate.chrome.foreground} />}</PlateInk>
            </ChromeSurface>
            <ChromeSurface shape="capsule" cornerRadius={capsule(L.control)} incognito={false} dark={dark} barShadow interactive={false} tellsTone={false} style={styles.address}>
              <PlateInk>
                {(plate) => (
                  <>
                    <Symbol name="lockFill" size={L.glyph * L.lockScale} color={plate.chrome.secondary} />
                    <Text numberOfLines={1} allowFontScaling={false} style={[font.callout, styles.host, { color: plate.chrome.foreground }]}>
                      {APPEARANCE_PREVIEW_WORDS.sampleHost}
                    </Text>
                    <Symbol name="ellipsis" size={L.menuGlyph} color={plate.chrome.foreground} />
                  </>
                )}
              </PlateInk>
            </ChromeSurface>
            <ChromeSurface shape="circle" cornerRadius={capsule(L.control)} incognito={false} dark={dark} barShadow interactive={false} tellsTone={false} style={styles.circle}>
              <PlateInk>{(plate) => <Symbol name="plus" size={L.glyph} color={plate.chrome.foreground} />}</PlateInk>
            </ChromeSurface>
          </View>
        </GlassSource>
      </GlassPrivacy>
    </View>
  );
}

export function InterfaceStylePictures({ disabled = false }: { disabled?: boolean }) {
  const chosen = usePreferences((p) => p.interfaceStyle);
  return (
    <View testID="interfaceStylePictures" accessibilityRole="radiogroup" accessibilityLabel={APPEARANCE_PREVIEW_WORDS.style} style={styles.pictures}>
      {INTERFACE_STYLES.map((choice) => (
        <StylePicture key={choice} choice={choice} selected={chosen === choice} disabled={disabled} />
      ))}
    </View>
  );
}

function StylePicture({ choice, selected, disabled }: { choice: InterfaceStyleChoice; selected: boolean; disabled: boolean }) {
  const theme = useTheme();
  const { pageDark, ink } = usePreviewPage();
  const band = useBandColors();
  const look = useProfileLook();
  const [width, setWidth] = useState(0);
  const bar = pageDark ? stylePictureInk.dark : stylePictureInk.light;
  const glass = choice === "glass";
  const name = INTERFACE_STYLE_NAMES[choice];
  return (
    <Pressable
      testID={`interfaceStyle:${choice}`}
      accessibilityRole="radio"
      accessibilityLabel={name}
      accessibilityState={{ selected, checked: selected, ...(disabled ? { disabled } : {}) }}
      disabled={disabled}
      onPress={() => setInterfaceStyle(choice)}
      style={({ pressed }) => [styles.picture, pressed ? styles.pressed : null, disabled ? styles.disabled : null]}
    >
      <View style={[styles.ring, { borderColor: selected ? theme.formAccent : stylePictureInk.unselectedRing }]}>
        <View onLayout={(event) => setWidth(event.nativeEvent.layout.width)} style={[styles.thumb, { backgroundColor: ink.page, borderColor: theme.separator }]}>
          <View style={styles.thumbPage}>
            <View style={[styles.thumbLine, styles.thumbHeading, { backgroundColor: ink.heading }]} />
            <View style={[styles.thumbLine, { backgroundColor: withAlpha(look.swatch, L.linkShare) }]} />
            <View style={[styles.thumbLine, styles.thumbShort, { backgroundColor: ink.line }]} />
          </View>
          <View style={[styles.thumbBand, { experimental_backgroundImage: linearGradientCss(band, true, width, P.band) }]} />
          <View
            style={[
              styles.thumbBar,
              glass ? { backgroundColor: look.isNeutral ? bar.glass : withAlpha(look.tint, P.tintShare), borderColor: bar.glassRim, boxShadow: bar.glassShadow } : { backgroundColor: bar.classic, borderColor: bar.classicEdge },
            ]}
          >
            {glass ? <View style={[StyleSheet.absoluteFill, styles.thumbGlassFace, { backgroundColor: bar.glass }]} /> : null}
          </View>
        </View>
      </View>
      <Text style={[font.subheadline, styles.label, { color: theme.label }]}>{name}</Text>
      <View style={[styles.check, selected ? { backgroundColor: theme.formAccent } : { borderWidth: P.checkRing, borderColor: theme.tertiaryLabel }]}>
        {selected ? <Symbol name="checkmark" size={P.checkGlyph} color={stylePictureInk.checkInk} /> : null}
      </View>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  preview: { height: L.height, ...smoothCorners, overflow: "hidden" },
  page: { padding: L.pad, gap: L.lineGap },
  heading: { height: L.heading, width: L.headingWidth, borderRadius: capsule(L.heading) },
  rule: { height: L.rule, alignSelf: "stretch" },
  line: { height: L.line, borderRadius: capsule(L.line) },
  band: { position: "absolute", left: 0, right: 0, bottom: 0, height: L.band },
  bar: { position: "absolute", left: L.barSide, right: L.barSide, bottom: L.barBottom, flexDirection: "row", alignItems: "center", gap: L.barGap },
  circle: { width: L.control, height: L.control, alignItems: "center", justifyContent: "center" },
  address: { flex: 1, height: L.control, flexDirection: "row", alignItems: "center", gap: L.barGap, paddingHorizontal: L.pad },
  host: { flex: 1 },
  pictures: { flexDirection: "row", gap: P.gap, paddingVertical: P.rowPad },
  picture: { flex: 1, alignItems: "center", gap: P.labelGap },
  pressed: { opacity: P.pressedOpacity },
  disabled: { opacity: P.disabledOpacity },
  ring: { alignSelf: "stretch", padding: P.ringGap, borderWidth: P.ring, borderRadius: P.radius + P.ringGap + P.ring, ...smoothCorners },
  thumb: { height: P.height, borderRadius: P.radius, borderWidth: StyleSheet.hairlineWidth, ...smoothCorners, overflow: "hidden" },
  thumbPage: { padding: P.pad, gap: P.lineGap },
  thumbLine: { height: P.line, width: "80%", borderRadius: capsule(P.line) },
  thumbHeading: { width: "55%" },
  thumbShort: { width: "64%" },
  thumbBand: { position: "absolute", left: 0, right: 0, bottom: 0, height: P.band },
  thumbBar: { position: "absolute", left: P.barSide, right: P.barSide, bottom: P.barBottom, height: P.bar, borderRadius: capsule(P.bar), borderWidth: StyleSheet.hairlineWidth, overflow: "hidden" },
  thumbGlassFace: { borderRadius: capsule(P.bar) },
  label: { textAlign: "center" },
  check: { width: P.check, height: P.check, borderRadius: capsule(P.check), alignItems: "center", justifyContent: "center" },
});
