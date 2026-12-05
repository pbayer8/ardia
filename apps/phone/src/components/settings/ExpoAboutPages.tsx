import { PlatformColor } from "react-native";
import { Button, Form, HStack, Image, LabeledContent, NavigationLink, Section, Spacer, Text, VStack } from "@expo/ui/swift-ui";
import { accessibilityAddTraits, accessibilityHidden, accessibilityHint, font, foregroundStyle, frame, lineLimit, listRowBackground, navigationBarTitleDisplayMode, navigationTitle, opacity, padding, shadow, textSelection, tint, truncationMode } from "@expo/ui/swift-ui/modifiers";
import { copy } from "../../lib/platformCopy";
import { appVersion, openFromSettings } from "../../state/settings/actions";
import { PHONON_NOTICES, type PhononNotices } from "../../state/settings/phononNotices";
import { settingsRouteKey } from "../../state/settings/nav";
import { countUsage } from "../../state/telemetry/telemetry";
import { AppIconPreview, bouncesWhenLong, modifierList, neverBounces, settingsChrome, settingsUIAvailable, useTheme } from "../ui";
import { dataCredits, LIBRARY_CREDITS } from "./DataPages";
import { useWhenOpened } from "./settingsOpened";

const FILL = Number.MAX_SAFE_INTEGER;
const SECONDARY = { type: "hierarchical", style: "secondary" } as const;
const BLUE = PlatformColor("systemBlue");
const LINKS = [
  { title: "ardia.dev", url: "https://ardia.dev" },
  { title: "Release Notes", url: "https://ardia.dev/release-notes" },
  { title: "Source Code", url: "https://github.com/ardia-browser/ardia" },
] as const;

const page = (title: string) => modifierList(navigationTitle(title), navigationBarTitleDisplayMode("inline"), tint(BLUE), settingsChrome(), neverBounces());

const longPage = (title: string) => modifierList(navigationTitle(title), navigationBarTitleDisplayMode("inline"), tint(BLUE), settingsChrome(), bouncesWhenLong());

export function ExpoAboutPage() {
  const theme = useTheme();
  return (
    <Form modifiers={page("About Ardia")}>
      <Section>
        <VStack spacing={12} modifiers={[frame({ maxWidth: FILL }), listRowBackground("clear")]}>
          {settingsUIAvailable() ? <AppIconPreview side={72} modifiers={[shadow({ radius: 10, y: 4, color: "rgba(0,0,0,0.12)" })]} /> : null}
          <VStack spacing={4}>
            <Text modifiers={[font({ textStyle: "title", weight: "bold" }), accessibilityAddTraits(["isHeader"])]}>Ardia</Text>
            <Text modifiers={[font({ textStyle: "subheadline" }), foregroundStyle(SECONDARY), textSelection(true)]}>{appVersion()}</Text>
          </VStack>
        </VStack>
      </Section>
      <Section footer={<Text>{copy().privacy}</Text>}>
        {LINKS.map((link) => (
          <Button key={link.url} onPress={() => openFromSettings(link.url)} modifiers={[accessibilityHint("Opens in a new tab")]}>
            <HStack>
              <Text modifiers={[foregroundStyle(theme.formAccent)]}>{link.title}</Text>
              <Spacer />
              <Image systemName="arrow.up.forward" modifiers={[font({ textStyle: "footnote", weight: "semibold" }), foregroundStyle(theme.formAccent), opacity(0.35), accessibilityHidden(true)]} />
            </HStack>
          </Button>
        ))}
      </Section>
      <Section>
        <NavigationLink value={settingsRouteKey({ page: "licenses" })}>
          <Text>Open Source Licenses</Text>
        </NavigationLink>
      </Section>
    </Form>
  );
}

