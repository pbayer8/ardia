import type { Visit } from "../store/browserDatabase.ts";
import type { HistoryRow } from "./historySummary.ts";

type Page = {
  url: string;
  title: string;
  visits: number;
  titledVisits: number;
  lastVisit: number;
  newest: WindowVisit;
  shown: boolean;
  row: HistoryRow | null;
};

type WindowVisit = { id: number; page: Page; titled: boolean };

export type HistoryWindow = {
  rows(): HistoryRow[];
  record(visit: Visit): readonly string[] | null;
  retitle(visit: Visit): readonly string[] | null;
};

const COMPACT_AFTER = 4096;

export function historyWindow(newestFirst: readonly Visit[], limit: number, scan: number): HistoryWindow {
  const shown = new Map<string, Page>();
  const hidden = new Map<string, Page>();
  let visits: WindowVisit[] = [];
  let oldest = 0;
  let newestAt = -Infinity;
  let newestId = -Infinity;

  const pageOf = (url: string) => shown.get(url) ?? hidden.get(url);

  const add = (visit: Visit, page: Page | undefined): WindowVisit => {
    const titled = visit.title !== "";
    if (page) {
      page.visits += 1;
      if (titled) page.titledVisits += 1;
      if (!page.title) page.title = visit.title;
      page.row = null;
      return { id: visit.id, page, titled };
    }
    const entry = { id: visit.id, titled } as WindowVisit;
    entry.page = { url: visit.url, title: visit.title, visits: 1, titledVisits: titled ? 1 : 0, lastVisit: visit.visitedAt, newest: entry, shown: false, row: null };
    return entry;
  };

  const newestPages: Page[] = [];
  const oldestFirst: WindowVisit[] = [];
  const pages = new Map<string, Page>();
  for (const visit of newestFirst.slice(0, scan)) {
    const known = pages.get(visit.url);
    const entry = add(visit, known);
    if (!known) {
      pages.set(visit.url, entry.page);
      newestPages.push(entry.page);
    }
    oldestFirst.push(entry);
  }
  visits = oldestFirst.reverse();
  for (let i = newestPages.length - 1; i >= 0; i--) {
    const page = newestPages[i]!;
    page.shown = i < limit;
    (page.shown ? shown : hidden).set(page.url, page);
  }
  if (newestFirst.length) {
    newestAt = newestFirst[0]!.visitedAt;
    newestId = newestFirst[0]!.id;
  }

  const showNewest = (page: Page, touched: string[]) => {
    (page.shown ? shown : hidden).delete(page.url);
    page.shown = true;
    shown.set(page.url, page);
    if (shown.size <= limit) return;
    const pushedOut = shown.values().next().value!;
    shown.delete(pushedOut.url);
    pushedOut.shown = false;
    hidden.set(pushedOut.url, pushedOut);
    touched.push(pushedOut.url);
  };

  const evictOldest = (touched: string[]) => {
    const evicted = visits[oldest]!;
    oldest += 1;
    const page = evicted.page;
    page.visits -= 1;
    if (evicted.titled) page.titledVisits -= 1;
    if (page.titledVisits === 0) page.title = "";
    page.row = null;
    if (page.visits === 0) (page.shown ? shown : hidden).delete(page.url);
    if (page.shown) touched.push(page.url);
    if (oldest > COMPACT_AFTER && oldest * 2 > visits.length) {
      visits = visits.slice(oldest);
      oldest = 0;
    }
  };

  return {
    rows() {
      const rows: HistoryRow[] = [];
      for (const page of shown.values()) {
        page.row ??= { url: page.url, title: page.title, favicon: null, visits: page.visits, lastVisit: page.lastVisit };
        rows.push(page.row);
      }
      return rows.reverse();
    },
    record(visit) {
      if (visit.visitedAt < newestAt || visit.id <= newestId) return null;
      newestAt = visit.visitedAt;
      newestId = visit.id;
      const touched = [visit.url];
      const known = pageOf(visit.url);
      const entry = add(visit, known);
      const page = entry.page;
      if (known) {
        if (entry.titled) page.title = visit.title;
        page.lastVisit = visit.visitedAt;
        page.newest = entry;
      }
      visits.push(entry);
      showNewest(page, touched);
      if (visits.length - oldest > scan) evictOldest(touched);
      return touched;
    },
    retitle(visit) {
      const page = pageOf(visit.url);
      if (!page || page.newest.id !== visit.id || visit.title === "") return null;
      if (!page.newest.titled) {
        page.newest.titled = true;
        page.titledVisits += 1;
      }
      page.title = visit.title;
      page.row = null;
      return [visit.url];
    },
  };
}
