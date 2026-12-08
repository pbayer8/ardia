import assert from "node:assert/strict";
import { test } from "node:test";
import type { Request, RequestAnswer } from "../page/pagePrompts.ts";
import { launchClearWarning, LAUNCH_CLEAR_UNFINISHED, LAUNCH_TABS_KEPT } from "./copy.ts";
import { answerLeavesForPage, exitClear, LAUNCH_CLEAR_LONGEST_MS, leavingSignal, pageTrips, PICTURE_IN_PICTURE_ASK_LONGEST_MS, pictureInPictureHoldsClear, settledOrLongest, type ClearResult, type ExitClearMoment, type MediaOnLeaving } from "./exitClear.ts";

type Phone = {
  enabled: boolean;
  marked: boolean;
  waits: boolean;
  tabsAndHistory: boolean;
  websiteData: boolean;
  websiteFails: boolean;
  cleared: ExitClearMoment[];
  calls: string[];
  finishWebsite: (() => void) | null;
  holdsWebsite: boolean;
  tabWritesFail: boolean;
  unconfirmed: boolean;
};

function phone(start: Partial<Phone> = {}) {
  const state: Phone = { enabled: true, marked: false, waits: false, tabsAndHistory: true, websiteData: true, websiteFails: false, cleared: [], calls: [], finishWebsite: null, holdsWebsite: false, tabWritesFail: false, unconfirmed: false, ...start };
  const clear = exitClear({
    enabled: () => state.enabled,
    sessionMarked: () => state.marked,
    markSession: (marked) => {
      state.calls.push(`mark ${marked}`);
      state.marked = marked;
    },
    mustWait: () => state.waits,
    clearTabsAndHistory: () => {
      state.calls.push("tabsAndHistory");
      state.tabsAndHistory = false;
      return !state.tabWritesFail;
    },
    clearWebsiteData: () => {
      state.calls.push("websiteData");
      if (state.websiteFails) return Promise.reject(new Error("store unavailable"));
      if (state.holdsWebsite)
        return new Promise<boolean>((resolve) => {
          const before = state.finishWebsite;
          state.finishWebsite = () => {
            before?.();
            state.websiteData = false;
            resolve(!state.unconfirmed);
          };
        });
      state.websiteData = false;
      return Promise.resolve(!state.unconfirmed);
    },
    cleared: (moment) => void state.cleared.push(moment),
  });
  return { state, clear };
}

test("with the setting off nothing is cleared or marked on launch, return or leaving", async () => {
  const { state, clear } = phone({ enabled: false, marked: true });
  assert.equal(clear.launched(), null);
  clear.becameActive();
  assert.equal(await clear.left(), false);
  assert.deepEqual(state.calls, []);
  assert.equal(state.tabsAndHistory, true);
  assert.equal(state.websiteData, true);
});

test("leaving clears tabs and history before website data, counts it and unmarks the session", async () => {
  const { state, clear } = phone({ marked: true });
  assert.equal(await clear.left(), true);
  assert.deepEqual(state.calls, ["tabsAndHistory", "websiteData", "mark false"]);
  assert.equal(state.tabsAndHistory, false);
  assert.equal(state.websiteData, false);
  assert.deepEqual(state.cleared, ["leaving"]);
  assert.equal(state.marked, false);
});

test("a launch after a session that never cleared clears everything and keeps the new session marked", async () => {
  const { state, clear } = phone({ marked: true });
  assert.equal(await clear.launched(), "cleared");
  assert.deepEqual(state.cleared, ["launch"]);
  assert.equal(state.tabsAndHistory, false);
  assert.equal(state.websiteData, false);
  assert.equal(state.marked, true);
});

test("a launch after a session that cleared on leaving clears nothing and marks the new session", async () => {
  const { state, clear } = phone({ marked: false });
  assert.equal(clear.launched(), null);
  assert.deepEqual(state.calls, ["mark true"]);
  assert.equal(state.tabsAndHistory, true);
  assert.equal(state.marked, true);
});

