import { useMemo } from "react";
import { PlatformColor } from "react-native";
import { themeAccent, themePalette } from "@ardia/core/src/theme.ts";
import { Button, Form, HStack, LabeledContent, NavigationLink, RNHostView, Section, Slider, Text, Toggle, VStack } from "@expo/ui/swift-ui";
import { accessibilityAddTraits, accessibilityHidden, accessibilityLabel, accessibilityValue, buttonStyle, disabled, font, foregroundStyle, frame, monospacedDigit, navigationBarTitleDisplayMode, navigationTitle, padding, tint } from "@expo/ui/swift-ui/modifiers";
import { actionWords } from "../../lib/sharedWords";
import { rainbow } from "../../lib/themeEditor";
import { BAR_MATCH_WORDS, barMatchOffered, offeredScheme, SCHEME_CHOICES, SCHEME_NAMES } from "../../lib/appearance";
import { useScreenLayout } from "../../state/app/screenLayout";
import { beginGlassClarityDrag, setBarMatchesPage, setColorChoice, setGlassClarity, setPageBorder, setPageCornerRadius, setSchemeChoice, settleGlassClarity } from "../../state/settings/actions";
import { usePreferences } from "../../state/settings/hooks";
import { chooseCustomTheme, resetPresetTheme } from "../../state/settings/customTheme";
import { selectedSwatch } from "../../state/settings/themeDraft";
import { PAGE_CORNER_RADIUS } from "../../state/settings/preferences";
import { settingsRouteKey } from "../../state/settings/nav";
import { CUSTOM_CHOICE } from "../../lib/profileLook";
import type { PresetColor } from "../../state/settings/preferences";
import { matchMyMac } from "../../state/sync/actions";
import { useSyncEnabled } from "../../state/sync/hooks";
import { syncOffered } from "../../state/sync/offer";
import { ColorSwatch, contentMargins, controlSize, modifierList, PROFILE_COLORS, neverBounces, settingsChrome, settingsLayout, settingsSwitchStyle, settingsTint, settingsUIAvailable, themeEditorLayout, useDesign, useProfileLook, type ProfileColor } from "../ui";
import { ExpoChoiceRow } from "./ExpoSettingsParts";
import { ExpoAppIconLink } from "./ExpoAppIconPage";
import { AppearancePreview, InterfaceStylePictures } from "./AppearancePreview";
import { GLASS_CLARITY_WORDS, glassClarityText, useGlassClarityOffer, useSettlesGlassClarity } from "./glassClarity";

const COLORS = Object.keys(PROFILE_COLORS) as ProfileColor[];
const FILL = Number.MAX_SAFE_INTEGER;
const SWATCH_HIT = controlSize.hitTarget;
const ROW_LENGTH = 5;
const RAINBOW = rainbow(themeEditorLayout.rainbowStops);
const SECONDARY = { type: "hierarchical", style: "secondary" } as const;
export const CUSTOM_SWATCH_LABEL = "Custom";
export const PAGE_BORDER_WORDS = {
  section: "Page",
  border: "Page Border",
  radius: "Corner Radius",
  footerOn: "The page sits in a rounded card with a margin around it.",
  footerOff: "The page fills the screen edge to edge.",
} as const;

