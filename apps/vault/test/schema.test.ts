import { test } from "node:test";
import assert from "node:assert/strict";
import { PGlite } from "@electric-sql/pglite";
import { getMigrations } from "better-auth/db/migration";
import { authConfig } from "../src/auth.ts";
import { migrate, migrationFiles } from "../src/db.ts";
import { BASE, SECRET, envelope, itemId, pglitePool } from "./support.ts";

async function migrated() {
  const pool = pglitePool(new PGlite());
  await migrate(pool);
  return pool;
}

async function user(pool: Awaited<ReturnType<typeof migrated>>, id: string) {
  await pool.query(`INSERT INTO "user" (id, name, email, kdf) VALUES ($1, $1, $2, '{}')`, [id, `${id}@example.com`]);
}

async function rejects(work: Promise<unknown>, pattern: RegExp) {
  await assert.rejects(work, (error: Error) => pattern.test(error.message));
}

test("migrations are numbered, comment-free and apply once", async () => {
  const files = await migrationFiles();
  assert.deepEqual(
    files.map((file) => file.name),
    ["0001_auth.sql", "0002_vault.sql"],
  );
  for (const file of files) assert.doesNotMatch(file.sql, /--|\/\*/);
  const pool = pglitePool(new PGlite());
  assert.deepEqual(await migrate(pool), ["0001_auth.sql", "0002_vault.sql"]);
  assert.deepEqual(await migrate(pool), []);
  await pool.end();
});

test("the auth tables match what Better Auth expects, including the kdf field and rate limits", async () => {
  const pool = await migrated();
  const config = authConfig({ database: pool, secret: SECRET, baseURL: BASE, trustedOrigins: [], rateLimit: true, rateLimitStorage: "database" });
  const plan = await getMigrations(config);
  assert.deepEqual(plan.toBeCreated, []);
  assert.deepEqual(plan.toBeAdded, []);
  await pool.end();
});

test("vault tables refuse bad kinds, ids, oversize envelopes and any row, tombstones included, without sealed data", async () => {
  const pool = await migrated();
  await user(pool, "u1");
  const insert = (id: string, kind: string, deleted: boolean, data: string | null, revision = 1) =>
    pool.query("INSERT INTO vault_items (user_id, item_id, kind, version, revision, deleted, data) VALUES ('u1', $1, $2, 1, $3, $4, $5)", [id, kind, revision, deleted, data]);
  await insert(itemId(1), "login", false, envelope());
  await rejects(insert(itemId(2), "wallet", false, envelope(), 2), /check/i);
  await rejects(insert("short", "login", false, envelope(), 3), /check/i);
  await rejects(insert(itemId(4), "login", false, null, 4), /null|check/i);
  await rejects(insert(itemId(5), "login", true, null, 5), /null|check/i);
  await insert(itemId(8), "login", true, envelope(), 8);
  await rejects(insert(itemId(6), "login", false, "A".repeat(98305), 6), /check/i);
  await rejects(insert(itemId(7), "login", false, envelope(), 1), /unique|duplicate/i);
  await rejects(
    pool.query("INSERT INTO vault_keys (user_id, key_version, wrapped_key) VALUES ('u1', 0, $1)", [envelope(1, 60)]),
    /check/i,
  );
  await pool.end();
});

test("deleting a user cascades to their keys, cursor, items, audit events and sessions", async () => {
  const pool = await migrated();
  await user(pool, "u1");
  await user(pool, "u2");
  for (const owner of ["u1", "u2"]) {
    await pool.query("INSERT INTO vault_keys (user_id, key_version, wrapped_key) VALUES ($1, 1, $2)", [owner, envelope(1, 60)]);
    await pool.query("INSERT INTO vault_cursors (user_id, revision) VALUES ($1, 1)", [owner]);
    await pool.query("INSERT INTO vault_items (user_id, item_id, kind, version, revision, data) VALUES ($1, $2, 'note', 1, 1, $3)", [owner, itemId(1), envelope()]);
    await pool.query("INSERT INTO vault_audit_events (user_id, event, item_count) VALUES ($1, 'items.synced', 1)", [owner]);
    await pool.query(`INSERT INTO "session" (id, "expiresAt", token, "userId") VALUES ($1, now(), $2, $3)`, [`s-${owner}`, `t-${owner}`, owner]);
  }
  await pool.query(`DELETE FROM "user" WHERE id = 'u1'`);
  for (const table of ["vault_keys", "vault_cursors", "vault_items", "vault_audit_events"]) {
    const rows = await pool.query<{ user_id: string }>(`SELECT user_id FROM ${table}`);
    assert.deepEqual(
      rows.rows.map((row) => row.user_id),
      ["u2"],
      table,
    );
  }
  const sessions = await pool.query<{ userId: string }>(`SELECT "userId" FROM "session"`);
  assert.deepEqual(
    sessions.rows.map((row) => row.userId),
    ["u2"],
  );
  await pool.end();
});

test("the audit log only accepts known events and never a negative count", async () => {
  const pool = await migrated();
  await user(pool, "u1");
  await rejects(pool.query("INSERT INTO vault_audit_events (user_id, event) VALUES ('u1', 'password.seen')"), /check/i);
  await rejects(pool.query("INSERT INTO vault_audit_events (user_id, event, item_count) VALUES ('u1', 'items.synced', -1)"), /check/i);
  await pool.end();
});

test("an account's kdf is write-once in Postgres, even for a direct UPDATE", async () => {
  const pool = await migrated();
  await user(pool, "u1");
  await rejects(pool.query(`UPDATE "user" SET kdf = '{"algorithm":"pbkdf2-sha256","iterations":600000,"salt":"BBBBBBBBBBBBBBBBBBBBBB"}' WHERE id = 'u1'`), /kdf can't change/);
  await pool.query(`UPDATE "user" SET "emailVerified" = true WHERE id = 'u1'`);
  const row = await pool.query<{ kdf: string; emailVerified: boolean }>(`SELECT kdf, "emailVerified" FROM "user" WHERE id = 'u1'`);
  assert.deepEqual(row.rows[0], { kdf: "{}", emailVerified: true });
  await pool.end();
});