test("the app killed in the background after leaving without finishing is cleared on the next launch", async () => {
  const first = phone({ marked: false });
  first.clear.launched();
  first.state.websiteFails = true;
  assert.equal(await first.clear.left(), false);
  assert.equal(first.state.marked, true);
  assert.deepEqual(first.state.cleared, []);
  const next = phone({ marked: first.state.marked });
  assert.equal(await next.clear.launched(), "cleared");
  assert.deepEqual(next.state.cleared, ["launch"]);
  assert.equal(next.state.websiteData, false);
});

test("coming back marks the session again, so a crash while in front still clears on the next launch", async () => {
  const { state, clear } = phone({ marked: true });
  await clear.left();
  assert.equal(state.marked, false);
  clear.becameActive();
  assert.equal(state.marked, true);
  const relaunched = phone({ marked: state.marked });
  assert.equal(await relaunched.clear.launched(), "cleared");
});

test("a return before website data finishes clearing keeps the new session marked", async () => {
  const { state, clear } = phone({ marked: true, holdsWebsite: true });
  const leaving = clear.left();
  clear.becameActive();
  state.finishWebsite?.();
  assert.equal(await leaving, true);
  assert.equal(state.marked, true);
});

test("leaving while a page waits for a picker or media keeps playing clears nothing and keeps the session marked", async () => {
  const { state, clear } = phone({ marked: true, waits: true });
  assert.equal(await clear.left(), false);
  assert.deepEqual(state.calls, []);
  assert.equal(state.marked, true);
});

test("turning the setting on marks the session and turning it off unmarks it", () => {
  const { state, clear } = phone({ marked: false });
  clear.turnedOn();
  assert.equal(state.marked, true);
  clear.turnedOn();
  assert.deepEqual(state.calls, ["mark true"]);
  clear.turnedOff();
  assert.equal(state.marked, false);
});

const playing = (extra: Partial<MediaOnLeaving> = {}): MediaOnLeaving => ({ state: "playing", hasVideo: true, canPictureInPicture: true, inPictureInPicture: false, fullscreen: false, ...extra });



test("only a picker, photo, video or an allowed site permission sends Ardia away for the page", () => {
  const chooser: Pick<Request, "kind"> = { kind: "fileChooser" };
  for (const type of ["pickFiles", "takePhoto", "recordVideo"] as const satisfies readonly RequestAnswer["type"][]) assert.equal(answerLeavesForPage(chooser, { type }), true);
  for (const type of ["dismiss", "files"] as const satisfies readonly RequestAnswer["type"][]) assert.equal(answerLeavesForPage(chooser, { type }), false);
  assert.equal(answerLeavesForPage({ kind: "permission" }, { type: "accept" }), true);
  assert.equal(answerLeavesForPage({ kind: "permission" }, { type: "dismiss" }), false);
  for (const kind of ["alert", "confirm", "prompt", "openExternal", "httpAuthentication"] as const satisfies readonly Request["kind"][]) assert.equal(answerLeavesForPage({ kind }, { type: "accept" }), false);
});

test("iPhone clears when the app goes to the background, Android only once its activity stops, not on a pause for a system sheet", () => {
  assert.equal(leavingSignal("ios"), "appState");
  assert.equal(leavingSignal("android"), "hostHidden");
});

test("a failed tab write keeps the session marked, so the next launch clears the tabs that survived", async () => {
  const { state, clear } = phone({ marked: true, tabWritesFail: true });
  assert.equal(await clear.left(), false);
  assert.equal(state.marked, true);
  assert.deepEqual(state.cleared, []);
  const relaunched = phone({ marked: state.marked });
  assert.equal(await relaunched.clear.launched(), "cleared");
});

test("a failed tab write at launch reports the launch clear as not done", async () => {
  const { state, clear } = phone({ marked: true, tabWritesFail: true });
  assert.equal(await clear.launched(), "tabsKept");
  assert.equal(state.marked, true);
});

