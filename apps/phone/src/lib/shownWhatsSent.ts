import { notOfferedOn } from "./telemetrySchema.ts";
import { PHONE_SHARING_COPY, PHONE_WHATS_SENT, type SentItem } from "./telemetryCopy.ts";

const SYNC_ONLY_PHRASES = ["pages you pinned to your Mac, ", "tabs you sent to another device, "];

const APPEARANCE_WITHOUT_SYNC = "With each launch, the Appearance you chose: Glass or Classic, and Light, Dark or System";

const COLOR_WITHOUT_SYNC = "With each launch, whether your color is one of Ardia’s colors or a custom theme. Never which colors";

const SYNC_ONLY_FIELDS = ["passwords_mirrored_bucket", "autofill_fills_suggestion"];

const shownOn = (os: string, item: SentItem) => (item.os === undefined || item.os === (os === "ios" ? "ios" : "android")) && !notOfferedOn(os).some((field) => item.fields.includes(field));

function shownItem(item: SentItem, offersSync: boolean, platform: string): SentItem {
  let text = item.text;
  if (platform === "android" && item.fields.includes("browse_for_me_opened")) text = text.replace("(Apple Intelligence on iPhone, Gemini Nano on Android)", "(Gemini Nano on Android)");
  if (platform === "android" && item.fields.includes("talk_to_me_answers_read")) text = text.replace(", and on iPhone how often it couldn’t play through the speaker or earpiece", "");
  if (offersSync) return text === item.text ? item : { ...item, text };
  if (item.fields.includes("interface_style")) return { ...item, text: APPEARANCE_WITHOUT_SYNC };
  if (item.fields.includes("color_choice")) return { ...item, text: COLOR_WITHOUT_SYNC };
  return { ...item, text: SYNC_ONLY_PHRASES.reduce((text, phrase) => text.replace(phrase, ""), text) };
}

export function shownWhatsSent(os: string, offersSync: boolean): { title: string; items: SentItem[] }[] {
  return PHONE_WHATS_SENT.map((section) => ({
    title: section.title,
    items: section.items.filter((item) => shownOn(os, item) && (offersSync || !SYNC_ONLY_FIELDS.some((field) => item.fields.includes(field)))).map((item) => shownItem(item, offersSync, os)),
  }));
}

export const shownSharingFootnote = (offersSync: boolean) => (offersSync ? PHONE_SHARING_COPY.footnote : PHONE_SHARING_COPY.footnote.replace(" This setting doesn’t sync.", ""));
