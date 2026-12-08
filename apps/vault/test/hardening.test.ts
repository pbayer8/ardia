import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { VerificationMessage } from "../src/auth.ts";
import { PGlite } from "@electric-sql/pglite";
import { migrate } from "../src/db.ts";
import type { SqlPool } from "../src/db.ts";
import { PostgresRepository } from "../src/postgres.ts";
import { BASE, KDF, STORES, call, envelope, harness, itemId, pglitePool, signUp } from "./support.ts";

const OTHER_KDF = JSON.stringify({ algorithm: "pbkdf2-sha256", iterations: 600000, salt: "BBBBBBBBBBBBBBBBBBBBBB" });

for (const store of STORES) {
  test(`${store}: only the five Better Auth routes Cloud Vault uses are reachable, even with a valid bearer token`, async () => {
    const h = await harness(store);
    const { token } = await signUp(h, "allow@example.com");
    const hidden: [string, string, unknown?][] = [
      ["GET", "/api/auth/list-sessions"],
      ["POST", "/api/auth/update-user", { kdf: OTHER_KDF }],
      ["GET", "/api/auth/get-session"],
      ["POST", "/api/auth/change-password", { currentPassword: "x", newPassword: "y" }],
      ["POST", "/api/auth/revoke-sessions", {}],
      ["POST", "/api/auth/delete-user", {}],
      ["GET", "/api/auth/sign-in/email"],
      ["GET", "/api/auth/ok"],
    ];
    for (const [method, path, body] of hidden) {
      const answer = await call(h, method, path, body, token);
      assert.equal(answer.status, 404, `${method} ${path}`);
      assert.doesNotMatch(JSON.stringify(answer.body), new RegExp(token.split(".")[0]));
    }
    const prelogin = await call(h, "POST", "/api/v1/prelogin", { email: "allow@example.com" });
    assert.deepEqual(prelogin.body.kdf, JSON.parse(KDF));
    assert.equal((await call(h, "POST", "/api/auth/sign-out", {}, token)).status, 200);
    await h.close();
  });

  test(`${store}: every vault data route refuses an unverified account with 403`, async () => {
    const h = await harness(store, { requireEmailVerification: true, sendVerificationEmail: async () => {} });
    const { token } = await signUp(h, "unverified@example.com");
    const routes: [string, string, unknown?][] = [
      ["GET", "/api/v1/vault/key"],
      ["PUT", "/api/v1/vault/key", { expectedKeyVersion: 0, wrappedKey: envelope(1, 60) }],
      ["GET", "/api/v1/vault/items?since=0"],
      ["PUT", `/api/v1/vault/items/${itemId(1)}`, { kind: "login", expectedVersion: 0, data: envelope() }],
      ["DELETE", `/api/v1/vault/items/${itemId(1)}`, { version: 1, data: envelope() }],
      ["POST", "/api/v1/vault/sync", { since: 0, changes: [{ id: itemId(1), kind: "login", expectedVersion: 0, data: envelope() }] }],
      ["GET", "/api/v1/vault/session"],
    ];
    for (const [method, path, body] of routes) assert.equal((await call(h, method, path, body, token)).status, 403, `${method} ${path}`);
    assert.equal(await h.repo.getKey((await h.auth.api.getSession({ headers: new Headers({ authorization: `Bearer ${token}` }) }))!.user.id), null);
    await h.close();
  });

  test(`${store}: an unverified account can ask for a fresh link, and resends are rate limited per address`, async () => {
    const sent: VerificationMessage[] = [];
    const h = await harness(store, { requireEmailVerification: true, sendVerificationEmail: async (message) => void sent.push(message) });
    const { token } = await signUp(h, "resend@example.com");
    assert.equal(sent.length, 1);
    const ip = "198.51.100.7";
    for (let n = 0; n < 3; n++) {
      const answer = await call(h, "POST", "/api/auth/send-verification-email", { email: "resend@example.com" }, undefined, {}, ip);
      assert.equal(answer.status, 200, JSON.stringify(answer.body));
    }
    assert.equal(sent.length, 4);
    const limited = await call(h, "POST", "/api/auth/send-verification-email", { email: "resend@example.com" }, undefined, {}, ip);
    assert.equal(limited.status, 429);
    assert.equal(sent.length, 4);
    const link = new URL(sent[3].url);
    assert.equal(link.origin, BASE);
    await call(h, "GET", link.pathname + link.search);
    assert.equal((await call(h, "PUT", "/api/v1/vault/key", { expectedKeyVersion: 0, wrappedKey: envelope(1, 60) }, token)).status, 200);
    await h.close();
  });

  test(`${store}: two devices racing to create the vault key get one key, and the loser sees it`, async () => {
    const h = await harness(store);
    const { token } = await signUp(h, "race@example.com");
    const [a, b] = await Promise.all([
      call(h, "PUT", "/api/v1/vault/key", { expectedKeyVersion: 0, wrappedKey: envelope(1, 60) }, token),
      call(h, "PUT", "/api/v1/vault/key", { expectedKeyVersion: 0, wrappedKey: envelope(2, 60) }, token),
    ]);
    const statuses = [a.status, b.status].sort();
    assert.deepEqual(statuses, [200, 409]);
    const loser = a.status === 409 ? a : b;
    const stored = await call(h, "GET", "/api/v1/vault/key", undefined, token);
    assert.deepEqual(loser.body.current, { keyVersion: 1, wrappedKey: stored.body.wrappedKey });
    await h.close();
  });
}