test("a failed tab write still clears website data, at launch and on leaving, before reporting the clear as not done", async () => {
  for (const moment of ["launch", "leaving"] as const) {
    const { state, clear } = phone({ marked: true, tabWritesFail: true });
    assert.equal(moment === "launch" ? await clear.launched() : await clear.left(), moment === "launch" ? "tabsKept" : false);
    assert.deepEqual(state.calls, ["tabsAndHistory", "websiteData"]);
    assert.equal(state.websiteData, false);
    assert.equal(state.marked, true);
  }
});

test("a tab clear that throws still clears website data and keeps the session marked", async () => {
  const state = { marked: true, websiteData: true, cleared: [] as ExitClearMoment[] };
  const throwing = exitClear({
    enabled: () => true,
    sessionMarked: () => state.marked,
    markSession: (marked) => void (state.marked = marked),
    mustWait: () => false,
    clearTabsAndHistory: () => {
      throw new Error("database locked");
    },
    clearWebsiteData: async () => {
      state.websiteData = false;
      return true;
    },
    cleared: (moment) => void state.cleared.push(moment),
  });
  assert.equal(await throwing.left(), false);
  assert.equal(state.websiteData, false);
  assert.equal(state.marked, true);
  assert.deepEqual(state.cleared, []);
});

test("leaving while the launch clear runs starts no second clear and can't remove the mark for a session that came back", async () => {
  const { state, clear } = phone({ marked: true, holdsWebsite: true });
  const launching = clear.launched()!;
  const leaving = clear.left();
  assert.deepEqual(state.calls.filter((call) => call === "tabsAndHistory"), ["tabsAndHistory"]);
  clear.becameActive();
  state.finishWebsite?.();
  assert.equal(await leaving, false);
  assert.equal(await launching, "cleared");
  assert.equal(state.marked, true);
  state.holdsWebsite = false;
  assert.equal(await clear.left(), true);
  assert.equal(state.marked, false);
});

test("the launch clear is handed back as a promise only when there is something to clear", () => {
  assert.equal(phone({ marked: false }).clear.launched(), null);
  assert.equal(phone({ enabled: false, marked: true }).clear.launched(), null);
  assert.ok(phone({ marked: true }).clear.launched() instanceof Promise);
});

test("startup waits for website data to finish clearing before going on", async () => {
  const { state, clear } = phone({ marked: true, holdsWebsite: true });
  const clearing = clear.launched()!;
  let longest: (() => void) | null = null;
  const waited: number[] = [];
  let went = false;
  const going = settledOrLongest(clearing, (ms) => {
    waited.push(ms);
    return new Promise<void>((resolve) => (longest = resolve));
  }).then(() => (went = true));
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(went, false);
  state.finishWebsite?.();
  assert.equal(await settledOrLongest(Promise.resolve("cleared"), () => new Promise<void>(() => undefined)), "cleared");
  await going;
  assert.equal(went, true);
  assert.equal(state.websiteData, false);
  assert.deepEqual(waited, [LAUNCH_CLEAR_LONGEST_MS]);
  assert.ok(longest);
});

test("startup goes on after a failed launch clear, and after the longest wait when the clear never answers, and says which", async () => {
  const never = () => new Promise<void>(() => undefined);
  assert.equal(await settledOrLongest(Promise.reject(new Error("store unavailable")), never), "websiteDataKept");
  assert.equal(await settledOrLongest(Promise.resolve("websiteDataKept"), never), "websiteDataKept");
  assert.equal(await settledOrLongest(Promise.resolve("tabsKept"), never), "tabsKept");
  let outcome: string | null = null;
  let longest: () => void = () => undefined;
  const going = settledOrLongest(new Promise<ClearResult>(() => undefined), () => new Promise<void>((resolve) => (longest = resolve))).then((settled) => (outcome = settled));
  await Promise.resolve();
  assert.equal(outcome, null);
  longest();
  await going;
  assert.equal(outcome, "timedOut");
});

