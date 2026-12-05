import type { Counted } from "../../lib/telemetrySchema.ts";
import type { TrayRow } from "./omnibox.ts";

export type PasteOffer = "link" | "text";

export const PASTE_ROW_KEY = "paste";

export function withPasteRow(rows: TrayRow[], typed: string, offer: PasteOffer | null): TrayRow[] {
  if (typed.trim() || !offer) return rows;
  const detail = offer === "link" ? "Link You Copied" : "Text You Copied";
  return [{ key: PASTE_ROW_KEY, kind: "paste", title: "Paste and Go", detail, url: "", offer }, ...rows];
}

export type PasteTap = { go: string | null; count: Counted };

export function pasteTap(pasted: string | null | undefined, opensAddress: (text: string) => boolean): PasteTap {
  const text = pasted?.trim() ?? "";
  if (!text) return { go: null, count: "paste_and_go_unread" };
  return { go: text, count: opensAddress(text) ? "paste_and_go_links" : "paste_and_go_texts" };
}

export function canCompleteCurrentTabPaste(
  startedTab: { id: string; isPrivate: boolean } | null | undefined,
  currentTab: { id: string; isPrivate: boolean } | null | undefined,
  startedIncognito: boolean,
  currentIncognito: boolean,
): boolean {
  const startedPrivate = startedIncognito || Boolean(startedTab?.isPrivate);
  if (startedPrivate && !currentIncognito) return false;
  if (startedTab && !currentTab) return false;
  if (startedPrivate && currentTab && !currentTab.isPrivate) return false;
  return true;
}
