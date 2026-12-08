import { POSTGRES_17_7, SECRETS, SERVICES } from "../shared";

export const deploymentGroupId = "vault";

export const VAULT_URL = "https://vault.ardia.dev";

export const deploy = ({ secret, service }: any) => ({
  services: {
    [SERVICES.vault]: {
      type: "serverless",
      public: true,
      ports: { 3000: { protocol: "http" } },
      rootDirectory: "app",
      dockerfilePath: "Dockerfile",
      minInstances: 2,
      maxInstances: 4,
      env: {
        PGHOST: service(SERVICES.vaultDb).hostname(),
        PGPORT: "5432",
        PGUSER: "vault",
        PGDATABASE: "vault",
        PGPASSWORD: secret(SECRETS.vaultPostgresPassword),
        BETTER_AUTH_SECRET: secret(SECRETS.vaultBetterAuthSecret),
        BETTER_AUTH_URL: VAULT_URL,
        VAULT_DB_POOL: "10",
        VAULT_CLIENT_IP_HEADER: "fly-client-ip",
        VAULT_REQUIRE_EMAIL_VERIFICATION: "1",
        VAULT_VERIFICATION_WEBHOOK: secret(SECRETS.vaultVerificationWebhook),
        VAULT_VERIFICATION_WEBHOOK_TOKEN: secret(SECRETS.vaultVerificationWebhookToken),
      },
    },

    [SERVICES.vaultDb]: {
      type: "server",
      minInstances: 1,
      memory: "1GB",
      ports: { 5432: { protocol: "tcp" } },
      image: POSTGRES_17_7,
      persistentVolumes: { pgdata: { path: "/var/lib/postgresql/data", sizeGb: 10 } },
      env: {
        POSTGRES_USER: "vault",
        POSTGRES_DB: "vault",
        POSTGRES_PASSWORD: secret(SECRETS.vaultPostgresPassword),
        PGDATA: "/var/lib/postgresql/data/pgdata",
      },
    },
  },
});
