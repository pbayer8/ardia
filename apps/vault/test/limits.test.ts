import { test } from "node:test";
import assert from "node:assert/strict";
import { MemoryRepository } from "../src/memory.ts";
import { MAX_AUDIT_EVENTS, MAX_ENVELOPE_CHARS, MAX_RESPONSE_BYTES, MAX_USER_BYTES, MAX_USER_ITEMS } from "../src/repository.ts";
import { STORES, call, envelope, harness, itemId, signUp } from "./support.ts";
import type { Harness } from "./support.ts";

const BIG_BYTES = Math.floor((MAX_ENVELOPE_CHARS * 3) / 4) - 3;

type Upload = { id: string; kind: string; expectedVersion: number; data: string; deleted?: boolean };

async function upload(h: Harness, token: string, changes: Upload[], perBatch: number) {
  let last = null;
  for (let at = 0; at < changes.length; at += perBatch) {
    last = await call(h, "POST", "/api/v1/vault/sync", { since: 0, changes: changes.slice(at, at + perBatch) }, token);
    if (last.status !== 200) return last;
  }
  return last;
}

async function auditCount(h: Harness, userId: string): Promise<number> {
  if (h.pool) return Number((await h.pool.query<{ n: string }>("SELECT count(*) AS n FROM vault_audit_events WHERE user_id = $1", [userId])).rows[0]?.n);
  return (h.repo as MemoryRepository).events.filter((entry) => entry.userId === userId).length;
}

for (const store of STORES) {
  test(`${store}: a user can't store more than ${MAX_USER_ITEMS} live items, and can still delete at the cap`, async () => {
    const h = await harness(store, { perUserPerMinute: 10_000 });
    const { token } = await signUp(h, "items@example.com");
    const changes = Array.from({ length: MAX_USER_ITEMS }, (_, n) => ({ id: itemId(n), kind: "note", expectedVersion: 0, data: envelope(n % 200) }));
    assert.equal((await upload(h, token, changes, 100))?.status, 200);
    const over = await call(h, "PUT", `/api/v1/vault/items/${itemId(MAX_USER_ITEMS)}`, { kind: "note", expectedVersion: 0, data: envelope() }, token);
    assert.equal(over.status, 413);
    assert.deepEqual(over.body, { error: "vault storage quota exceeded" });
    const viaSync = await call(h, "POST", "/api/v1/vault/sync", { since: 0, changes: [{ id: itemId(MAX_USER_ITEMS + 1), kind: "note", expectedVersion: 0, data: envelope() }] }, token);
    assert.equal(viaSync.status, 413);
    const edit = await call(h, "PUT", `/api/v1/vault/items/${itemId(0)}`, { kind: "note", expectedVersion: 1, data: envelope(3) }, token);
    assert.equal(edit.status, 200);
    const removed = await call(h, "DELETE", `/api/v1/vault/items/${itemId(1)}`, { version: 1, data: envelope(4) }, token);
    assert.equal(removed.status, 200);
    const fits = await call(h, "PUT", `/api/v1/vault/items/${itemId(MAX_USER_ITEMS)}`, { kind: "note", expectedVersion: 0, data: envelope() }, token);
    assert.equal(fits.status, 200);
    await h.close();
  });

  test(`${store}: a user can't store more than ${MAX_USER_BYTES / 1024 / 1024} MiB of ciphertext`, async () => {
    const h = await harness(store, { perUserPerMinute: 10_000 });
    const { token } = await signUp(h, "bytes@example.com");
    const big = envelope(5, BIG_BYTES);
    const count = Math.floor(MAX_USER_BYTES / big.length);
    const changes = Array.from({ length: count }, (_, n) => ({ id: itemId(n), kind: "note", expectedVersion: 0, data: big }));
    assert.equal((await upload(h, token, changes, 20))?.status, 200);
    const over = await call(h, "PUT", `/api/v1/vault/items/${itemId(count)}`, { kind: "note", expectedVersion: 0, data: big }, token);
    assert.equal(over.status, 413);
    assert.equal(over.body.error, "vault storage quota exceeded");
    const listed = await call(h, "GET", `/api/v1/vault/items?since=${count - 1}`, undefined, token);
    assert.deepEqual(listed.body.items.map((item: { id: string }) => item.id), [itemId(count - 1)]);
    const shrink = await call(h, "PUT", `/api/v1/vault/items/${itemId(0)}`, { kind: "note", expectedVersion: 1, data: envelope() }, token);
    assert.equal(shrink.status, 200);
    await h.close();
  });

  test(`${store}: a 409 for a batch of large stale changes stays inside the response budget`, async () => {
    const h = await harness(store, { perUserPerMinute: 10_000 });
    const { token } = await signUp(h, "budget@example.com");
    const big = envelope(6, BIG_BYTES);
    const seeded = Array.from({ length: 100 }, (_, n) => ({ id: itemId(n), kind: "note", expectedVersion: 0, data: big }));
    assert.equal((await upload(h, token, seeded, 20))?.status, 200);
    const stale = seeded.map((change) => ({ ...change, data: envelope(7) }));
    const refused = await call(h, "POST", "/api/v1/vault/sync", { since: 0, changes: stale }, token);
    assert.equal(refused.status, 409);
    const bytes = Buffer.byteLength(JSON.stringify(refused.body));
    assert.ok(bytes <= MAX_RESPONSE_BYTES, `${bytes} bytes`);
    assert.ok(refused.body.conflicts.length >= 1);
    assert.equal(refused.body.conflictsTruncated, true);
    assert.equal(refused.body.conflicts.length + refused.body.stale.length, 100);
    assert.deepEqual(Object.keys(refused.body.stale[0]).sort(), ["deleted", "id", "kind", "revision", "version"]);
    const one = await call(h, "PUT", `/api/v1/vault/items/${itemId(0)}`, { kind: "note", expectedVersion: 0, data: envelope() }, token);
    assert.equal(one.status, 409);
    assert.equal(one.body.conflicts[0].data, big);
    assert.equal(one.body.conflictsTruncated, false);
    await h.close();
  });

  test(`${store}: the audit log keeps only the newest ${MAX_AUDIT_EVENTS} events per user`, async () => {
    const h = await harness(store);
    const keeper = await signUp(h, "audit@example.com");
    const other = await signUp(h, "other@example.com");
    await h.repo.audit(other.userId, "device.revoked", 0);
    for (let n = 0; n < MAX_AUDIT_EVENTS + 25; n++) await h.repo.audit(keeper.userId, "items.synced", n);
    assert.equal(await auditCount(h, keeper.userId), MAX_AUDIT_EVENTS);
    assert.equal(await auditCount(h, other.userId), 1);
    if (h.pool) {
      const oldest = await h.pool.query<{ item_count: number }>("SELECT item_count FROM vault_audit_events WHERE user_id = $1 ORDER BY id ASC LIMIT 1", [keeper.userId]);
      assert.equal(Number(oldest.rows[0]?.item_count), 25);
    }
    await h.close();
  });
}
