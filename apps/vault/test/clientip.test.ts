import { test } from "node:test";
import assert from "node:assert/strict";
import { ConfigError, readConfig } from "../src/config.ts";
import { RateLimiter, clientIp } from "../src/security.ts";
import { call, harness, password, signUp } from "./support.ts";

const ENV = { BETTER_AUTH_SECRET: "s".repeat(32), BETTER_AUTH_URL: "https://vault.example", DATABASE_URL: "postgres://x" };
const PRELOGIN_PATH = "/api/v1/prelogin";
const PRELOGIN_BODY = { email: "someone@example.com" };

function from(ip: string | undefined, headers: Record<string, string>) {
  return Object.assign(new Request("http://x/", { headers }), { ip });
}

test("without a configured proxy header the client address is the socket peer, whatever forwarded headers say", () => {
  const spoofed = { "x-forwarded-for": "1.1.1.1, 203.0.113.9", "fly-client-ip": "198.51.100.7" };
  assert.equal(clientIp(from("192.0.2.44", spoofed)), "192.0.2.44");
  assert.equal(clientIp(from(undefined, spoofed)), null);
  assert.equal(clientIp(from("not-an-ip", spoofed)), null);
  assert.equal(readConfig(ENV).clientIpHeader, undefined);
  assert.equal(readConfig({ ...ENV, VAULT_CLIENT_IP_HEADER: "" }).clientIpHeader, undefined);
});

test("a configured proxy header is trusted by its nearest hop, and the socket peer covers a missing or broken header", () => {
  const at = (headers: Record<string, string>) => clientIp(from("10.0.0.2", headers), "fly-client-ip");
  assert.equal(at({ "fly-client-ip": "198.51.100.7", "x-forwarded-for": "1.1.1.1" }), "198.51.100.7");
  assert.equal(at({ "fly-client-ip": "1.1.1.1, 198.51.100.8" }), "198.51.100.8");
  assert.equal(at({ "x-forwarded-for": "1.1.1.1" }), "10.0.0.2");
  assert.equal(at({ "fly-client-ip": "not-an-ip" }), "10.0.0.2");
  assert.equal(readConfig({ ...ENV, VAULT_CLIENT_IP_HEADER: "Fly-Client-IP" }).clientIpHeader, "fly-client-ip");
  assert.throws(() => readConfig({ ...ENV, VAULT_CLIENT_IP_HEADER: "bad header" }), ConfigError);
});

test("the rate limiter never holds more buckets than its cap", () => {
  const clock = { now: 0 };
  const limiter = new RateLimiter(1, 60_000, () => clock.now, 3);
  for (let n = 0; n < 50; n++) limiter.take(`spoofed-${n}`);
  assert.ok(limiter.hits.size <= 3);
  assert.equal(limiter.take("spoofed-49").ok, false);
});

test("an unproxied server ignores spoofed forwarded addresses, so a fresh header per request can't dodge the per-address limit", async () => {
  const h = await harness("memory", { perIpPerMinute: 2 });
  const spoof = (n: number) => ({ "x-forwarded-for": `10.0.0.${n}`, "fly-client-ip": `10.1.0.${n}` });
  assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, spoof(1), "203.0.113.9")).status, 200);
  assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, spoof(2), "203.0.113.9")).status, 200);
  assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, spoof(3), "203.0.113.9")).status, 429);
  assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, spoof(3), "203.0.113.10")).status, 200);
  await h.close();
});

test("a proxied server keys on its configured header and ignores a spoofed x-forwarded-for", async () => {
  const h = await harness("memory", { perIpPerMinute: 2, clientIpHeader: "fly-client-ip" });
  const via = (client: string, n: number) => ({ "fly-client-ip": client, "x-forwarded-for": `10.0.0.${n}` });
  assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, via("198.51.100.1", 1), "172.16.0.1")).status, 200);
  assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, via("198.51.100.1", 2), "172.16.0.1")).status, 200);
  assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, via("198.51.100.1", 3), "172.16.0.1")).status, 429);
  assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, via("198.51.100.2", 3), "172.16.0.1")).status, 200);
  await h.close();
});

test("health checks answer even after an address, or every unknown address, has used up its limit", async () => {
  const h = await harness("memory", { perIpPerMinute: 1 });
  for (const ip of ["203.0.113.9", undefined]) {
    assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, {}, ip)).status, 200);
    assert.equal((await call(h, "POST", PRELOGIN_PATH, PRELOGIN_BODY, undefined, {}, ip)).status, 429);
    for (let n = 0; n < 5; n++) assert.equal((await call(h, "GET", "/healthz", undefined, undefined, {}, ip)).status, 200);
  }
  await h.close();
});

test("Better Auth's sign-in limit follows the socket address on an unproxied server, so spoofed forwarded hops can't reset it", async () => {
  const h = await harness("memory", { authRateLimit: true, perIpPerMinute: 1000 });
  await signUp(h, "victim@example.com");
  let limited = 0;
  for (let n = 0; n < 8; n++) {
    const spoof = { "x-forwarded-for": `10.9.9.${n}`, "fly-client-ip": `10.8.8.${n}` };
    const answer = await call(h, "POST", "/api/auth/sign-in/email", { email: "victim@example.com", password: password("guess") }, undefined, spoof, "203.0.113.66");
    if (answer.status === 429) limited++;
  }
  assert.ok(limited >= 3);
  const victim = await call(h, "POST", "/api/auth/sign-in/email", { email: "victim@example.com", password: password("victim@example.com") }, undefined, {}, "203.0.113.77");
  assert.equal(victim.status, 200);
  await h.close();
});

test("Better Auth's sign-in limit counts each real client separately behind a configured proxy", async () => {
  const h = await harness("memory", { authRateLimit: true, perIpPerMinute: 1000, clientIpHeader: "fly-client-ip" });
  await signUp(h, "victim@example.com");
  let limited = 0;
  for (let n = 0; n < 8; n++) {
    const headers = { "fly-client-ip": "198.51.100.66", "x-forwarded-for": `10.9.9.${n}` };
    const answer = await call(h, "POST", "/api/auth/sign-in/email", { email: "victim@example.com", password: password("guess") }, undefined, headers, "172.16.0.1");
    if (answer.status === 429) limited++;
  }
  assert.ok(limited >= 3);
  const victim = await call(h, "POST", "/api/auth/sign-in/email", { email: "victim@example.com", password: password("victim@example.com") }, undefined, { "fly-client-ip": "198.51.100.77" }, "172.16.0.1");
  assert.equal(victim.status, 200);
  await h.close();
});
