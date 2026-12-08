import assert from "node:assert/strict";
import { test } from "node:test";
import { BATCH_ENVELOPE_BYTES, BATCH_REPLY_BYTES, BatchBudget, DROPPED_ENTRY_BYTES, MAX_BATCH, runBatch, TOO_LARGE_IN_BATCH } from "./devToolsBatch.ts";
import { LINE_BYTE_LIMIT } from "./socketLimits.ts";

const steps = (count) => Array.from({ length: count }, (_, index) => ({ method: `Step.n${index}` }));

const bigResult = (method, bytes) => ({ result: { echo: method, blob: "x".repeat(bytes) } });

function assertKeptIndexes(reply, sent, kept) {
  assert.equal(reply.results.length, sent);
  let fitted = 0;
  reply.results.forEach((entry, index) => {
    if ("result" in entry) {
      assert.equal(entry.result.echo, `Step.n${index}`);
      fitted += 1;
    } else {
      assert.equal(entry.error.code, "over_budget");
    }
  });
  assert.equal(fitted, kept);
  assert.equal(reply.completed, kept);
  assert.equal(reply.overBudget, true);
  assert.equal(reply.stopped, true);
  assert.ok(new TextEncoder().encode(JSON.stringify({ id: 1, result: reply })).length < LINE_BYTE_LIMIT);
}

test("the budget leaves room for an over_budget entry per command and the envelope", () => {
  assert.ok(BATCH_REPLY_BYTES + MAX_BATCH * DROPPED_ENTRY_BYTES + BATCH_ENVELOPE_BYTES <= LINE_BYTE_LIMIT);
  const budget = new BatchBudget();
  const dropped = budget.admit({ result: { blob: "x".repeat(BATCH_REPLY_BYTES) } });
  assert.ok(JSON.stringify(dropped).length < DROPPED_ENTRY_BYTES);
  assert.ok(JSON.stringify({ error: { code: "over_budget", message: TOO_LARGE_IN_BATCH } }).length < DROPPED_ENTRY_BYTES);
  assert.equal(budget.exhausted, true);
  const small = { result: { ok: true } };
  assert.deepEqual(budget.admit(small), small);
});

test("a parallel batch stops dispatching once its reply budget runs out and keeps every dispatched index", async () => {
  const sent = [];
  const waiting = [];
  const reply = runBatch(steps(40), {
    parallel: true,
    stopOnError: false,
    stillServing: () => {},
    runOne: async (step) => {
      sent.push(step.method);
      await new Promise((resolve) => waiting.push(resolve));
      return bigResult(step.method, 190 * 1024);
    },
  });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(sent.length, 8, "eight commands start together");
  while (waiting.length) {
    waiting.splice(0).reverse().forEach((release) => release());
    await new Promise((resolve) => setImmediate(resolve));
  }
  const done = await reply;
  assert.ok(sent.length < 40, `later commands were never sent (${sent.length})`);
  assertKeptIndexes(done, sent.length, 5);
});

test("a parallel batch keeps finished indexes when the connection stops being served", async () => {
  let serving = true;
  const done = await runBatch(steps(20), {
    parallel: true,
    stopOnError: false,
    stillServing: () => {
      if (!serving) throw new Error("gone");
    },
    runOne: async (step) => {
      if (step.method === "Step.n9") serving = false;
      await Promise.resolve();
      return { result: { echo: step.method } };
    },
  });
  assert.equal(done.overBudget, false);
  assert.equal(done.stopped, true);
  assert.ok(done.results.length >= 10 && done.results.length < 20);
  done.results.forEach((entry, index) => assert.deepEqual(entry, { result: { echo: `Step.n${index}` } }));
});

test("a serial batch stops at the first result over its reply budget", async () => {
  const sent = [];
  const done = await runBatch(steps(10), {
    parallel: false,
    stopOnError: false,
    stillServing: () => {},
    runOne: async (step) => {
      sent.push(step.method);
      return bigResult(step.method, 300 * 1024);
    },
  });
  assert.equal(sent.length, 4);
  assertKeptIndexes(done, 4, 3);
});

test("a serial batch still stops at the first error by default", async () => {
  const done = await runBatch(steps(3), {
    parallel: false,
    stopOnError: true,
    stillServing: () => {},
    runOne: async (step) => (step.method === "Step.n1" ? { error: { message: "no" } } : { result: { echo: step.method } }),
  });
  assert.equal(done.results.length, 2);
  assert.equal(done.overBudget, false);
  assert.equal(done.stopped, true);
});

test("an engine refusal of a too-large reply stops a parallel batch and keeps every dispatched index", async () => {
  const sent = [];
  const waiting = [];
  const reply = runBatch(steps(40), {
    parallel: true,
    stopOnError: false,
    stillServing: () => {},
    runOne: async (step) => {
      sent.push(step.method);
      await new Promise((resolve) => waiting.push(resolve));
      if (step.method === "Step.n0") return { error: { code: "over_budget", message: TOO_LARGE_IN_BATCH } };
      return { result: { echo: step.method } };
    },
  });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(sent.length, 8);
  waiting.shift()();
  await new Promise((resolve) => setImmediate(resolve));
  while (waiting.length) {
    waiting.splice(0).forEach((release) => release());
    await new Promise((resolve) => setImmediate(resolve));
  }
  const done = await reply;
  assert.equal(sent.length, 8, "no command is sent after the refusal");
  assert.equal(done.results.length, 8);
  assert.equal(done.results[0].error.code, "over_budget");
  done.results.slice(1).forEach((entry, index) => assert.deepEqual(entry, { result: { echo: `Step.n${index + 1}` } }));
  assert.equal(done.overBudget, true);
  assert.equal(done.stopped, true);
});

test("an engine refusal of a too-large reply stops a serial batch that keeps going on errors", async () => {
  const sent = [];
  const done = await runBatch(steps(10), {
    parallel: false,
    stopOnError: false,
    stillServing: () => {},
    runOne: async (step) => {
      sent.push(step.method);
      if (step.method === "Step.n2") return { error: { code: "over_budget", message: TOO_LARGE_IN_BATCH } };
      return { result: { echo: step.method } };
    },
  });
  assert.equal(sent.length, 3);
  assert.equal(done.overBudget, true);
  assert.equal(done.results[2].error.code, "over_budget");
});
