import { pullSettled } from "../fileHealth.ts";
import type { ScopeState } from "../scopeState.ts";
import { loaded } from "./state.ts";
import { liveProfiles } from "./view.ts";

const APP = "app";

export type SendState = "published" | "queued" | "missingSpace" | "oversized";

function recordPublished(state: ScopeState | undefined, key: string): boolean {
  if (!state) return false;
  const record = state.records[key];
  if (!record) return false;
  if (state.outbox.some((op) => op.k === key)) return false;
  if ((state.journal ?? []).some((file) => file.ops.some((op) => op.k === key))) return false;
  if (state.skippedOversized?.[key] === record.h) return false;
  return true;
}

export function companionSendPublished(input: { key: string }): { published: boolean; state: SendState } {
  const c = loaded();
  const key = `send:${input.key}`;
  const queued = c.sends.find((s) => s.key === key);
  if (queued) {
    const state = c.scopes[queued.scope];
    if (recordPublished(state, key)) return { published: true, state: "published" };
    const record = state?.records[key];
    if (record && state?.skippedOversized?.[key] === record.h) {
      return { published: false, state: "oversized" };
    }
    const profileId = queued.scope.startsWith("p:") ? queued.scope.slice(2) : null;
    const appScope = c.scopes[APP];
    if (profileId && c.pulled[APP] && appScope && pullSettled(appScope) && !liveProfiles(appScope).has(profileId)) {
      return { published: false, state: "missingSpace" };
    }
    return { published: false, state: "queued" };
  }
  const published = Object.values(c.scopes).some((state) => recordPublished(state, key));
  return { published, state: published ? "published" : "queued" };
}