test("a launch clear that failed or ran out of time warns that sign-ins may remain, and one that finished says nothing", () => {
  assert.equal(launchClearWarning("cleared"), null);
  assert.deepEqual(launchClearWarning("websiteDataKept"), LAUNCH_CLEAR_UNFINISHED);
  assert.deepEqual(launchClearWarning("timedOut"), LAUNCH_CLEAR_UNFINISHED);
});


test("a page trip holds off the clear only while the native request is out", async () => {
  const trips = pageTrips();
  let finish: (picked: boolean) => void = () => undefined;
  const picking = trips.during({ kind: "fileChooser" }, { type: "pickFiles" }, () => new Promise<boolean>((resolve) => (finish = resolve)));
  assert.equal(trips.away(), true);
  finish(true);
  assert.equal(await picking, true);
  assert.equal(trips.away(), false);
});

test("a permission already granted or a picker that never opened leaves nothing holding off the next real exit", async () => {
  const trips = pageTrips();
  assert.equal(await trips.during({ kind: "permission" }, { type: "accept" }, async () => true), true);
  assert.equal(trips.away(), false);
  await assert.rejects(trips.during({ kind: "fileChooser" }, { type: "takePhoto" }, async () => {
    throw new Error("no camera app");
  }));
  assert.equal(trips.away(), false);
});

test("answers that never leave Ardia are sent without marking a trip, and overlapping trips all count", async () => {
  const trips = pageTrips();
  const sent = await trips.during({ kind: "alert" }, { type: "accept" }, async () => {
    assert.equal(trips.away(), false);
    return "sent";
  });
  assert.equal(sent, "sent");
  let first: () => void = () => undefined;
  let second: () => void = () => undefined;
  const a = trips.during({ kind: "fileChooser" }, { type: "pickFiles" }, () => new Promise<void>((resolve) => (first = resolve)));
  const b = trips.during({ kind: "permission" }, { type: "accept" }, () => new Promise<void>((resolve) => (second = resolve)));
  first();
  await a;
  assert.equal(trips.away(), true);
  second();
  await b;
  assert.equal(trips.away(), false);
});

test("a launch clear that only failed to remove tabs warns about the tabs, not about website data", async () => {
  const { state, clear } = phone({ marked: true, tabWritesFail: true });
  const outcome = await settledOrLongest(clear.launched()!, () => new Promise<void>(() => undefined));
  assert.equal(outcome, "tabsKept");
  assert.equal(state.websiteData, false);
  assert.deepEqual(launchClearWarning(outcome), LAUNCH_TABS_KEPT);
  assert.notDeepEqual(LAUNCH_TABS_KEPT.title, LAUNCH_CLEAR_UNFINISHED.title);
});

test("a timed-out launch clear lets the next exit clear again, and the hung clear can't touch the newer session when it ends", async () => {
  const { state, clear } = phone({ marked: true, holdsWebsite: true });
  const hung = clear.launched()!;
  let longest: () => void = () => undefined;
  let timedOut = 0;
  const going = settledOrLongest(hung, () => new Promise<void>((resolve) => (longest = resolve)), () => {
    timedOut += 1;
    clear.launchTimedOut();
  });
  assert.equal(await clear.left(), false);
  longest();
  assert.equal(await going, "timedOut");
  assert.equal(timedOut, 1);
  const finishHung = state.finishWebsite!;
  state.finishWebsite = null;
  state.holdsWebsite = false;
  assert.equal(await clear.left(), true);
  assert.equal(state.marked, false);
  assert.deepEqual(state.cleared, ["leaving"]);
  clear.becameActive();
  assert.equal(state.marked, true);
  finishHung();
  assert.equal(await hung, "cleared");
  assert.equal(state.marked, true);
  assert.deepEqual(state.cleared, ["leaving"]);
});

test("the timeout hook is not called when the launch clear finishes first", async () => {
  let timedOut = 0;
  let longest: () => void = () => undefined;
  const outcome = await settledOrLongest(Promise.resolve("cleared"), () => new Promise<void>((resolve) => (longest = resolve)), () => (timedOut += 1));
  longest();
  await Promise.resolve();
  assert.equal(outcome, "cleared");
  assert.equal(timedOut, 0);
});


