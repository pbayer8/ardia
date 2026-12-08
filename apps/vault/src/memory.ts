import { MAX_AUDIT_EVENTS, MAX_RESPONSE_BYTES, checkChanges, conflicted, judge, overQuota, storedKind, withinBudget } from "./repository.ts";
import type { Applied, AuditEvent, Change, Envelope, KeyRecord, KeyWrite, Page, Usage, VaultRepository } from "./repository.ts";

export type AuthTables = Record<string, Record<string, unknown>[]>;

export class MemoryRepository implements VaultRepository {
  tables: AuthTables;
  keys = new Map<string, KeyRecord>();
  items = new Map<string, Map<string, Envelope>>();
  cursors = new Map<string, number>();
  events: { userId: string; event: AuditEvent; itemCount: number }[] = [];
  queue: Promise<unknown> = Promise.resolve();
  now: () => number;

  constructor(tables: AuthTables = {}, now: () => number = Date.now) {
    this.tables = tables;
    this.now = now;
  }

  private serial<T>(work: () => T): Promise<T> {
    const next = this.queue.then(work);
    this.queue = next.catch(() => {});
    return next;
  }

  private record(userId: string, event: AuditEvent, itemCount: number): void {
    this.events.push({ userId, event, itemCount });
    const mine = this.events.filter((entry) => entry.userId === userId);
    if (mine.length <= MAX_AUDIT_EVENTS) return;
    const drop = new Set(mine.slice(0, mine.length - MAX_AUDIT_EVENTS));
    this.events = this.events.filter((entry) => !drop.has(entry));
  }

  async kdfForEmail(email: string): Promise<string | null> {
    const kdf = this.tables.user?.find((user) => user.email === email)?.kdf;
    return typeof kdf === "string" ? kdf : null;
  }

  async reclaimUnverified(email: string, olderThan: Date): Promise<boolean> {
    const cutoff = olderThan.getTime();
    const placeholder = this.tables.user?.find((user) => {
      if (user.email !== email || user.emailVerified === true || this.keys.has(String(user.id))) return false;
      const created = user.createdAt instanceof Date ? user.createdAt.getTime() : Date.parse(String(user.createdAt ?? ""));
      return Number.isFinite(created) && created <= cutoff;
    });
    if (!placeholder) return false;
    for (const [model, rows] of Object.entries(this.tables)) {
      this.tables[model] = rows.filter((row) => row !== placeholder && row.userId !== placeholder.id && (model !== "verification" || row.identifier !== email));
    }
    return true;
  }

  async getKey(userId: string): Promise<KeyRecord | null> {
    const found = this.keys.get(userId);
    return found ? { ...found } : null;
  }

  createKey(userId: string, wrappedKey: string): Promise<KeyWrite> {
    return this.serial(() => {
      const current = this.keys.get(userId) ?? null;
      if (current) return { ok: false as const, current: { ...current } };
      this.keys.set(userId, { keyVersion: 1, wrappedKey });
      this.record(userId, "key.created", 0);
      return { ok: true as const, keyVersion: 1 as const };
    });
  }

  async listItems(userId: string, since: number, limit: number, budget = MAX_RESPONSE_BYTES): Promise<Page> {
    const all = [...(this.items.get(userId)?.values() ?? [])].filter((item) => item.revision > since).sort((a, b) => a.revision - b.revision);
    const items = withinBudget(all, limit, budget).map((item) => ({ ...item }));
    return { items, nextRevision: items.length ? items[items.length - 1].revision : since, hasMore: all.length > items.length };
  }

  usage(userId: string): Usage {
    let live = 0;
    let bytes = 0;
    for (const item of this.items.get(userId)?.values() ?? []) {
      if (!item.deleted) live++;
      bytes += item.data.length;
    }
    return { live, bytes };
  }

  applyChanges(userId: string, changes: Change[]): Promise<Applied> {
    checkChanges(changes);
    return this.serial((): Applied => {
      const items = this.items.get(userId) ?? new Map<string, Envelope>();
      const { conflicts, missing } = judge(changes, items);
      if (conflicts.length || missing.length) return conflicted(conflicts, missing);
      if (overQuota(this.usage(userId), changes, items)) return { ok: false, reason: "quota" };
      let revision = this.cursors.get(userId) ?? 0;
      const applied = changes.map((change) => {
        revision += 1;
        const envelope: Envelope = {
          id: change.id,
          kind: storedKind(change, items.get(change.id)),
          version: change.expectedVersion + 1,
          revision,
          deleted: change.deleted,
          data: change.data,
          updatedAt: new Date(this.now()).toISOString(),
        };
        items.set(change.id, envelope);
        return { ...envelope };
      });
      this.items.set(userId, items);
      this.cursors.set(userId, revision);
      this.record(userId, "items.synced", applied.length);
      return { ok: true, applied };
    });
  }

  async audit(userId: string, event: AuditEvent, itemCount: number): Promise<void> {
    this.record(userId, event, itemCount);
  }
}
