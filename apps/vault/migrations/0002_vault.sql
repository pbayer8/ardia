CREATE TABLE vault_keys (
  user_id text PRIMARY KEY REFERENCES "user" ("id") ON DELETE CASCADE,
  key_version integer NOT NULL CHECK (key_version >= 1),
  wrapped_key text NOT NULL CHECK (length(wrapped_key) BETWEEN 40 AND 512),
  created_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE vault_cursors (
  user_id text PRIMARY KEY REFERENCES "user" ("id") ON DELETE CASCADE,
  revision bigint NOT NULL DEFAULT 0 CHECK (revision >= 0)
);

CREATE TABLE vault_items (
  user_id text NOT NULL REFERENCES "user" ("id") ON DELETE CASCADE,
  item_id text NOT NULL CHECK (item_id ~ '^[A-Za-z0-9_-]{16,64}$'),
  kind text NOT NULL CHECK (kind IN ('login', 'card', 'address', 'note', 'passkey')),
  version integer NOT NULL CHECK (version >= 1),
  revision bigint NOT NULL CHECK (revision >= 1),
  deleted boolean NOT NULL DEFAULT false,
  data text NOT NULL CHECK (length(data) BETWEEN 40 AND 98304),
  updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, item_id)
);

CREATE UNIQUE INDEX vault_items_user_revision_idx ON vault_items (user_id, revision);

CREATE TABLE vault_audit_events (
  id bigserial PRIMARY KEY,
  user_id text NOT NULL REFERENCES "user" ("id") ON DELETE CASCADE,
  event text NOT NULL CHECK (event IN ('key.created', 'key.rotated', 'items.synced', 'device.revoked')),
  item_count integer NOT NULL DEFAULT 0 CHECK (item_count >= 0),
  created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX vault_audit_events_user_idx ON vault_audit_events (user_id, id);

CREATE FUNCTION vault_kdf_write_once() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW."kdf" IS DISTINCT FROM OLD."kdf" THEN
    RAISE EXCEPTION 'an account''s kdf can''t change after sign-up' USING ERRCODE = 'check_violation';
  END IF;
  RETURN NEW;
END
$$;

CREATE TRIGGER user_kdf_write_once BEFORE UPDATE OF "kdf" ON "user" FOR EACH ROW EXECUTE FUNCTION vault_kdf_write_once();