export function ExpoLicensesPage() {
  return (
    <Form modifiers={longPage("Open Source Licenses")}>
      {dataCredits().map((credit) => (
        <Section key={credit.name}>
          <VStack alignment="leading" spacing={4} modifiers={[padding({ vertical: 2 }), frame({ maxWidth: FILL, alignment: "leading" })]}>
            <Text modifiers={[font({ textStyle: "body", weight: "semibold" })]}>{credit.name}</Text>
            <Text modifiers={[font({ textStyle: "subheadline" }), foregroundStyle(SECONDARY)]}>{credit.use}</Text>
          </VStack>
          <LabeledContent label="License">
            <Text>{credit.license}</Text>
          </LabeledContent>
          <Button onPress={() => openFromSettings(credit.url)} modifiers={[accessibilityHint("Opens in a new tab")]}>
            <Text modifiers={[lineLimit(1), truncationMode("middle")]}>{credit.url.replace(/^https:\/\//, "")}</Text>
          </Button>
        </Section>
      ))}
      {PHONON_NOTICES ? (
        <Section>
          <NavigationLink value={settingsRouteKey({ page: "talkToMeNotices" })}>
            <VStack alignment="leading" spacing={2} modifiers={[frame({ maxWidth: FILL, alignment: "leading" })]}>
              <Text>{TALK_TO_ME_NOTICES_TITLE}</Text>
              <Text modifiers={[font({ textStyle: "footnote" }), foregroundStyle(SECONDARY)]}>The licenses of the Rust crates Phonon links</Text>
            </VStack>
          </NavigationLink>
        </Section>
      ) : null}
      <Section title="Code in This App">
        {LIBRARY_CREDITS.flatMap((credit) => [
          <Button key={`${credit.name}@${credit.detail}`} onPress={() => openFromSettings(credit.url)} modifiers={[tint("primary"), accessibilityHint("Opens in a new tab")]}>
            <HStack spacing={12}>
              <VStack alignment="leading" spacing={2} modifiers={[frame({ maxWidth: FILL, alignment: "leading" })]}>
                <Text modifiers={[lineLimit(1)]}>{credit.name}</Text>
                <Text modifiers={[font({ textStyle: "footnote" }), foregroundStyle(SECONDARY), lineLimit(2)]}>{credit.detail}</Text>
              </VStack>
              <Text modifiers={[font({ textStyle: "footnote" }), foregroundStyle(SECONDARY)]}>{credit.license}</Text>
            </HStack>
          </Button>,
          ...(credit.notice ? [<Text key={`${credit.name}@${credit.detail}:notice`} modifiers={[font({ textStyle: "caption" }), foregroundStyle(SECONDARY), textSelection(true)]}>{credit.notice}</Text>] : []),
        ])}
      </Section>
    </Form>
  );
}

const TALK_TO_ME_NOTICES_TITLE = "Talk to Me’s Engine";

const crateLicense = (crate: PhononNotices["crates"][number]) => `${crate.license} · texts ${crate.texts.join(", ")}`;

export function ExpoTalkToMeNoticesPage() {
  useWhenOpened(() => countUsage("talk_to_me_notices_opened"));
  const notices = PHONON_NOTICES;
  return (
    <Form modifiers={longPage(TALK_TO_ME_NOTICES_TITLE)}>
      {notices ? (
        <>
          <Section>
            <Text>{`Talk to Me speaks through PhononCore, the compiled core of Gradium’s ptts ${notices.version}, built from these ${notices.crates.length} Rust crates. Each shows its license and the numbers of its license texts, which follow the list.`}</Text>
          </Section>
          <Section title="Crates">
            {notices.crates.map((crate) => (
              <Button key={`${crate.name}@${crate.version}`} onPress={() => openFromSettings(crate.source)} modifiers={[tint("primary"), accessibilityHint("Opens in a new tab")]}>
                <VStack alignment="leading" spacing={2} modifiers={[frame({ maxWidth: FILL, alignment: "leading" })]}>
                  <Text>{`${crate.name} ${crate.version}`}</Text>
                  <Text modifiers={[font({ textStyle: "footnote" }), foregroundStyle(SECONDARY)]}>{crateLicense(crate)}</Text>
                </VStack>
              </Button>
            ))}
          </Section>
          {notices.texts.map((text, index) => (
            <Section key={index} title={`${index + 1}. ${text.file}`}>
              <Text modifiers={[font({ textStyle: "caption" }), textSelection(true)]}>{text.text}</Text>
            </Section>
          ))}
        </>
      ) : null}
    </Form>
  );
}