test("a timed-out launch clear that ends before the next exit records nothing", async () => {
  const { state, clear } = phone({ marked: true, holdsWebsite: true });
  const hung = clear.launched()!;
  let longest: () => void = () => undefined;
  const going = settledOrLongest(hung, () => new Promise<void>((resolve) => (longest = resolve)), clear.launchTimedOut);
  longest();
  assert.equal(await going, "timedOut");
  state.finishWebsite?.();
  assert.equal(await hung, "cleared");
  assert.deepEqual(state.cleared, []);
  assert.equal(state.marked, true);
});

const reportsAreNative = () => Promise.resolve(null);
const nativeSays = (shown: boolean) => () => Promise.resolve(shown);
const neverAnswers = () => new Promise<never>(() => undefined);
const neverEnds = () => new Promise<void>(() => undefined);

test("only Picture in Picture holds off the clear: a window already open, or a full-screen video that will float", async () => {
  assert.equal(await pictureInPictureHoldsClear([], true, reportsAreNative, neverEnds), false);
  assert.equal(await pictureInPictureHoldsClear([playing({ inPictureInPicture: true })], false, reportsAreNative, neverEnds), true);
  assert.equal(await pictureInPictureHoldsClear([playing({ fullscreen: true })], true, reportsAreNative, neverEnds), true);
  assert.equal(await pictureInPictureHoldsClear([playing({ fullscreen: true })], false, reportsAreNative, neverEnds), false);
  assert.equal(await pictureInPictureHoldsClear([playing({ fullscreen: true, canPictureInPicture: false })], true, reportsAreNative, neverEnds), false);
  assert.equal(await pictureInPictureHoldsClear([playing({ fullscreen: true, hasVideo: false })], true, reportsAreNative, neverEnds), false);
  assert.equal(await pictureInPictureHoldsClear([playing({ fullscreen: true, state: "paused" })], true, reportsAreNative, neverEnds), false);
});

test("a page playing audio or inline video never holds off the clear, so a silent looping track can't keep a session", async () => {
  const silentLoop = playing({ hasVideo: false, canPictureInPicture: false });
  for (const autoPictureInPicture of [false, true]) {
    assert.equal(await pictureInPictureHoldsClear([silentLoop], autoPictureInPicture, reportsAreNative, neverEnds), false);
    assert.equal(await pictureInPictureHoldsClear([playing()], autoPictureInPicture, reportsAreNative, neverEnds), false);
    assert.equal(await pictureInPictureHoldsClear([silentLoop, playing()], autoPictureInPicture, reportsAreNative, neverEnds), false);
  }
});

test("an open Picture in Picture window holds off the clear even while paused, on Android's native report and on iPhone once WebKit confirms it", async () => {
  const paused = playing({ state: "paused", inPictureInPicture: true });
  for (const autoPictureInPicture of [false, true]) {
    assert.equal(await pictureInPictureHoldsClear([paused], autoPictureInPicture, reportsAreNative, neverEnds), true);
    assert.equal(await pictureInPictureHoldsClear([paused], autoPictureInPicture, nativeSays(true), neverEnds), true);
  }
});

test("on iPhone a Picture in Picture window the page only claims can't hold off the clear", async () => {
  const claimed = playing({ hasVideo: false, canPictureInPicture: false, inPictureInPicture: true });
  assert.equal(await pictureInPictureHoldsClear([claimed], true, nativeSays(false), neverEnds), false);
  assert.equal(await pictureInPictureHoldsClear([claimed], true, () => Promise.reject(new Error("page gone")), neverEnds), false);
  const waited: number[] = [];
  assert.equal(await pictureInPictureHoldsClear([claimed], true, neverAnswers, async (ms) => void waited.push(ms)), false);
  assert.deepEqual(waited, [PICTURE_IN_PICTURE_ASK_LONGEST_MS]);
});