export function ExpoAppearancePage() {
  const syncEnabled = useSyncEnabled();
  const offersSync = syncOffered();
  const scheme = offeredScheme(usePreferences((p) => p.schemeChoice), offersSync);
  const schemeChoices = offersSync ? SCHEME_CHOICES : SCHEME_CHOICES.filter((choice) => choice !== "matchMac");
  const chosen = usePreferences((p) => p.colorChoice);
  const edited = usePreferences((p) => (p.colorChoice && p.colorChoice !== CUSTOM_CHOICE ? Boolean(p.presetThemes[p.colorChoice]) : false));
  const look = useProfileLook();
  const picked = usePreferences((p) => selectedSwatch(p, look));
  const wide = useScreenLayout((s) => s.layout.name === "wide");
  const glass = useGlassClarityOffer();
  const barMatch = barMatchOffered(useDesign());
  return (
    <Form modifiers={modifierList(navigationTitle("Appearance"), navigationBarTitleDisplayMode("inline"), tint(PlatformColor("systemBlue")), settingsChrome(), neverBounces(), contentMargins({ edges: "top", length: settingsLayout.expoListTop }))}>
      <Section>
        <RNHostView matchContents={{ vertical: true }}>
          <AppearancePreview />
        </RNHostView>
      </Section>
      <Section>
        <VStack alignment="leading" spacing={12} modifiers={[padding({ vertical: 4 })]}>
          <Text>{actionWords.color}</Text>
          <HStack spacing={0}>
            {COLORS.slice(0, ROW_LENGTH).map((color) => (
              <Swatch key={color} color={color} selected={color === picked} />
            ))}
          </HStack>
          <HStack spacing={0}>
            {COLORS.slice(ROW_LENGTH).map((color) => (
              <Swatch key={color} color={color} selected={color === picked} />
            ))}
            <CustomSwatch selected={picked === "custom"} />
          </HStack>
        </VStack>
        <NavigationLink value={settingsRouteKey({ page: "theme" })}>
          <Text>Edit theme</Text>
        </NavigationLink>
        {edited && chosen && chosen !== CUSTOM_CHOICE ? <Button label={resetLabel(chosen)} onPress={() => resetPresetTheme(chosen)} /> : null}
        {syncEnabled ? (
          <Toggle isOn={chosen === null} onIsOnChange={(on) => matchMyMac(on, look)} modifiers={modifierList(settingsSwitchStyle())}>
            <Text>Match My Mac</Text>
          </Toggle>
        ) : null}
      </Section>
      <Section title="Interface style" footer={<Text>Reduce Transparency in iOS Settings always uses Classic.</Text>}>
        <RNHostView matchContents={{ vertical: true }}>
          <InterfaceStylePictures />
        </RNHostView>
      </Section>
      {glass === "hidden" ? null : <GlassSection reduced={glass === "reduced"} />}
      {barMatch ? <BarMatchSection /> : null}
      <Section title="Light or dark" footer={<Text>{offersSync ? "Match My Mac follows your Mac. System follows this device." : "System follows this device."}</Text>}>
        {schemeChoices.map((choice) => (
          <ExpoChoiceRow key={choice} title={SCHEME_NAMES[choice]} checked={scheme === choice} onPress={() => setSchemeChoice(choice)} />
        ))}
      </Section>
      <ExpoAppIconLink />
      {wide ? <PageBorderSection /> : null}
    </Form>
  );
}

function PageBorderSection() {
  const bordered = usePreferences((p) => p.pageBorder);
  const radius = usePreferences((p) => p.pageCornerRadius);
  const shown = `${radius} pt`;
  return (
    <Section title={PAGE_BORDER_WORDS.section} footer={<Text>{bordered ? PAGE_BORDER_WORDS.footerOn : PAGE_BORDER_WORDS.footerOff}</Text>}>
      <Toggle isOn={bordered} onIsOnChange={setPageBorder} modifiers={modifierList(settingsSwitchStyle())}>
        <Text>{PAGE_BORDER_WORDS.border}</Text>
      </Toggle>
      {bordered ? (
        <VStack alignment="leading" spacing={8} modifiers={[padding({ vertical: 4 })]}>
          <LabeledContent label={PAGE_BORDER_WORDS.radius} modifiers={[accessibilityHidden(true)]}>
            <Text modifiers={[monospacedDigit()]}>{shown}</Text>
          </LabeledContent>
          <Slider value={radius} min={PAGE_CORNER_RADIUS.min} max={PAGE_CORNER_RADIUS.max} step={1} onValueChange={setPageCornerRadius} modifiers={[accessibilityLabel(PAGE_BORDER_WORDS.radius), accessibilityValue(shown)]} />
        </VStack>
      ) : null}
    </Section>
  );
}

