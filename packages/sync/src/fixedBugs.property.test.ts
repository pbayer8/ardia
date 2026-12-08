import assert from "node:assert/strict";
import { test } from "node:test";
import { validBatches } from "./applyBatches.ts";
import { canonical } from "./canon.ts";
import { Clock, hlcWall } from "./hlc.ts";
import { assignPositions } from "./order.ts";

function rng(seed: number) {
  let s = seed >>> 0;
  const next = () => {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    return s / 4294967296;
  };
  const int = (n: number) => Math.floor(next() * n);
  const pick = <T,>(list: readonly T[]): T => list[int(list.length)]!;
  return { next, int, pick };
}

const VALID_BASE62 = /^[0-9A-Za-z]+$/;

test("assignPositions always produces strictly increasing valid base-62 keys across 300 random inputs", () => {
  const r = rng(1001);
  const alphabet = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
  const dirty: unknown[] = ["#", "!", "a b", "0", "z0", "", "é", "/", "a-b", "~", 0, 42, -1, null, true, false, {}, []];
  for (let trial = 0; trial < 300; trial++) {
    const len = r.int(35);
    const input: (string | undefined)[] = [];
    for (let i = 0; i < len; i++) {
      const kind = r.int(4);
      if (kind === 0) input.push(undefined);
      else if (kind === 1) input.push(r.pick(dirty) as string | undefined);
      else {
        const w = 1 + r.int(4);
        let tok = "";
        for (let k = 0; k < w; k++) tok += alphabet[r.int(alphabet.length)]!;
        input.push(tok);
      }
    }
    const out = assignPositions(input);
    assert.equal(out.length, input.length);
    for (const pos of out) {
      assert.ok(pos.length > 0 && !pos.endsWith("0") && VALID_BASE62.test(pos), `invalid base-62 key ${JSON.stringify(pos)} from ${JSON.stringify(input)}`);
    }
    for (let i = 1; i < out.length; i++) {
      assert.ok(out[i - 1]! < out[i]!, `not strictly increasing: ${out[i - 1]} >= ${out[i]} from ${JSON.stringify(input)}`);
    }
    assert.deepEqual(assignPositions(out), out, "valid strictly increasing positions must be a fixed point");
  }
});

test("Clock tick and observe stay strictly monotonic and parseable across 200 random timelines", () => {
  const r = rng(2002);
  for (let trial = 0; trial < 200; trial++) {
    let wall = 1_790_000_000_000 + r.int(100_000);
    const clock = new Clock(`D${trial}`, null, () => wall);
    let prev = clock.tick();
    for (let step = 0; step < 30; step++) {
      const action = r.int(4);
      if (action === 0) wall += r.int(5_000);
      else if (action === 1) wall -= r.int(5_000);
      else if (action === 2) {
        const remoteWall = Math.max(0, wall + r.int(10_000) - 5_000);
        const peer = new Clock("PEER", null, () => remoteWall);
        clock.observe(peer.tick());
      }
      const next = clock.tick();
      assert.ok(next > prev, `HLC went backwards: ${prev} -> ${next}`);
      assert.ok(Number.isFinite(hlcWall(next)));
      prev = next;
    }
  }
});

test("canonical JSON is invariant to object key insertion order across 200 random objects", () => {
  const r = rng(3003);
  const keys = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta"];
  for (let trial = 0; trial < 200; trial++) {
    const entries = keys.map((k) => [k, { n: r.int(100), s: `v${r.int(20)}` }] as const);
    const a: Record<string, unknown> = {};
    for (const [k, v] of entries) a[k] = v;
    const shuffled = [...entries].sort(() => r.next() - 0.5);
    const b: Record<string, unknown> = {};
    for (const [k, v] of shuffled) b[k] = v;
    assert.equal(canonical(a), canonical(b));
  }
});

test("validBatches filters malformed batches and keeps well-formed ones across 200 random arrays", () => {
  const r = rng(4004);
  for (let trial = 0; trial < 200; trial++) {
    const id = 1 + r.int(10_000);
    const good = { id, p: "prof:", l: "launch-1", at: 1_790_000_000_000, k: { "prof:1": ['{"a":1}', null] } };
    const bad = r.pick([
      null,
      {},
      { id: "nope", p: "prof:", l: "launch-1", at: 1, k: {} },
      { id, p: "prof:", l: "launch-1", at: 1, done: Number.NaN, k: {} },
      { id, p: "prof:", l: "launch-1", at: 1, k: { "prof:1": ["{broken", null] } },
    ]);
    const kept = validBatches([bad, good]);
    assert.equal(kept.length, 1);
    assert.equal(kept[0]!.id, id);
  }
});
