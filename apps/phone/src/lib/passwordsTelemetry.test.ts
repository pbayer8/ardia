import assert from "node:assert/strict";
import { test } from "node:test";
import { PASSWORDS_COUNTED, PASSWORDS_LAUNCH_FIELDS } from "./passwordsTelemetry.ts";
import { createGate, type GateDeps } from "./telemetryGate.ts";
import { ALL_COUNTED, buildRecord, counted, EVENT_FIELDS, parseDaily, passwordsUsageProps, pendingUsage, recordProblems, rollOver, usageProps, type PhoneRecord } from "./telemetrySchema.ts";

const DAY = 86_400_000;
const START = Date.parse("2026-12-01T10:00:00.000Z");
const IDS = { uuid: "00000000-0000-4000-8000-000000000001", installId: "00000000-0000-4000-8000-000000000002", sessionId: "00000000-0000-4000-8000-000000000003" };
const DEVICE = { platform: "ios", appVersion: "1.0.1", osVersion: "27.0", environment: "test" } as const;

test("the password counters and launch fields keep their names and rules in the schema", () => {
  assert.deepEqual([...PASSWORDS_COUNTED], ["autofill_fills_suggestion", "autofill_fills_list", "autofill_auth_cancelled", "autofill_auth_failed", "passwords_open_failed", "passwords_store_failed", "passwords_save_offered", "passwords_saved", "passwords_updated", "passwords_save_never", "passwords_save_failed"]);
  for (const field of PASSWORDS_COUNTED) {
    assert.ok((ALL_COUNTED as readonly string[]).includes(field), field);
    assert.equal(EVENT_FIELDS.usage_counts[field].kind, "count", field);
  }
  for (const [field, rule] of Object.entries(PASSWORDS_LAUNCH_FIELDS)) assert.deepEqual((EVENT_FIELDS.app_launched as Record<string, unknown>)[field], rule, field);
});

test("a day with only password counts is still sent, with every password counter in it", () => {
  const day = counted(null, "autofill_fills_list", "2026-12-01").state;
  const due = rollOver(day, "2026-12-02").due;
  assert.ok(due, "a day with password counts alone is due");
  assert.deepEqual(passwordsUsageProps(due), { autofill_fills_suggestion: 0, autofill_fills_list: 1, autofill_auth_cancelled: 0, autofill_auth_failed: 0, passwords_open_failed: 0, passwords_store_failed: 0, passwords_save_offered: 0, passwords_saved: 0, passwords_updated: 0, passwords_save_never: 0, passwords_save_failed: 0 });
  const record = buildRecord("usage_counts", { ...usageProps(due, DEVICE.platform), ...passwordsUsageProps(due) }, IDS, DEVICE, START);
  assert.deepEqual(recordProblems(record), []);
  assert.notDeepEqual(recordProblems({ ...record, properties: { ...record.properties, passwords_store_failed: -1 } }), []);
});

test("pending counts from AutoFill and a stored day keep the password counters, and drop what is not a count", () => {
  assert.deepEqual(pendingUsage({ autofill_fills_list: 2, passwords_open_failed: -1, autofill_auth_cancelled: 1.5 }), ["autofill_fills_list", "autofill_fills_list"]);
  const parsed = parseDaily(JSON.stringify({ day: "2026-12-01", autofill_fills_list: 3, passwords_store_failed: 1.5, autofill_auth_cancelled: 2_000_000, passwords_open_failed: -4 }));
  assert.ok(parsed);
  assert.deepEqual(passwordsUsageProps(parsed), { autofill_fills_suggestion: 0, autofill_fills_list: 3, autofill_auth_cancelled: 1_000_000, autofill_auth_failed: 0, passwords_open_failed: 0, passwords_store_failed: 0, passwords_save_offered: 0, passwords_saved: 0, passwords_updated: 0, passwords_save_never: 0, passwords_save_failed: 0 });
});

test("the gate sends the day's password counters in usage_counts, and the record passes the schema", async () => {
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
    device: () => DEVICE,
    now: () => clock,
    setTimer: (run) => timers.push(run),
    clearTimer: () => {},
  };
  const gate = createGate(deps);
  gate.load();
  gate.setSharing(true, "settings");
  gate.count("autofill_fills_suggestion");
  gate.count("autofill_fills_suggestion");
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
  assert.deepEqual(
    Object.fromEntries(PASSWORDS_COUNTED.map((field) => [field, usage[0]!.properties[field]])),
    { autofill_fills_suggestion: 2, autofill_fills_list: 0, autofill_auth_cancelled: 0, autofill_auth_failed: 0, passwords_open_failed: 0, passwords_store_failed: 0, passwords_save_offered: 0, passwords_saved: 0, passwords_updated: 0, passwords_save_never: 0, passwords_save_failed: 0 },
  );
  assert.deepEqual(recordProblems(usage[0]!), []);
});
