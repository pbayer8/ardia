import assert from "node:assert/strict";
import { test } from "node:test";
import { isApplied, markApplied, raiseApplied } from "./applied.ts";
import { Clock } from "./hlc.ts";
import { ingestSnapshot, syncScope } from "./scope.ts";
import { emptyScope, type Adapter, type ScopeState, type SnapshotFile, type Transport } from "./scopeState.ts";

const NAMES = ["toString", "constructor", "valueOf", "hasOwnProperty", "__proto__"];
const NOW = 1_790_000_010_000;
const stamp = (wall: number, device: string) => `${wall.toString(36).padStart(9, "0")}.0000.${device}`;

test("devices named after Object.prototype members are tracked like any other device", () => {
  for (const device of NAMES) {
    const state = emptyScope();
    assert.equal(isApplied(state, [device, 1]), false, device);
    markApplied(state, device, 2);
    assert.equal(isApplied(state, [device, 2]), true, device);
    assert.equal(isApplied(state, [device, 1]), false, device);
    assert.deepEqual(Object.entries(state.extra), [[device, [2]]], device);
    markApplied(state, device, 1);
    assert.deepEqual(Object.entries(state.vv), [[device, 2]], device);
    assert.deepEqual(Object.entries(state.extra), [], device);
    raiseApplied(state, device, 5);
    assert.deepEqual(Object.entries(state.vv), [[device, 5]], device);
    assert.equal(Object.getPrototypeOf(state.vv), Object.prototype, device);
    assert.equal(Object.getPrototypeOf(state.extra), Object.prototype, device);
  }
});

test("snapshot records and devices named after Object.prototype members are kept and dropped as their own", () => {
  const records = JSON.parse(`{${NAMES.map((key, i) => `"${key}":{"h":"${stamp(NOW - 1_000, "__proto__")}","v":${i},"o":["__proto__",1]}`).join(",")}}`);
  const from = (device: string, vv: Record<string, number>, held: SnapshotFile["records"]): SnapshotFile => ({ v: 1, kind: "snapshot", device, at: NOW, vv, seen: JSON.parse('{"toString":5,"__proto__":6}'), records: held });
  const state = emptyScope();
  const clock = new Clock("D", null, () => NOW);
  const changed = new Set<string>();
  ingestSnapshot(state, from("__proto__", JSON.parse('{"__proto__":1}'), records), clock, changed);
  assert.deepEqual(Object.keys(state.records).sort(), [...NAMES].sort());
  assert.deepEqual([...changed].sort(), [...NAMES].sort());
  assert.equal(Object.getPrototypeOf(state.records), Object.prototype);
  assert.deepEqual(Object.entries(state.seen).sort(), [["__proto__", NOW], ["toString", 5]]);
  assert.equal(isApplied(state, ["__proto__", 1]), true);
  changed.clear();
  ingestSnapshot(state, from("constructor", JSON.parse('{"__proto__":1,"constructor":1}'), {}), clock, changed);
  assert.deepEqual(Object.keys(state.records), []);
  assert.deepEqual([...changed].sort(), [...NAMES].sort());
});

function folder(): Transport {
  const files = new Map<string, string>();
  let n = 0;
  return {
    write: async (_scope, payload) => {
      const id = `f${++n}`;
      files.set(id, payload);
      return id;
    },
    read: async (_scope, known) => ({ files: [...files].filter(([id]) => !known.includes(id)).map(([id, payload]) => ({ id, payload })), pending: [], damaged: [], present: [...files.keys()] }),
    remove: async (_scope, ids) => {
      for (const id of ids) files.delete(id);
    },
  };
}

class Everything implements Adapter {
  prefix = "";
  local = new Map<string, unknown>();
  extract() {
    return { values: new Map(this.local) };
  }
  apply(visible: Map<string, unknown>) {
    this.local = new Map(visible);
    return true;
  }
}

test("two devices named after Object.prototype members sync, change and delete keys named after them", async () => {
  const transport = folder();
  let now = NOW;
  const devices = ["toString", "__proto__"].map((device) => ({ device, state: emptyScope() as ScopeState, adapter: new Everything(), clock: new Clock(device, null, () => now) }));
  const cycle = async () => {
    for (const d of devices) {
      now += 1_000;
      await syncScope({ scope: "s", state: d.state, transport, adapters: [d.adapter], clock: d.clock, device: d.device, now: () => now });
    }
  };
  const [first, second] = devices;
  for (const key of NAMES) first!.adapter.local.set(key, { at: key });
  await cycle();
  await cycle();
  assert.deepEqual([...second!.adapter.local.keys()].sort(), [...NAMES].sort());
  second!.adapter.local.set("constructor", { at: "changed" });
  second!.adapter.local.delete("__proto__");
  second!.adapter.local.delete("toString");
  await cycle();
  await cycle();
  assert.deepEqual(Object.fromEntries(first!.adapter.local), Object.fromEntries(second!.adapter.local));
  assert.deepEqual(first!.adapter.local.get("constructor"), { at: "changed" });
  assert.equal(first!.adapter.local.has("__proto__"), false);
  assert.equal(first!.adapter.local.has("toString"), false);
  for (const d of devices) {
    assert.equal(Object.getPrototypeOf(d.state.records), Object.prototype);
    assert.equal(Object.getPrototypeOf(d.state.base), Object.prototype);
  }
});
