import type { PageState } from "../../platform/pages.ts";

export type PageFailure = NonNullable<PageState["failure"]>;

export type FailureIcon = "crashed" | "offline" | "network";

export function failureIcon(failure: PageFailure): FailureIcon {
  if (failure.kind === "crashed") return "crashed";
  return failure.reason === "offline" ? "offline" : "network";
}

export const retriesWhenOnline = (failure: PageFailure) => failure.kind === "network" && failure.reason !== "notPrivate";

export type FailureHold = { shown: PageFailure | null; sawLoad: boolean; url: string | null };

export const NO_FAILURE: FailureHold = { shown: null, sawLoad: false, url: null };

export function holdFailure(hold: FailureHold, failure: PageFailure | null, isLoading: boolean, url: string | null = null): FailureHold {
  if (failure) return hold.shown === failure && !hold.sawLoad ? hold : { shown: failure, sawLoad: false, url };
  if (!hold.shown) return hold;
  if (isLoading) return hold.sawLoad ? hold : { ...hold, sawLoad: true };
  return hold.sawLoad || url !== hold.url ? NO_FAILURE : hold;
}

export function failureWatch(show: (failure: PageFailure | null) => void, unstuck: () => void = () => {}): (failure: PageFailure | null, isLoading: boolean, url?: string | null, pageKnown?: boolean) => void {
  let hold = NO_FAILURE;
  let told: PageFailure | null | undefined;
  return (failure, isLoading, url = null, pageKnown = true) => {
    const unseen = pageKnown && hold.shown !== null && !hold.sawLoad && !failure && !isLoading;
    hold = holdFailure(hold, failure, isLoading, url);
    if (unseen && hold === NO_FAILURE) unstuck();
    if (hold.shown === told) return;
    told = hold.shown;
    show(told);
  };
}
