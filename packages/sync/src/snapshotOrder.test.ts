import assert from "node:assert/strict";
import { test } from "node:test";
import { markApplied } from "./applied.ts";
import { Clock } from "./hlc.ts";
import { ingestSnapshot, pull } from "./scope.ts";
import { emptyScope, type SnapshotFile, type SyncRecord, type Transport } from "./scopeState.ts";

const NOW = 1_790_000_010_000;
const stamp = (wall: number, device: string) => `${wall.toString(36).padStart(9, "0")}.0000.${device}`;

function holdingAnOlderConcurrentWrite() {
  const state = emptyScope();
  state.records["kv:k"] = { h: stamp(NOW - 5_000, "C"), v: "vc", o: ["C", 1] };
  markApplied(state, "C", 1);
  return state;
}

const snapshot = (device: string, at: number, vv: Record<string, number>, records: Record<string, SyncRecord>): SnapshotFile => ({ v: 1, kind: "snapshot", device, at, vv, seen: {}, records });
const writtenByA = () => snapshot("A", NOW - 3_000, { A: 1 }, { "kv:k": { h: stamp(NOW - 4_000, "A"), v: "v1", o: ["A", 1] } });
const deletedByB = () => snapshot("B", NOW - 2_000, { A: 1, B: 1 }, {});

const listed = (files: [string, SnapshotFile][]): Transport => ({
  write: async () => "unused",
  read: async () => ({ files: files.map(([id, file]) => ({ id, payload: JSON.stringify(file) })), pending: [], damaged: [], present: files.map(([id]) => id) }),
  remove: async () => {},
});

async function pulledIn(files: [string, SnapshotFile][]) {
  const state = holdingAnOlderConcurrentWrite();
  await pull(state, listed(files), "s", new Clock("D", null, () => NOW), NOW);
  return state;
}

test("two snapshots converge on the same records whatever order they are listed in", async () => {
  const forward = await pulledIn([["sa", writtenByA()], ["sb", deletedByB()]]);
  const backward = await pulledIn([["sb", deletedByB()], ["sa", writtenByA()]]);
  assert.deepEqual(backward.records, forward.records);
  assert.deepEqual(backward.vv, forward.vv);
  assert.notEqual(forward.records["kv:k"]?.v, "v1");
});

test("a snapshot whose write is already applied never brings it back over a local record", () => {
  const state = holdingAnOlderConcurrentWrite();
  const clock = new Clock("D", null, () => NOW);
  const changed = new Set<string>();
  ingestSnapshot(state, deletedByB(), clock, changed);
  ingestSnapshot(state, writtenByA(), clock, changed);
  assert.equal(state.records["kv:k"]?.v, "vc");
  assert.equal(changed.has("kv:k"), false);
});

test("version-vector totals past 2^53 still order snapshots exactly, like the Rust u128 total", async () => {
  const big = Number.MAX_SAFE_INTEGER;
  const older = snapshot("A", NOW - 1_000, { A: 1, X: big }, { "kv:k": { h: stamp(NOW - 4_000, "A"), v: "v1", o: ["A", 1] } });
  const newer = snapshot("B", NOW - 2_000, { A: 1, X: big, B: 1 }, {});
  for (const files of [[["sa", older], ["sb", newer]], [["sb", newer], ["sa", older]]] as [string, SnapshotFile][][]) {
    const state = await pulledIn(files);
    assert.equal(state.records["kv:k"], undefined, files.map(([id]) => id).join(","));
  }
});