test("leaving waits for the native Picture in Picture answer, and clears only when nothing is really floating", async () => {
  let answer: (holds: boolean) => void = () => undefined;
  const state = { marked: true, tabsAndHistory: true, websiteData: true, cleared: [] as ExitClearMoment[] };
  const waits = new Promise<boolean>((resolve) => (answer = resolve));
  const held = exitClear({
    enabled: () => true,
    sessionMarked: () => state.marked,
    markSession: (marked) => void (state.marked = marked),
    mustWait: () => waits,
    clearTabsAndHistory: () => {
      state.tabsAndHistory = false;
      return true;
    },
    clearWebsiteData: async () => {
      state.websiteData = false;
      return true;
    },
    cleared: (moment) => void state.cleared.push(moment),
  });
  const leaving = held.left();
  assert.equal(state.tabsAndHistory, true);
  answer(false);
  assert.equal(await leaving, true);
  assert.equal(state.tabsAndHistory, false);
  assert.equal(state.marked, false);
});

test("a return while leaving waits for the native answer clears nothing and keeps the mark", async () => {
  let answer: (holds: boolean) => void = () => undefined;
  const state = { marked: true, tabsAndHistory: true };
  const held = exitClear({
    enabled: () => true,
    sessionMarked: () => state.marked,
    markSession: (marked) => void (state.marked = marked),
    mustWait: () => new Promise<boolean>((resolve) => (answer = resolve)),
    clearTabsAndHistory: () => {
      state.tabsAndHistory = false;
      return true;
    },
    clearWebsiteData: async () => true,
    cleared: () => undefined,
  });
  const leaving = held.left();
  held.becameActive();
  answer(false);
  assert.equal(await leaving, false);
  assert.equal(state.tabsAndHistory, true);
  assert.equal(state.marked, true);
});

test("two overlapping departures from the same session clear once", async () => {
  const waiting: ((holds: boolean) => void)[] = [];
  const answer = (holds: boolean) => waiting.splice(0).forEach((resolve) => resolve(holds));
  const state = { marked: true, clears: 0 };
  const held = exitClear({
    enabled: () => true,
    sessionMarked: () => state.marked,
    markSession: (marked) => void (state.marked = marked),
    mustWait: () => new Promise<boolean>((resolve) => void waiting.push(resolve)),
    clearTabsAndHistory: () => {
      state.clears += 1;
      return true;
    },
    clearWebsiteData: async () => true,
    cleared: () => undefined,
  });
  const first = held.left();
  const second = held.left();
  answer(false);
  assert.equal(await first, true);
  assert.equal(await second, false);
  assert.equal(state.clears, 1);
  held.becameActive();
  const after = held.left();
  answer(false);
  assert.equal(await after, true);
  assert.equal(state.clears, 2);
});

test("turning the setting off while leaving waits for the native answer clears nothing", async () => {
  let answer: (holds: boolean) => void = () => undefined;
  const state = { enabled: true, marked: true, clears: 0 };
  const held = exitClear({
    enabled: () => state.enabled,
    sessionMarked: () => state.marked,
    markSession: (marked) => void (state.marked = marked),
    mustWait: () => new Promise<boolean>((resolve) => (answer = resolve)),
    clearTabsAndHistory: () => {
      state.clears += 1;
      return true;
    },
    clearWebsiteData: async () => true,
    cleared: () => undefined,
  });
  const leaving = held.left();
  state.enabled = false;
  held.turnedOff();
  answer(false);
  assert.equal(await leaving, false);
  assert.equal(state.clears, 0);
  assert.equal(state.marked, false);
});

