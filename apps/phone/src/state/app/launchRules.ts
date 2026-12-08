import type { LaunchArguments } from "../../lib/launchArguments.ts";
import { PINNED_TOAST, receivedToast, sentToast } from "../sync/syncRules.ts";
import type { ToastCard } from "../toasts/store.ts";
import { actionWords } from "../../lib/sharedWords.ts";
import { CLEARED_TOAST } from "../settings/settingsRules.ts";

export type SampleToast = ToastCard;

const SAMPLE_DEVICE = "MacBook Pro";

export function sampleToast(name: string): SampleToast | null {
  switch (name) {
    case "copied":
      return { title: actionWords.copiedLink, icon: "link" };
    case "cleared":
      return { title: CLEARED_TOAST, detail: "History, Cache, and Cookies · Last Hour", icon: "checkmark" };
    case "received":
      return { title: receivedToast(SAMPLE_DEVICE, 1), icon: "laptop" };
    case "receivedSeveral":
      return { title: receivedToast(SAMPLE_DEVICE, 3), icon: "laptop" };
    case "sent":
      return { title: sentToast(SAMPLE_DEVICE), detail: "example.com", icon: "sent" };
    case "pinned":
      return { title: PINNED_TOAST, icon: "star" };
    default:
      return null;
  }
}

export const DEMO_PRIVATE_URLS = ["https://en.wikipedia.org/wiki/Moon", "https://www.apple.com/"] as const;

export const manyTabTitle = (index: number) =>
  index % 7 === 0 ? `An exceptionally long article title that keeps going well past eighty characters to test truncation ${index}` : `Article ${index + 1}`;

const LAUNCH_SHEETS = new Set(["spaces", "archive", "settings", "history", "bookmarks", "downloads"]);

export const launchSheetClosesSearch = (args: Pick<LaunchArguments, "opensSettings" | "settingsPage" | "openSheet">): boolean => args.opensSettings || args.settingsPage !== null || (args.openSheet !== null && LAUNCH_SHEETS.has(args.openSheet));

export function whenStarted(starting: Promise<void> | null | void, ready: () => void) {
  if (starting) void starting.then(ready);
  else ready();
}
