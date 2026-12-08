import assert from "node:assert/strict";
import { test } from "node:test";
import { failureIcon, failureWatch, holdFailure, NO_FAILURE, retriesWhenOnline, type FailureHold } from "./pageFailure.ts";

test("a crashed page shows a warning, an offline one the no-wifi mark, any other failure a globe", () => {
  assert.equal(failureIcon({ kind: "crashed", reason: null, title: "This Page Stopped Working", message: "" }), "crashed");
  assert.equal(failureIcon({ kind: "network", reason: "offline", title: "You’re Offline", message: "" }), "offline");
  assert.equal(failureIcon({ kind: "network", reason: "timedOut", title: "This Webpage Couldn’t Load", message: "" }), "network");
});

test("a page that failed on the network reloads by itself once the phone comes back online, however the drop was reported", () => {
  for (const reason of ["offline", "connectionLost", "timedOut", "hostNotFound", "other"] as const) {
    assert.equal(retriesWhenOnline({ kind: "network", reason, title: "", message: "" }), true, reason);
  }
  assert.equal(retriesWhenOnline({ kind: "network", reason: "notPrivate", title: "", message: "" }), false);
  assert.equal(retriesWhenOnline({ kind: "crashed", reason: null, title: "", message: "" }), false);
});

test("a retried page keeps the failure screen up until the reload has loaded, so the WebView's own error page never shows", () => {
  const offline = { kind: "network" as const, reason: "offline" as const, title: "You’re Offline", message: "" };
  let hold: FailureHold = NO_FAILURE;
  const step = (failure: typeof offline | null, isLoading: boolean) => (hold = holdFailure(hold, failure, isLoading));
  step(null, true);
  step(offline, false);
  assert.equal(hold.shown, offline);
  step(null, false);
  assert.equal(hold.shown, offline, "the reload has cleared the failure but not started yet");
  step(null, true);
  assert.equal(hold.shown, offline, "still loading");
  step(null, false);
  assert.equal(hold.shown, null, "the reload finished and the page shows");
});

test("a reload that fails again shows the new failure, and a page that never failed shows nothing", () => {
  const offline = { kind: "network" as const, reason: "offline" as const, title: "You’re Offline", message: "" };
  const timedOut = { kind: "network" as const, reason: "timedOut" as const, title: "This Webpage Couldn’t Load", message: "" };
  let hold = holdFailure(NO_FAILURE, offline, false);
  hold = holdFailure(hold, null, true);
  hold = holdFailure(hold, timedOut, false);
  assert.deepEqual(hold, { shown: timedOut, sawLoad: false, url: null });
  hold = holdFailure(hold, timedOut, false);
  assert.equal(hold.shown, timedOut);
  assert.equal(holdFailure(NO_FAILURE, null, true), NO_FAILURE);
  assert.equal(holdFailure(NO_FAILURE, null, false), NO_FAILURE);
});

test("the failure screen is told of every reported page state, so a reload quicker than the screen draws still takes it down", () => {
  const offline = { kind: "network" as const, reason: "offline" as const, title: "You’re Offline", message: "" };
  const shown: (typeof offline | null)[] = [];
  const report = failureWatch((failure) => shown.push(failure as typeof offline | null));
  report(offline, false);
  report(offline, false);
  assert.deepEqual(shown, [offline]);
  report(null, false);
  report(null, true);
  assert.deepEqual(shown, [offline], "still loading");
  report(null, false);
  assert.deepEqual(shown, [offline, null]);
  report(null, false);
  assert.deepEqual(shown, [offline, null], "nothing more to tell once it is down");
});

test("a screen that drew a failure the page has since cleared is told so by the first report", () => {
  const shown: unknown[] = [];
  failureWatch((failure) => shown.push(failure))(null, false);
  assert.deepEqual(shown, [null]);
});

test("Back from a failed page takes the failure screen down even when the load was never reported, and a retry of the same address waits for it", () => {
  const timedOut = { kind: "network" as const, reason: "timedOut" as const, title: "This Webpage Couldn’t Load", message: "" };
  let hold = holdFailure(NO_FAILURE, timedOut, false, "https://down.example/");
  hold = holdFailure(hold, null, false, "https://down.example/");
  assert.equal(hold.shown, timedOut, "Back was pressed and nothing has loaded yet");
  hold = holdFailure(hold, null, false, "https://example.com/");
  assert.equal(hold, NO_FAILURE);
  let retry = holdFailure(NO_FAILURE, timedOut, false, "https://down.example/");
  retry = holdFailure(retry, null, false, "https://down.example/");
  assert.equal(retry.shown, timedOut);
});

test("a failure screen taken down with no load reported is counted, and one that saw its reload is not", () => {
  const timedOut = { kind: "network" as const, reason: "timedOut" as const, title: "This Webpage Couldn’t Load", message: "" };
  let unstuck = 0;
  const report = failureWatch(() => {}, () => (unstuck += 1));
  report(timedOut, false, "https://down.example/");
  report(null, false, "https://down.example/");
  report(null, false, "https://example.com/");
  assert.equal(unstuck, 1);
  report(timedOut, false, "https://down.example/");
  report(null, true, "https://down.example/");
  report(null, false, "https://down.example/");
  assert.equal(unstuck, 1);
});

test("a tab closed while its failure shows takes the screen down without counting, since nothing says whose page it was", () => {
  const timedOut = { kind: "network" as const, reason: "timedOut" as const, title: "This Webpage Couldn’t Load", message: "" };
  let unstuck = 0;
  const shown: unknown[] = [];
  const report = failureWatch((failure) => shown.push(failure), () => (unstuck += 1));
  report(timedOut, false, "https://down.example/");
  report(null, false, null, false);
  assert.deepEqual(shown, [timedOut, null]);
  assert.equal(unstuck, 0);
});