test("website storage deleted without a completion signal keeps the mark, so the next launch clears again", async () => {
  const { state, clear } = phone({ marked: true, unconfirmed: true });
  assert.equal(await clear.left(), false);
  assert.equal(state.websiteData, false);
  assert.equal(state.tabsAndHistory, false);
  assert.equal(state.marked, true);
  assert.deepEqual(state.cleared, ["leaving"]);
  const relaunched = phone({ marked: state.marked, unconfirmed: true });
  assert.equal(await relaunched.clear.launched(), "unconfirmed");
  assert.equal(relaunched.state.marked, true);
  assert.equal(launchClearWarning("unconfirmed"), null);
});

test("a paused Picture in Picture video beside a playing frame of the same page is still found natively", async () => {
  const shelfShowsThePlayingFrame = [playing({ inPictureInPicture: false })];
  assert.equal(await pictureInPictureHoldsClear(shelfShowsThePlayingFrame, false, nativeSays(true), neverEnds), true);
  assert.equal(await pictureInPictureHoldsClear(shelfShowsThePlayingFrame, false, nativeSays(false), neverEnds), false);
  assert.equal(await pictureInPictureHoldsClear(shelfShowsThePlayingFrame, false, reportsAreNative, neverEnds), false);
});

test("a marker write that throws never stops startup, leaves the marker unset and is reported", () => {
  const failures: unknown[] = [];
  const state = { marked: false };
  const failing = exitClear({
    enabled: () => true,
    sessionMarked: () => state.marked,
    markSession: () => {
      throw new Error("database is locked");
    },
    markFailed: (error) => void failures.push(error),
    mustWait: () => false,
    clearTabsAndHistory: () => true,
    clearWebsiteData: async () => true,
    cleared: () => undefined,
  });
  assert.doesNotThrow(() => failing.launched());
  assert.equal(failing.launched(), null);
  assert.doesNotThrow(() => failing.becameActive());
  assert.doesNotThrow(() => failing.turnedOn());
  assert.equal(state.marked, false);
  assert.equal(failures.length, 4);
  assert.ok(failures.every((error) => error instanceof Error && error.message === "database is locked"));
});

test("a launch clear that timed out before website data deletion starts never deletes it", async () => {
  let verdictsForgotten: () => void = () => undefined;
  const deleted: string[] = [];
  const state = { marked: true };
  const slow = exitClear({
    enabled: () => true,
    sessionMarked: () => state.marked,
    markSession: (marked) => void (state.marked = marked),
    mustWait: () => false,
    clearTabsAndHistory: () => true,
    clearWebsiteData: async (stillCurrent) => {
      await new Promise<void>((resolve) => (verdictsForgotten = resolve));
      if (!stillCurrent()) return false;
      deleted.push("website data");
      return true;
    },
    cleared: () => undefined,
  });
  const hung = slow.launched()!;
  slow.launchTimedOut();
  verdictsForgotten();
  await hung;
  assert.equal(deleted.length, 0);
  assert.equal(state.marked, true);
  const current = exitClear({
    enabled: () => true,
    sessionMarked: () => true,
    markSession: () => undefined,
    mustWait: () => false,
    clearTabsAndHistory: () => true,
    clearWebsiteData: async (stillCurrent) => {
      if (stillCurrent()) deleted.push("website data");
      return true;
    },
    cleared: () => undefined,
  });
  assert.equal(await current.launched(), "cleared");
  assert.deepEqual(deleted, ["website data"]);
});

test("on iPhone a page that fakes full-screen playback can't hold off the clear; only a native yes or Android's native report can", async () => {
  const faked = playing({ fullscreen: true });
  assert.equal(await pictureInPictureHoldsClear([faked], true, nativeSays(false), neverEnds), false);
  assert.equal(await pictureInPictureHoldsClear([faked], true, nativeSays(true), neverEnds), true);
  assert.equal(await pictureInPictureHoldsClear([faked], true, reportsAreNative, neverEnds), true);
  const asked: boolean[] = [];
  for (const autoPictureInPicture of [true, false]) {
    await pictureInPictureHoldsClear([faked], autoPictureInPicture, async (automatic) => {
      asked.push(automatic);
      return false;
    }, neverEnds);
  }
  assert.deepEqual(asked, [true, false]);
});
