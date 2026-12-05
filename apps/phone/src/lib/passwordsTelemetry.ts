import { PASSWORDS_MIRRORED_BUCKETS } from "./passwords.ts";

export const PASSWORDS_COUNTED = ["autofill_fills_suggestion", "autofill_fills_list", "autofill_auth_cancelled", "autofill_auth_failed", "passwords_open_failed", "passwords_store_failed", "passwords_save_offered", "passwords_saved", "passwords_updated", "passwords_save_never", "passwords_save_failed"] as const;

export const PASSWORDS_LAUNCH_FIELDS = {
  passwords_mirrored_bucket: { kind: "enum", values: PASSWORDS_MIRRORED_BUCKETS, onlyWhereOffered: true },
  autofill_provider_enabled: { kind: "flag", onlyWhereOffered: true },
} as const;
