import type { SqlDatabase } from "../../lib/sqlDatabase.ts";
import { isSyncableUrl } from "../tabs/tabModels.ts";
import {
  deleteVisitsBefore,
  deleteVisitsEverywhere,
  deleteVisitsFor,
  deleteVisitsSince,
  distinctVisitUrls,
  insertVisit,
  maxVisitId,
  newestVisits,
  searchVisits,
  updateVisit,
  type Visit,
  type VisitTransition,
} from "../store/browserDatabase.ts";
import { summarizeVisits, SUMMARY_LIMIT, SUMMARY_SCAN, type HistoryRow } from "./historySummary.ts";
import { historyWindow, type HistoryWindow } from "./historyWindow.ts";

export type HistoryLog = {
  revision(): number;
  subscribe(onChange: (urls: readonly string[] | null) => void): () => void;
  record(url: string, title: string, transition: VisitTransition, profileSyncId: string | null, at: number): Visit | null;
  amend(visit: Visit, patch: { url?: string; title?: string }): Visit;
  summary(limit?: number, scan?: number): HistoryRow[];
  search(text: string, limit?: number): Visit[];
  pruneBefore(cutoff: number): void;
  clear(since: number | null): void;
  removeVisits(urls: readonly string[], profileSyncId: string | null): void;
  forget(matches: (url: string) => boolean): number;
};

export type HistoryLogLimits = {
  summaryLimit?: number;
  summaryScan?: number;
  onReread?: () => void;
};

const storedText = (text: string) => {
  const end = text.indexOf("\0");
  return end < 0 ? text : text.slice(0, end);
};

export function createHistoryLog(db: SqlDatabase, limits: HistoryLogLimits = {}): HistoryLog {
  const summaryLimit = limits.summaryLimit ?? SUMMARY_LIMIT;
  const summaryScan = limits.summaryScan ?? SUMMARY_SCAN;
  let nextId = maxVisitId(db);
  let revision = 0;
  let window: HistoryWindow | null = null;
  let windowDropped = false;
  let cached: { revision: number; limit: number; scan: number; rows: HistoryRow[] } | null = null;
  const listeners = new Set<(urls: readonly string[] | null) => void>();
  const bump = (urls: readonly string[] | null) => {
    revision += 1;
    for (const listener of listeners) listener(urls);
  };
  const applied = (urls: readonly string[] | null) => {
    if (!urls && window) {
      window = null;
      windowDropped = true;
    }
    bump(urls);
  };
  const resetAfterDelete = () => applied(null);
  const readWindow = () => {
    const read = historyWindow(newestVisits(db, summaryScan), summaryLimit, summaryScan);
    if (windowDropped) {
      windowDropped = false;
      try {
        limits.onReread?.();
      } catch {}
    }
    return read;
  };
  return {
    revision: () => revision,
    subscribe(onChange) {
      listeners.add(onChange);
      return () => {
        listeners.delete(onChange);
      };
    },
    record(url, title, transition, profileSyncId, at) {
      if (!isSyncableUrl(url)) return null;
      nextId += 1;
      const visit: Visit = { id: nextId, url: storedText(url), title: storedText(title), visitedAt: at, profileSyncId, transition };
      insertVisit(db, visit);
      applied(window?.record(visit) ?? null);
      return visit;
    },
    amend(visit, patch) {
      const amended: Visit = {
        ...visit,
        url: patch.url && isSyncableUrl(patch.url) ? storedText(patch.url) : visit.url,
        title: patch.title ? storedText(patch.title) : visit.title,
      };
      if (amended.url === visit.url && amended.title === visit.title) return visit;
      updateVisit(db, amended);
      applied(amended.url === visit.url ? (window?.retitle(amended) ?? null) : null);
      return amended;
    },
    summary(limit = summaryLimit, scan = summaryScan) {
      if (cached && cached.revision === revision && cached.limit === limit && cached.scan === scan) return cached.rows;
      const rows = limit === summaryLimit && scan === summaryScan ? (window ??= readWindow()).rows() : summarizeVisits(newestVisits(db, scan), limit);
      cached = { revision, limit, scan, rows };
      return rows;
    },
    search(text, limit = 200) {
      const query = text.trim();
      return query ? searchVisits(db, query, limit) : newestVisits(db, limit);
    },
    pruneBefore(cutoff) {
      deleteVisitsBefore(db, cutoff);
      resetAfterDelete();
    },
    clear(since) {
      deleteVisitsSince(db, since);
      resetAfterDelete();
    },
    removeVisits(urls, profileSyncId) {
      if (!urls.length) return;
      deleteVisitsFor(db, urls, profileSyncId);
      resetAfterDelete();
    },
    forget(matches) {
      const urls = distinctVisitUrls(db).filter(matches);
      if (!urls.length) return 0;
      deleteVisitsEverywhere(db, urls);
      resetAfterDelete();
      return urls.length;
    },
  };
}
