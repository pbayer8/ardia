import type { LaunchClearOutcome } from "./exitClear.ts";

export const CLEAR_ON_EXIT_COPY = {
  title: "Clear data on exit",
  detail: "Closes all tabs and clears history, archived tabs, cookies and cached files when you leave Ardia.",
} as const;

export const LAUNCH_CLEAR_UNFINISHED = {
  title: "Website Data Not Cleared",
  detail: "Sites may still have the last session’s sign-ins. Ardia will try again when you leave.",
} as const;

export const LAUNCH_TABS_KEPT = {
  title: "Tabs Not Cleared",
  detail: "Website data was cleared, but some tabs or history from the last session may remain. Ardia will try again when you leave.",
} as const;

export const launchClearWarning = (outcome: LaunchClearOutcome) => (outcome === "cleared" || outcome === "unconfirmed" ? null : outcome === "tabsKept" ? LAUNCH_TABS_KEPT : LAUNCH_CLEAR_UNFINISHED);
