import assert from "node:assert/strict";
import { test } from "node:test";
import { RESIGN_SAVE_DEADLINE_MS, orderTabsForSave, runPageStateSaves } from "./resignSave.ts";

test("selected private tab is prioritized first when ordering live tabs for resign save", () => {
  const ordered = orderTabsForSave(
    { open: [{ id: "o1" }, { id: "o2" }], privates: [{ id: "p1" }, { id: "p2" }], selectedId: "p2" },
    new Set(["o1", "p1", "p2"]),
  );
  assert.deepEqual(
    ordered.map((tab) => tab.id),
    ["p2", "o1", "p1"],
  );
});

test("late resign page saves flush immediately after the deadline even with no frame scheduler", async () => {
  let clock = 1000;
  let fireDeadline: (() => void) | null = null;
  let releaseSlowTab: (() => void) | null = null;
  const staged = new Set<string>();
  const committed: string[] = [];
  const flushWrites = () => {
    for (const id of staged) committed.push(id);
    staged.clear();
  };
  const pending = runPageStateSaves({
    immediate: true,
    now: () => clock,
    scheduleDeadline: (_ms, fire) => {
      fireDeadline = fire;
      return () => undefined;
    },
    livePageIds: async () => ["front", "slow", "failing"],
    tabs: () => ({ open: [{ id: "front" }, { id: "slow" }, { id: "failing" }], privates: [], selectedId: "front" }),
    saveTab: async (id, immediate) => {
      if (id === "failing") throw new Error("bridge failed");
      if (id === "slow") {
        await new Promise<void>((resolve) => {
          releaseSlowTab = resolve;
        });
      }
      staged.add(id);
      if (immediate) flushWrites();
    },
    flushWrites,
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(committed, ["front"]);
  clock += RESIGN_SAVE_DEADLINE_MS;
  fireDeadline!();
  await pending;
  assert.equal(staged.size, 0);
  releaseSlowTab!();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(committed, ["front", "slow"]);
  assert.equal(staged.size, 0);
});

test("a hung or rejecting front tab never blocks other resign saves from starting and committing", async () => {
  let fireDeadline: (() => void) | null = null;
  const staged = new Set<string>();
  const committed: string[] = [];
  const flushWrites = () => {
    for (const id of staged) committed.push(id);
    staged.clear();
  };
  const hung = runPageStateSaves({
    immediate: true,
    now: () => 1000,
    scheduleDeadline: (_ms, fire) => {
      fireDeadline = fire;
      return () => undefined;
    },
    livePageIds: async () => ["hung", "other"],
    tabs: () => ({ open: [{ id: "hung" }, { id: "other" }], privates: [], selectedId: "hung" }),
    saveTab: async (id, immediate) => {
      if (id === "hung") return new Promise<void>(() => undefined);
      staged.add(id);
      if (immediate) flushWrites();
    },
    flushWrites,
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.deepEqual(committed, ["other"]);
  assert.equal(staged.size, 0);
  fireDeadline!();
  await hung;
  assert.deepEqual(committed, ["other"]);

  committed.length = 0;
  await runPageStateSaves({
    immediate: true,
    livePageIds: async () => ["front", "other"],
    tabs: () => ({ open: [{ id: "front" }, { id: "other" }], privates: [], selectedId: "front" }),
    saveTab: async (id, immediate) => {
      if (id === "front") throw new Error("front failed");
      staged.add(id);
      if (immediate) flushWrites();
    },
    flushWrites,
  });
  assert.deepEqual(committed, ["other"]);
});
