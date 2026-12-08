import { test } from "node:test";
import assert from "node:assert/strict";
import { ENVELOPE_OVERHEAD_BYTES, MAX_ENVELOPE_CHARS, MAX_RESPONSE_BYTES } from "../src/repository.ts";
import { STORES, call, envelope, harness, itemId, signUp } from "./support.ts";
import type { Answer, Harness } from "./support.ts";

const LARGE_BYTES = 60_000;
const ITEMS = 40;

function wireBytes(answer: Answer): number {
  return Buffer.byteLength(JSON.stringify(answer.body));
}

async function store(h: Harness, token: string, count: number, bytes = LARGE_BYTES): Promise<void> {
  for (let start = 0; start < count; start += 10) {
    const changes = [];
    for (let n = start; n < Math.min(count, start + 10); n++) changes.push({ id: itemId(n), kind: "note", expectedVersion: 0, data: envelope((n % 200) + 2, bytes) });
    const answer = await call(h, "POST", "/api/v1/vault/sync", { since: 0, changes }, token);
    assert.equal(answer.status, 200);
  }
}

async function drain(fetchPage: (since: number) => Promise<Answer>) {
  const ids: string[] = [];
  const revisions: number[] = [];
  let since = 0;
  let pages = 0;
  for (;;) {
    const answer = await fetchPage(since);
    assert.equal(answer.status, 200);
    assert.ok(wireBytes(answer) < MAX_RESPONSE_BYTES, `a page of ${wireBytes(answer)} bytes broke the budget`);
    pages++;
    for (const item of answer.body.items) {
      ids.push(item.id);
      revisions.push(item.revision);
    }
    if (answer.body.items.length) assert.equal(answer.body.nextRevision, answer.body.items[answer.body.items.length - 1].revision);
    since = answer.body.nextRevision;
    if (!answer.body.hasMore) break;
    assert.ok(answer.body.items.length > 0);
  }
  return { ids, revisions, pages };
}

function assertComplete(result: { ids: string[]; revisions: number[]; pages: number }): void {
  assert.ok(result.pages >= 2, `expected several pages, got ${result.pages}`);
  assert.equal(new Set(result.ids).size, result.ids.length);
  assert.deepEqual([...result.ids].sort(), Array.from({ length: ITEMS }, (_, n) => itemId(n)).sort());
  for (let n = 1; n < result.revisions.length; n++) assert.ok(result.revisions[n] > result.revisions[n - 1]);
}

for (const kind of STORES) {
  test(`${kind}: large envelopes page under the response budget and every item arrives exactly once`, async () => {
    const h = await harness(kind, { perUserPerMinute: 10_000 });
    const { token } = await signUp(h, "big@example.com");
    await store(h, token, ITEMS);
    const first = await call(h, "GET", "/api/v1/vault/items?since=0&limit=500", undefined, token);
    assert.equal(first.body.hasMore, true);
    assert.ok(first.body.items.length > 0 && first.body.items.length < ITEMS);
    assert.ok(wireBytes(first) < MAX_RESPONSE_BYTES);
    assertComplete(await drain((since) => call(h, "GET", `/api/v1/vault/items?since=${since}&limit=500`, undefined, token)));
    assertComplete(await drain((since) => call(h, "POST", "/api/v1/vault/sync", { since, changes: [] }, token)));
    const counted = await call(h, "GET", "/api/v1/vault/items?since=0&limit=3", undefined, token);
    assert.equal(counted.body.items.length, 3);
    assert.equal(counted.body.hasMore, true);
    await h.close();
  });

  test(`${kind}: a sync that applies large changes leaves only the rest of the budget for its pull page`, async () => {
    const h = await harness(kind, { perUserPerMinute: 10_000 });
    const { token } = await signUp(h, "push@example.com");
    await store(h, token, 20);
    const changes = Array.from({ length: 20 }, (_, n) => ({ id: itemId(100 + n), kind: "note", expectedVersion: 0, data: envelope(3, LARGE_BYTES) }));
    const answer = await call(h, "POST", "/api/v1/vault/sync", { since: 0, changes }, token);
    assert.equal(answer.status, 200);
    assert.equal(answer.body.applied.length, 20);
    assert.equal(answer.body.hasMore, true);
    assert.ok(answer.body.items.length >= 1 && answer.body.items.length < 40);
    assert.ok(wireBytes(answer) < MAX_RESPONSE_BYTES + MAX_ENVELOPE_CHARS + ENVELOPE_OVERHEAD_BYTES);
    await h.close();
  });

  test(`${kind}: one envelope bigger than the budget still syncs, so a page is never empty while items remain`, async () => {
    const h = await harness(kind);
    const { token, userId } = await signUp(h, "one@example.com");
    await store(h, token, 2, 70_000);
    const tight = await h.repo.listItems(userId, 0, 500, 1);
    assert.equal(tight.items.length, 1);
    assert.equal(tight.hasMore, true);
    assert.equal(tight.nextRevision, tight.items[0].revision);
    const rest = await h.repo.listItems(userId, tight.nextRevision, 500, 1);
    assert.equal(rest.items.length, 1);
    assert.equal(rest.hasMore, false);
    assert.notEqual(rest.items[0].id, tight.items[0].id);
    const empty = await h.repo.listItems(userId, rest.nextRevision, 500, 1);
    assert.deepEqual(empty, { items: [], nextRevision: rest.nextRevision, hasMore: false });
    await h.close();
  });
}

test("postgres: the page budget is applied in SQL, so envelopes past it never leave the database", async () => {
  const h = await harness("postgres");
  const { token, userId } = await signUp(h, "sql@example.com");
  await store(h, token, 12);
  const pool = h.pool as NonNullable<Harness["pool"]>;
  const page = await h.repo.listItems(userId, 0, 500, 5 * (LARGE_BYTES * 2));
  const raw = await pool.query<{ data: string | null }>(pool.queries[pool.queries.length - 1], [userId, 0, 501, ENVELOPE_OVERHEAD_BYTES, 500, 5 * (LARGE_BYTES * 2)]);
  assert.equal(raw.rows.length, 12);
  assert.equal(raw.rows.filter((row) => row.data !== null).length, page.items.length);
  assert.ok(page.items.length < 12 && page.hasMore);
  await h.close();
});
