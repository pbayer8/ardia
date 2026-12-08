import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith(".") && !/\.\w+$/.test(specifier)) return nextResolve(`${specifier}.ts`, context);
    return nextResolve(specifier, context);
  },
});

const { SECRETS, SERVICES } = await import("../../shared.ts");
const { deploy } = await import("../hexclave.deploy.ts");
const { ConfigError, readConfig } = await import("../../../apps/vault/src/config.ts");

const SAMPLE = {
  [SECRETS.vaultBetterAuthSecret]: "b".repeat(64),
  [SECRETS.vaultPostgresPassword]: "p".repeat(32),
  [SECRETS.vaultVerificationWebhook]: "https://mail.internal.example/send",
  [SECRETS.vaultVerificationWebhookToken]: "t".repeat(48),
};

function envWith(values) {
  const config = deploy({
    secret: (name) => ({ secret: name }),
    service: (name) => ({ hostname: () => `${name}.internal` }),
  });
  const env = config.services[SERVICES.vault].env;
  return Object.fromEntries(Object.entries(env).map(([name, value]) => [name, typeof value === "object" ? values[value.secret] : value]));
}

test("the production vault requires email verification and reads its mail relay from Hexclave secrets", () => {
  const config = deploy({ secret: (name) => `secret:${name}`, service: (name) => ({ hostname: () => name }) });
  const env = config.services[SERVICES.vault].env;
  assert.equal(env.VAULT_REQUIRE_EMAIL_VERIFICATION, "1");
  assert.equal(env.VAULT_VERIFICATION_WEBHOOK, `secret:${SECRETS.vaultVerificationWebhook}`);
  assert.equal(env.VAULT_VERIFICATION_WEBHOOK_TOKEN, `secret:${SECRETS.vaultVerificationWebhookToken}`);
  assert.equal(SECRETS.vaultVerificationWebhook, "VAULT_VERIFICATION_WEBHOOK");
  assert.equal(SECRETS.vaultVerificationWebhookToken, "VAULT_VERIFICATION_WEBHOOK_TOKEN");
});

test("the deployed environment passes the service's own config check with verification on", () => {
  const config = readConfig(envWith(SAMPLE));
  assert.equal(config.requireEmailVerification, true);
  assert.equal(config.verificationWebhook, SAMPLE[SECRETS.vaultVerificationWebhook]);
  assert.equal(config.baseURL, "https://vault.ardia.dev");
  assert.equal(config.clientIpHeader, "fly-client-ip");
});

test("the deployed service refuses to start without the mail relay secrets", () => {
  const missing = { ...SAMPLE, [SECRETS.vaultVerificationWebhook]: undefined, [SECRETS.vaultVerificationWebhookToken]: undefined };
  assert.throws(() => readConfig(envWith(missing)), ConfigError);
  assert.throws(() => readConfig(envWith({ ...SAMPLE, [SECRETS.vaultVerificationWebhookToken]: "short" })), ConfigError);
});
