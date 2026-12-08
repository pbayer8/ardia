import assert from "node:assert/strict";
import { mock, test } from "node:test";
import { dismissToast, holdToast, showToast, TOAST_ACTION_DURATION_MS, TOAST_DURATION_MS, TOAST_RELEASE_MS, toastDuration, updateToast, useToasts } from "./store.ts";

test("the same message shown again keeps the toast and only extends its time, as Compose's ToastCenter does", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    showToast("Copied Link", "link", 2400);
    const first = useToasts.getState().toast!.id;
    mock.timers.tick(2000);
    showToast("Copied Link", "link", 2400);
    assert.equal(useToasts.getState().toast!.id, first, "no new toast, so no new entrance");
    mock.timers.tick(2000);
    assert.equal(useToasts.getState().toast?.id, first);
    mock.timers.tick(500);
    assert.equal(useToasts.getState().toast, null);
    showToast("Sent to Mac", "sent", 2400);
    const second = useToasts.getState().toast!.id;
    showToast("Pinned to Your Mac", "star", 2400);
    assert.notEqual(useToasts.getState().toast!.id, second);
  } finally {
    dismissToast();
    mock.timers.reset();
  }
});

test("a finger on the toast holds it, and letting go gives it 1.2 s more", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    showToast("Tab from MacBook Pro", "laptop", 2400);
    holdToast(true);
    mock.timers.tick(10_000);
    assert.ok(useToasts.getState().toast);
    holdToast(false);
    mock.timers.tick(TOAST_RELEASE_MS - 1);
    assert.ok(useToasts.getState().toast);
    mock.timers.tick(1);
    assert.equal(useToasts.getState().toast, null);
  } finally {
    dismissToast();
    mock.timers.reset();
  }
});

test("an old single-string toast becomes a card whose title is the message, on a neutral icon tile, with no detail", () => {
  try {
    showToast("Copied Link", "link");
    const toast = useToasts.getState().toast!;
    assert.equal(toast.title, "Copied Link");
    assert.equal(toast.message, "Copied Link");
    assert.equal(toast.detail, null);
    assert.deepEqual(toast.tile, { kind: "icon", icon: "link" });
    assert.equal(toast.durationMs, TOAST_DURATION_MS);
    assert.equal(toast.titleLines, 3);
  } finally {
    dismissToast();
  }
});

test("a card stays 2.4 s plain and about 5 s once it has an action, even when a caller asked for less", () => {
  assert.equal(toastDuration(undefined, null), 2400);
  assert.equal(toastDuration(undefined, { label: "Open", run: () => undefined }), TOAST_ACTION_DURATION_MS);
  assert.equal(toastDuration(3200, { label: "Open", run: () => undefined }), TOAST_ACTION_DURATION_MS);
  assert.equal(toastDuration(3200, null), 3200);
});

test("a later card with the same key updates the visible one in place: same id, so no exit or entrance, new text, a fresh clock", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    showToast({ key: "send:7", title: "Couldn’t send to MacBook Pro", detail: "Check your connection and try again.", tile: { kind: "icon", icon: "warning" }, titleLines: 2, action: { label: "Retry", run: () => undefined } });
    const first = useToasts.getState().toast!;
    assert.equal(first.titleLines, 2);
    mock.timers.tick(4000);
    showToast({ key: "send:7", title: "Sent to MacBook Pro", detail: "example.com", icon: "sent", action: { label: "Open", run: () => undefined } });
    const done = useToasts.getState().toast!;
    assert.equal(done.id, first.id);
    assert.equal(done.detail, "example.com");
    assert.equal(done.titleLines, 3);
    assert.equal(done.key, "send:7");
    mock.timers.tick(TOAST_ACTION_DURATION_MS - 1);
    assert.ok(useToasts.getState().toast);
    mock.timers.tick(1);
    assert.equal(useToasts.getState().toast, null);
  } finally {
    dismissToast();
    mock.timers.reset();
  }
});

test("a card is spoken as its title and detail unless it names its own spoken words", () => {
  try {
    showToast({ title: "Cleared Browsing Data", detail: "History · Last Hour" });
    assert.equal(useToasts.getState().toast!.spoken, "Cleared Browsing Data, History · Last Hour");
    showToast({ title: "3 Tabs from MacBook Pro", detail: "example.com, ardia.dev", spoken: "3 Tabs from MacBook Pro" });
    assert.equal(useToasts.getState().toast!.spoken, "3 Tabs from MacBook Pro");
  } finally {
    dismissToast();
  }
});

test("updateToast updates matching or timed-out toasts with new stage, and never clobbers newer or dismissed toasts", () => {
  mock.timers.enable({ apis: ["setTimeout"] });
  try {
    const sendingId = showToast({ key: "send-tab:1", stage: "sending", title: "Sending to Mac…", icon: "sent" });
    assert.equal(updateToast(sendingId, { key: "send-tab:1", stage: "sent", title: "Sent to Mac", icon: "sent" }), true);
    assert.equal(useToasts.getState().toast?.id, sendingId);
    assert.equal(useToasts.getState().toast?.stage, "sent");
    assert.equal(useToasts.getState().toast?.title, "Sent to Mac");

    const slowId = showToast({ key: "send-tab:2", stage: "sending", title: "Sending to Mac…", icon: "sent" });
    mock.timers.tick(TOAST_DURATION_MS + 100);
    assert.equal(useToasts.getState().toast, null);
    assert.equal(updateToast(slowId, { key: "send-tab:2", stage: "queued", title: "Queued for Mac", icon: "sent" }), true);
    assert.equal(useToasts.getState().toast?.id, slowId);
    assert.equal(useToasts.getState().toast?.stage, "queued");
    assert.equal(useToasts.getState().toast?.title, "Queued for Mac");

    const dismissedId = showToast({ key: "send-tab:3", stage: "sending", title: "Sending to Mac…", icon: "sent" });
    dismissToast();
    assert.equal(updateToast(dismissedId, { key: "send-tab:3", stage: "sent", title: "Sent to Mac", icon: "sent" }), false);
    assert.equal(useToasts.getState().toast, null);

    const firstSendId = showToast({ key: "send-tab:4", stage: "sending", title: "Sending to Mac…", icon: "sent" });
    const newerId = showToast({ key: "send-tab:5", stage: "sending", title: "Sending to Mac…", icon: "sent" });
    assert.notEqual(newerId, firstSendId);
    assert.equal(updateToast(firstSendId, { key: "send-tab:4", stage: "queued", title: "Queued for Mac", icon: "sent" }), false);
    assert.equal(useToasts.getState().toast?.id, newerId);
    mock.timers.tick(TOAST_DURATION_MS + 100);
    assert.equal(updateToast(firstSendId, { key: "send-tab:4", stage: "queued", title: "Queued for Mac", icon: "sent" }), false);
    assert.equal(useToasts.getState().toast, null);
  } finally {
    dismissToast();
    mock.timers.reset();
  }
});
