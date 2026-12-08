import type { PlayingMedia } from "../media/nowPlaying.ts";
import type { Request, RequestAnswer } from "../page/pagePrompts.ts";

export type ExitClearMoment = "leaving" | "launch";

export type LeavingSignal = "appState" | "hostHidden";

export const leavingSignal = (platform: string): LeavingSignal => (platform === "android" ? "hostHidden" : "appState");

export type ExitClearSteps = {
  enabled: () => boolean;
  sessionMarked: () => boolean;
  markSession: (marked: boolean) => void;
  markFailed?: (error: unknown) => void;
  mustWait: () => boolean | Promise<boolean>;
  clearTabsAndHistory: () => boolean;
  clearWebsiteData: (stillCurrent: () => boolean) => Promise<boolean>;
  cleared: (moment: ExitClearMoment) => void;
};

export type ClearResult = "cleared" | "unconfirmed" | "tabsKept" | "websiteDataKept";

export type ExitClear = {
  launched: () => Promise<ClearResult> | null;
  launchTimedOut: () => void;
  becameActive: () => void;
  left: () => Promise<boolean>;
  turnedOn: () => void;
  turnedOff: () => void;
};

export function exitClear(steps: ExitClearSteps): ExitClear {
  let sessions = 0;
  let launching: Promise<ClearResult> | null = null;
  let attempts = 0;
  let departing: { session: number; run: Promise<boolean> } | null = null;

  function forgetTabsAndHistory() {
    try {
      return steps.clearTabsAndHistory();
    } catch {
      return false;
    }
  }

  async function clear(moment: ExitClearMoment): Promise<ClearResult> {
    const session = sessions;
    const attempt = (attempts += 1);
    const tabsGone = forgetTabsAndHistory();
    let confirmed: boolean;
    try {
      confirmed = await steps.clearWebsiteData(() => attempt === attempts);
    } catch {
      return "websiteDataKept";
    }
    if (!tabsGone) return "tabsKept";
    if (attempt !== attempts) return confirmed ? "cleared" : "unconfirmed";
    steps.cleared(moment);
    if (!confirmed) return "unconfirmed";
    if (moment === "leaving" && session === sessions) mark(false);
    return "cleared";
  }

  async function depart(session: number): Promise<boolean> {
    const waiting = steps.mustWait();
    if (typeof waiting === "boolean" ? waiting : await waiting.catch(() => false)) return false;
    if (session !== sessions || launching || !steps.enabled()) return false;
    return (await clear("leaving")) === "cleared";
  }

  function mark(marked: boolean) {
    try {
      steps.markSession(marked);
    } catch (error) {
      steps.markFailed?.(error);
    }
  }

  const markIfUnmarked = () => {
    if (!steps.sessionMarked()) mark(true);
  };

  return {
    launched() {
      if (!steps.enabled()) return null;
      if (!steps.sessionMarked()) {
        mark(true);
        return null;
      }
      const clearing = clear("launch").finally(() => {
        if (launching === clearing) launching = null;
      });
      launching = clearing;
      return clearing;
    },
    launchTimedOut() {
      launching = null;
      attempts += 1;
    },
    becameActive() {
      sessions += 1;
      if (steps.enabled()) markIfUnmarked();
    },
    left() {
      if (!steps.enabled() || launching) return Promise.resolve(false);
      if (departing && departing.session === sessions) return departing.run.then(() => false);
      const session = sessions;
      const run = depart(session).finally(() => {
        if (departing?.run === run) departing = null;
      });
      departing = { session, run };
      return run;
    },
    turnedOn: markIfUnmarked,
    turnedOff() {
      sessions += 1;
      if (steps.sessionMarked()) mark(false);
    },
  };
}

export const LAUNCH_CLEAR_LONGEST_MS = 15_000;

export type LaunchClearOutcome = ClearResult | "timedOut";

export function settledOrLongest(clearing: Promise<ClearResult>, wait: (ms: number) => Promise<void>, timedOut: () => void = () => undefined): Promise<LaunchClearOutcome> {
  let settled = false;
  const finished = clearing.then(
    (result): LaunchClearOutcome => result,
    (): LaunchClearOutcome => "websiteDataKept",
  );
  return Promise.race([
    finished.then((outcome) => {
      settled = true;
      return outcome;
    }),
    wait(LAUNCH_CLEAR_LONGEST_MS).then((): LaunchClearOutcome => {
      if (!settled) timedOut();
      return "timedOut";
    }),
  ]);
}

export type MediaOnLeaving = Pick<PlayingMedia, "state" | "hasVideo" | "canPictureInPicture" | "inPictureInPicture"> & { fullscreen: boolean };

const floatsOnLeaving = (media: MediaOnLeaving, autoPictureInPicture: boolean) => autoPictureInPicture && media.state === "playing" && media.hasVideo && media.fullscreen && media.canPictureInPicture;

export const PICTURE_IN_PICTURE_ASK_LONGEST_MS = 1_000;

export function pictureInPictureHoldsClear(
  media: readonly MediaOnLeaving[],
  autoPictureInPicture: boolean,
  askNative: (autoPictureInPicture: boolean) => Promise<boolean | null>,
  wait: (ms: number) => Promise<void>,
): boolean | Promise<boolean> {
  if (!media.length) return false;
  return Promise.race([
    askNative(autoPictureInPicture).then(
      (shown) => shown ?? media.some((item) => item.inPictureInPicture || floatsOnLeaving(item, autoPictureInPicture)),
      () => false,
    ),
    wait(PICTURE_IN_PICTURE_ASK_LONGEST_MS).then(() => false),
  ]);
}

const PICKER_ANSWERS: ReadonlySet<RequestAnswer["type"]> = new Set(["pickFiles", "takePhoto", "recordVideo"]);

export const answerLeavesForPage = (request: Pick<Request, "kind">, answer: Pick<RequestAnswer, "type">) =>
  PICKER_ANSWERS.has(answer.type) || (request.kind === "permission" && answer.type === "accept");

export type PageTrips = {
  during: <T>(request: Pick<Request, "kind">, answer: Pick<RequestAnswer, "type">, send: () => Promise<T>) => Promise<T>;
  away: () => boolean;
};

export function pageTrips(): PageTrips {
  let out = 0;
  return {
    async during(request, answer, send) {
      if (!answerLeavesForPage(request, answer)) return send();
      out += 1;
      try {
        return await send();
      } finally {
        out -= 1;
      }
    },
    away: () => out > 0,
  };
}
