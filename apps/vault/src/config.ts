export type Config = {
  port: number;
  host: string;
  databaseUrl: string | undefined;
  secret: string;
  baseURL: string;
  allowedOrigins: string[];
  clientIpHeader: string | undefined;
  poolSize: number;
  migrateOnStart: boolean;
  requireEmailVerification: boolean;
  verificationWebhook: string | undefined;
  verificationWebhookToken: string;
};

export class ConfigError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ConfigError";
  }
}

function origins(raw: string | undefined): string[] {
  return (raw ?? "")
    .split(",")
    .map((origin) => origin.trim())
    .filter((origin) => /^https?:\/\/[^/\s]+$/.test(origin));
}

export function readConfig(env: Record<string, string | undefined>): Config {
  const secret = env.BETTER_AUTH_SECRET ?? "";
  if (secret.length < 32) throw new ConfigError("BETTER_AUTH_SECRET must be at least 32 characters");
  const baseURL = env.BETTER_AUTH_URL ?? "";
  if (!/^https?:\/\/[^/\s]+$/.test(baseURL)) throw new ConfigError("BETTER_AUTH_URL must be an origin like https://vault.ardia.dev");
  if (!env.DATABASE_URL && !env.PGHOST) throw new ConfigError("set DATABASE_URL or PGHOST, PGUSER, PGPASSWORD and PGDATABASE");
  const port = Number(env.PORT ?? "3000");
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new ConfigError("PORT must be a port number");
  const poolSize = Number(env.VAULT_DB_POOL ?? "10");
  const clientIpHeader = env.VAULT_CLIENT_IP_HEADER ? env.VAULT_CLIENT_IP_HEADER.toLowerCase() : undefined;
  if (clientIpHeader !== undefined && !/^[a-z0-9-]{1,64}$/.test(clientIpHeader)) throw new ConfigError("VAULT_CLIENT_IP_HEADER must be a header name like fly-client-ip");
  const requireEmailVerification = ["1", "true"].includes((env.VAULT_REQUIRE_EMAIL_VERIFICATION ?? "").toLowerCase());
  const verificationWebhook = env.VAULT_VERIFICATION_WEBHOOK || undefined;
  if (verificationWebhook && !/^https:\/\/[^\s]+$/.test(verificationWebhook)) throw new ConfigError("VAULT_VERIFICATION_WEBHOOK must be an https URL");
  const verificationWebhookToken = env.VAULT_VERIFICATION_WEBHOOK_TOKEN ?? "";
  if (verificationWebhook && verificationWebhookToken.length < 32) throw new ConfigError("VAULT_VERIFICATION_WEBHOOK_TOKEN must be at least 32 characters");
  if (requireEmailVerification && !verificationWebhook) throw new ConfigError("VAULT_REQUIRE_EMAIL_VERIFICATION needs VAULT_VERIFICATION_WEBHOOK to send the links");
  return {
    port,
    host: env.HOST ?? "0.0.0.0",
    databaseUrl: env.DATABASE_URL || undefined,
    secret,
    baseURL,
    allowedOrigins: origins(env.VAULT_ALLOWED_ORIGINS),
    clientIpHeader,
    poolSize: Number.isInteger(poolSize) && poolSize > 0 && poolSize <= 100 ? poolSize : 10,
    migrateOnStart: env.VAULT_MIGRATE_ON_START !== "0",
    requireEmailVerification,
    verificationWebhook,
    verificationWebhookToken,
  };
}
