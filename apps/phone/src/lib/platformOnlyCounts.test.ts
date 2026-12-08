import assert from "node:assert/strict";
import { test } from "node:test";
import { createGate, type GateDeps } from "./telemetryGate.ts";
import type { Counted, PhoneRecord } from "./telemetrySchema.ts";

const DAY = 86_400_000;
const START = Date.parse("2026-12-01T10:00:00.000Z");

async function usageRecordOn(platform: "ios" | "android", fields: Counted[] = []): Promise<PhoneRecord> {
  const stored = new Map<string, string>();
  const posts: string[] = [];
  const timers: (() => void)[] = [];
  let clock = START;
  let ids = 0;
  const deps: GateDeps = {
    store: { read: (key) => stored.get(key) ?? null, write: (key, value) => (value === null ? stored.delete(key) : stored.set(key, value)) },
    post: async (body) => {
      posts.push(body);
      return 200;
    },
    canPost: () => true,
    newId: () => `00000000-0000-4000-8000-${String(++ids).padStart(12, "0")}`,
    device: () => ({ platform, appVersion: "1.0.1", osVersion: "27.0", environment: "test" }),
    now: () => clock,
    setTimer: (run) => timers.push(run),
    clearTimer: () => {},
  };
  const gate = createGate(deps);
  gate.load();
  gate.setSharing(true, "settings");
  gate.count("tabs_opened");
  for (const field of fields) gate.count(field);
  clock += DAY;
  gate.rollDaily();
  while (timers.length) {
    timers.shift()!();
    await new Promise((done) => setImmediate(done));
  }
  const records = posts.flatMap((body) =>
    JSON.parse(body).resourceLogs[0].scopeLogs[0].logRecords.map((record: { attributes: { key: string; value: Record<string, unknown> }[] }) => {
      const values = Object.fromEntries(record.attributes.map((a) => [a.key, "intValue" in a.value ? Number(a.value.intValue) : Object.values(a.value)[0]]));
      const { event, uuid, distinct_id, ...properties } = values;
      return { event, uuid, distinct_id, timestamp: new Date(START).toISOString(), properties } as PhoneRecord;
    }),
  );
  const usage = records.filter((record) => record.event === "usage_counts");
  assert.equal(usage.length, 1);
  return usage[0]!;
}

test("on Android, usage counts leave out iPhone-only counts instead of sending them as 0", async () => {
  const properties = (await usageRecordOn("android", ["browse_for_me_opened", "page_summaries_pinched", "talk_to_me_answers_read", "scroll_capture_started", "scroll_capture_ended_complete", "scroll_capture_ended_cancelled", "scroll_capture_failed"])).properties;
  assert.equal(properties.glass_doze_misses, undefined, "iPhone-only count sent on Android");
  assert.equal(properties.browse_for_me_opened, 1);
  assert.equal(properties.page_summaries_pinched, 1);
  assert.equal(properties.talk_to_me_answers_read, 1);
  assert.equal(properties.app_update_checks, 0);
  assert.equal(properties.app_update_installs_completed, 0);
  assert.equal(properties.scroll_capture_started, 1);
  assert.equal(properties.scroll_capture_ended_complete, 1);
  assert.equal(properties.scroll_capture_ended_cancelled, 1);
  assert.equal(properties.scroll_capture_failed, 1);
});

test("on iPhone, usage counts leave out Android-only counts instead of sending them as 0", async () => {
  const properties = (await usageRecordOn("ios", ["scroll_capture_started", "scroll_capture_ended_complete", "scroll_capture_ended_cancelled", "scroll_capture_failed"])).properties;
  assert.equal(properties.app_update_checks, undefined, "Android-only count sent on iPhone");
  assert.equal(properties.app_update_installs_completed, undefined, "Android update count sent on iPhone");
  assert.equal(properties.page_tone_samples_discarded, undefined, "Android-only page color count sent on iPhone");
  assert.equal(properties.page_blank_frames_held, undefined, "Android-only tab swipe count sent on iPhone");
  assert.equal(properties.scroll_capture_started, undefined, "Android-only scroll capture count sent on iPhone");
  assert.equal(properties.scroll_capture_ended_complete, undefined);
  assert.equal(properties.scroll_capture_ended_cancelled, undefined);
  assert.equal(properties.scroll_capture_failed, undefined);
  assert.equal(properties.glass_doze_misses, 0);
});