function BarMatchSection() {
  const matches = usePreferences((p) => p.barMatchesPage);
  return (
    <Section footer={<Text>{BAR_MATCH_WORDS.footer}</Text>}>
      <Toggle isOn={matches} onIsOnChange={setBarMatchesPage} modifiers={modifierList(settingsSwitchStyle())}>
        <Text>{BAR_MATCH_WORDS.title}</Text>
      </Toggle>
    </Section>
  );
}

function GlassSection({ reduced }: { reduced: boolean }) {
  const clarity = usePreferences((p) => p.glassClarity);
  const shown = glassClarityText(clarity);
  useSettlesGlassClarity();
  return (
    <Section title={GLASS_CLARITY_WORDS.section}>
      <VStack alignment="leading" spacing={8} modifiers={[padding({ vertical: 4 })]}>
        <LabeledContent label={GLASS_CLARITY_WORDS.clarity} modifiers={[accessibilityHidden(true)]}>
          <Text modifiers={[monospacedDigit()]}>{shown}</Text>
        </LabeledContent>
        <Slider
          value={clarity}
          min={0}
          max={1}
          onValueChange={(value) => setGlassClarity(value)}
          onEditingChanged={(editing) => (editing ? beginGlassClarityDrag() : settleGlassClarity())}
          minimumValueLabel={<SliderEnd text={GLASS_CLARITY_WORDS.frosted} />}
          maximumValueLabel={<SliderEnd text={GLASS_CLARITY_WORDS.clear} />}
          modifiers={[accessibilityLabel(GLASS_CLARITY_WORDS.accessibility), accessibilityValue(shown), disabled(reduced)]}
        />
      </VStack>
    </Section>
  );
}

const SliderEnd = ({ text }: { text: string }) => <Text modifiers={[font({ textStyle: "footnote" }), foregroundStyle(SECONDARY), accessibilityHidden(true)]}>{text}</Text>;

export const presetName = (color: PresetColor, edited: boolean) => (edited ? `${PROFILE_COLORS[color].name}, edited` : PROFILE_COLORS[color].name);

const resetLabel = (color: PresetColor) => `Reset to ${PROFILE_COLORS[color].name}`;

function Swatch({ color, selected }: { color: PresetColor; selected: boolean }) {
  const edits = usePreferences((p) => p.presetThemes[color] ?? null);
  const colors = useMemo(() => (edits ? [...themePalette(edits)] : null), [edits]);
  const name = presetName(color, edits !== null);
  return (
    <Button onPress={() => setColorChoice(color)} modifiers={[buttonStyle("plain"), frame({ maxWidth: FILL, minHeight: SWATCH_HIT }), accessibilityLabel(name), accessibilityAddTraits(selected ? ["isButton", "isSelected"] : ["isButton"])]}>
      {settingsUIAvailable() ? colors && edits ? <ColorSwatch preset={color} colors={colors} ring={themeAccent(edits)} isSelected={selected} /> : <ColorSwatch preset={color} isSelected={selected} /> : <Text>{name}</Text>}
    </Button>
  );
}

function CustomSwatch({ selected }: { selected: boolean }) {
  const look = useProfileLook();
  const saved = usePreferences((p) => p.customTheme);
  const colors = useMemo(() => (saved ? themePalette(saved) : RAINBOW), [saved]);
  const ring = saved ? themeAccent(saved) : settingsTint.neutral;
  return (
    <Button onPress={() => chooseCustomTheme(look)} modifiers={[buttonStyle("plain"), frame({ maxWidth: FILL, minHeight: SWATCH_HIT }), accessibilityLabel(CUSTOM_SWATCH_LABEL), accessibilityAddTraits(selected ? ["isButton", "isSelected"] : ["isButton"])]}>
      {settingsUIAvailable() ? <ColorSwatch preset="plum" colors={[...colors]} ring={ring} isSelected={selected} /> : <Text>{CUSTOM_SWATCH_LABEL}</Text>}
    </Button>
  );
}