test("postgres: a lost key-creation race reads the winner on the transaction's own connection", async () => {
  const real = pglitePool(new PGlite());
  await migrate(real);
  await real.query(`INSERT INTO "user" (id, name, email, kdf) VALUES ('u1', 'u1', 'u1@example.com', '{}')`);
  await real.query("INSERT INTO vault_keys (user_id, key_version, wrapped_key) VALUES ('u1', 1, $1)", [envelope(9, 60)]);
  let held = 0;
  let connections = 0;
  const guarded: SqlPool = {
    async connect() {
      const client = await real.connect();
      held++;
      connections++;
      return { query: client.query, release: () => { held--; client.release(); } };
    },
    query(text, params) {
      if (held > 0) return Promise.reject(new Error("a second connection while the transaction holds the first"));
      return real.query(text, params);
    },
    end: () => real.end(),
  };
  const written = await new PostgresRepository(guarded).createKey("u1", envelope(1, 60));
  assert.deepEqual(written, { ok: false, current: { keyVersion: 1, wrappedKey: envelope(9, 60) } });
  assert.equal(connections, 1);
  assert.equal(held, 0);
  await real.end();
});

test("per-client concurrency, per-client bytes, global caps, and body-read deadlines isolate clients and release reservations", async () => {
  const h = await harness("memory", {
    maxInflightBodyBytes: 120,
    maxInflightClientBytes: 90,
    maxInflightBodies: 3,
    maxInflightPerClient: 2,
    bodyReadTimeoutMs: 5000,
  });
  const slowStream = (chunkBytes: number) => {
    let ctrl!: ReadableStreamDefaultController<Uint8Array>;
    let sent = false;
    let markRead!: () => void;
    const consumed = new Promise<void>((done) => { markRead = done; });
    const stream = new ReadableStream<Uint8Array>({
      start(controller) { ctrl = controller; },
      pull(controller) {
        if (!sent) {
          sent = true;
          controller.enqueue(new Uint8Array(chunkBytes).fill(32));
          return;
        }
        markRead();
      },
    });
    return { stream, ctrl, consumed };
  };
  const postStream = (stream: ReadableStream<Uint8Array>, ip: string) =>
    h.fetch(Object.assign(new Request(`${BASE}/api/auth/sign-in/email`, { method: "POST", headers: { "content-type": "application/json" }, body: stream, duplex: "half" } as RequestInit), { ip }));

  const a1 = slowStream(50);
  const reqA1 = postStream(a1.stream, "198.51.100.1");
  await a1.consumed;

  const aOverBytes = await postStream(slowStream(50).stream, "198.51.100.1");
  assert.equal(aOverBytes.status, 429);
  assert.equal(aOverBytes.headers.get("retry-after"), "1");

  const a2 = slowStream(10);
  const reqA2 = postStream(a2.stream, "198.51.100.1");
  await a2.consumed;

  const aOverSlots = await postStream(slowStream(1).stream, "198.51.100.1");
  assert.equal(aOverSlots.status, 429);

  const b1 = slowStream(10);
  const reqB1 = postStream(b1.stream, "198.51.100.2");
  await b1.consumed;

  const cOverGlobalSlots = await postStream(slowStream(1).stream, "198.51.100.3");
  assert.equal(cOverGlobalSlots.status, 503);

  b1.ctrl.close();
  await reqB1;

  const bOverGlobalBytes = await postStream(slowStream(70).stream, "198.51.100.2");
  assert.equal(bOverGlobalBytes.status, 503);

  a1.ctrl.error(new Error("client dropped"));
  assert.equal((await reqA1).status, 400);
  a2.ctrl.close();
  await reqA2;

  const after = await call(h, "POST", "/api/auth/sign-in/email", { email: "nobody@example.com", password: "x".repeat(43) }, undefined, {}, "198.51.100.1");
  assert.notEqual(after.status, 429);
  assert.notEqual(after.status, 503);
  await h.close();

  const fastTimeout = await harness("memory", { maxInflightPerClient: 1, bodyReadTimeoutMs: 40 });
  const stalled = new ReadableStream<Uint8Array>({ start() {} });
  const timedOut = await fastTimeout.fetch(
    Object.assign(new Request(`${BASE}/api/auth/sign-in/email`, { method: "POST", headers: { "content-type": "application/json" }, body: stalled, duplex: "half" } as RequestInit), { ip: "198.51.100.9" }),
  );
  assert.equal(timedOut.status, 408);
  const recovered = await call(fastTimeout, "POST", "/api/auth/sign-in/email", { email: "nobody@example.com", password: "x".repeat(43) }, undefined, {}, "198.51.100.9");
  assert.notEqual(recovered.status, 408);
  assert.notEqual(recovered.status, 429);
  await fastTimeout.close();
});

test("service code and tests never bypass the type checker with double casts", () => {
  const root = fileURLToPath(new URL("..", import.meta.url));
  const bypass = new RegExp(`as ${"unknown"} as|as ${"never"}\\b`);
  const files = ["src", "test"].flatMap((dir) => readdirSync(`${root}${dir}`).filter((name) => name.endsWith(".ts")).map((name) => `${dir}/${name}`));
  assert.ok(files.includes("test/schema.test.ts") && files.includes("test/verification.test.ts"));
  for (const file of files) assert.doesNotMatch(readFileSync(`${root}${file}`, "utf8"), bypass, file);
});
