import { test } from "node:test";
import assert from "node:assert/strict";
import { decoyKdf } from "../src/auth.ts";
import { KDF, SECRET, STORES, call, harness, password, signUp } from "./support.ts";

const VAULT_ROUTES: [string, string, unknown?][] = [
  ["GET", "/api/v1/vault/key"],
  ["PUT", "/api/v1/vault/key", { expectedKeyVersion: 0, wrappedKey: "A".repeat(60) }],
  ["GET", "/api/v1/vault/items?since=0"],
  ["PUT", "/api/v1/vault/items/item-0000000000000001", { kind: "login", expectedVersion: 0, data: "A".repeat(60) }],
  ["DELETE", "/api/v1/vault/items/item-0000000000000001", { version: 1, data: "A".repeat(60) }],
  ["GET", "/api/v1/vault/session"],
  ["POST", "/api/v1/vault/sync", { since: 0, changes: [] }],
  ["GET", "/api/v1/vault/devices"],
  ["DELETE", "/api/v1/vault/devices/abc"],
];

for (const store of STORES) {
  test(`${store}: every vault route answers 401 without a session or with a forged token`, async () => {
    const h = await harness(store);
    for (const [method, path, body] of VAULT_ROUTES) {
      assert.equal((await call(h, method, path, body)).status, 401, `${method} ${path}`);
      assert.equal((await call(h, method, path, body, "forged.token")).status, 401, `${method} ${path} forged`);
    }
    await h.close();
  });

  test(`${store}: sign up needs a strong kdf and a 43-character derived password`, async () => {
    const h = await harness(store);
    const weak = JSON.stringify({ algorithm: "pbkdf2-sha256", iterations: 1000, salt: "AAAAAAAAAAAAAAAAAAAAAA" });
    const refused = await call(h, "POST", "/api/auth/sign-up/email", { email: "a@example.com", password: password("a"), name: "a", kdf: weak });
    assert.equal(refused.status, 400);
    const short = await call(h, "POST", "/api/auth/sign-up/email", { email: "b@example.com", password: "hunter2hunter2", name: "b", kdf: KDF });
    assert.equal(short.status, 400);
    const missing = await call(h, "POST", "/api/auth/sign-up/email", { email: "c@example.com", password: password("c"), name: "c" });
    assert.equal(missing.status, 400);
    const ok = await call(h, "POST", "/api/auth/sign-up/email", { email: "d@example.com", password: password("d"), name: "d", kdf: KDF });
    assert.equal(ok.status, 200);
    assert.ok(ok.headers.get("set-auth-token"));
    assert.equal(ok.body.user.kdf, undefined);
    await h.close();
  });

  test(`${store}: prelogin returns the stored kdf, and a stable decoy for unknown emails`, async () => {
    const h = await harness(store);
    await signUp(h, "known@example.com");
    assert.equal((await call(h, "GET", "/api/v1/prelogin?email=known%40example.com")).status, 404);
    const known = await call(h, "POST", "/api/v1/prelogin", { email: "Known@Example.com" });
    assert.deepEqual(known.body.kdf, JSON.parse(KDF));
    const first = await call(h, "POST", "/api/v1/prelogin", { email: "ghost@example.com" });
    const again = await call(h, "POST", "/api/v1/prelogin", { email: "ghost@example.com" });
    assert.deepEqual(first.body.kdf, again.body.kdf);
    assert.deepEqual(first.body.kdf, decoyKdf(SECRET, "ghost@example.com"));
    assert.equal(first.body.kdf.iterations, 600000);
    assert.notDeepEqual(first.body.kdf, known.body.kdf);
    await h.close();
  });

  test(`${store}: sign in with the derived password returns a working bearer session, the wrong one gets 401`, async () => {
    const h = await harness(store);
    await signUp(h, "e@example.com");
    const wrong = await call(h, "POST", "/api/auth/sign-in/email", { email: "e@example.com", password: password("x") });
    assert.equal(wrong.status, 401);
    const right = await call(h, "POST", "/api/auth/sign-in/email", { email: "e@example.com", password: password("e@example.com") });
    assert.equal(right.status, 200);
    const token = right.headers.get("set-auth-token") as string;
    const session = await call(h, "GET", "/api/v1/vault/session", undefined, token);
    assert.equal(session.body.email, "e@example.com");
    assert.equal((await call(h, "GET", "/api/v1/vault/items", undefined, token)).status, 200);
    await h.close();
  });

  test(`${store}: devices list every session without tokens, and revoking one ends it`, async () => {
    const h = await harness(store);
    const first = await signUp(h, "f@example.com");
    const second = await call(h, "POST", "/api/auth/sign-in/email", { email: "f@example.com", password: password("f@example.com") }, undefined, { "user-agent": "Ardia Cloud Vault" });
    const secondToken = second.headers.get("set-auth-token") as string;
    const listed = await call(h, "GET", "/api/v1/vault/devices", undefined, first.token);
    assert.equal(listed.body.devices.length, 2);
    assert.equal(listed.body.devices.filter((device: { current: boolean }) => device.current).length, 1);
    assert.doesNotMatch(JSON.stringify(listed.body), new RegExp(secondToken.split(".")[0]));
    const other = listed.body.devices.find((device: { current: boolean }) => !device.current);
    assert.equal(other.userAgent, "Ardia Cloud Vault");
    const revoked = await call(h, "DELETE", `/api/v1/vault/devices/${other.id}`, undefined, first.token);
    assert.deepEqual(revoked.body, { revoked: true, current: false });
    assert.equal((await call(h, "GET", "/api/v1/vault/items", undefined, secondToken)).status, 401);
    assert.equal((await call(h, "GET", "/api/v1/vault/items", undefined, first.token)).status, 200);
    assert.equal((await call(h, "DELETE", "/api/v1/vault/devices/not-mine", undefined, first.token)).status, 404);
    await h.close();
  });

  test(`${store}: one user can't see or revoke another user's devices`, async () => {
    const h = await harness(store);
    const alice = await signUp(h, "alice@example.com");
    const bob = await signUp(h, "bob@example.com");
    const bobs = await call(h, "GET", "/api/v1/vault/devices", undefined, bob.token);
    const target = bobs.body.devices[0].id;
    assert.equal((await call(h, "DELETE", `/api/v1/vault/devices/${target}`, undefined, alice.token)).status, 404);
    assert.equal((await call(h, "GET", "/api/v1/vault/items", undefined, bob.token)).status, 200);
    await h.close();
  });

  test(`${store}: signing out ends the bearer session`, async () => {
    const h = await harness(store);
    const user = await signUp(h, "g@example.com");
    const out = await call(h, "POST", "/api/auth/sign-out", {}, user.token);
    assert.equal(out.status, 200);
    assert.equal((await call(h, "GET", "/api/v1/vault/items", undefined, user.token)).status, 401);
    await h.close();
  });
}
