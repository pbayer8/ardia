import assert from "node:assert/strict";
import test from "node:test";
import { nodeDatabase } from "../../../test/nodeDatabase.ts";
import { newestVisits, type Visit } from "../store/browserDatabase.ts";
import { migrate } from "../store/schema.ts";
import { createHistoryLog, type HistoryLogLimits } from "./historyLog.ts";
import { summarizeVisits, type HistoryRow } from "./historySummary.ts";

function seeded(seed: number) {
  let state = seed >>> 0;
  const next = () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  return { int: (n: number) => Math.floor(next() * n), chance: (p: number) => next() < p };
}

const URLS = [
  "https://a.example/",
  "https://b.example/page",
  "https://c.example/",
  "https://www.google.com/search?q=cats",
  "https://duckduckgo.com/?q=dogs",
  "https://d.example/x",
  "https://e.example/y",
  "https://www.google.com/search?q=birds",
];

function world(limits: HistoryLogLimits, before: (db: ReturnType<typeof nodeDatabase>) => void = () => undefined) {
  const db = nodeDatabase();
  migrate(db);
  before(db);
  let rereads = 0;
  const log = createHistoryLog(db, { ...limits, onReread: () => (rereads += 1) });
  const fresh = () => summarizeVisits(newestVisits(db, limits.summaryScan!), limits.summaryLimit!);
  return { db, log, fresh, rereads: () => rereads };
}

const changedUrls = (before: readonly HistoryRow[], after: readonly HistoryRow[]) => {
  const byUrl = new Map(before.map((row) => [row.url, row]));
  const changed = new Set<string>();
  for (const row of after) {
    const old = byUrl.get(row.url);
    byUrl.delete(row.url);
    if (!old || JSON.stringify(old) !== JSON.stringify(row)) changed.add(row.url);
  }
  for (const url of byUrl.keys()) changed.add(url);
  return changed;
};

const SHAPES: [limit: number, scan: number][] = [
  [3, 8],
  [5, 5],
  [8, 30],
  [2, 40],
  [1, 1],
  [6, 12],
];

for (const [limit, scan] of SHAPES) {
  test(`the in-place history summary matches a fresh read after random visits, retitles and deletes (limit ${limit}, scan ${scan})`, () => {
    for (let seed = 1; seed <= 25; seed++) {
      const r = seeded(seed * 7919 + limit * 31 + scan);
      const { log, fresh } = world({ summaryLimit: limit, summaryScan: scan });
      const visits: Visit[] = [];
      let clock = 1000;
      let notified: (readonly string[] | null)[] = [];
      log.subscribe((urls) => notified.push(urls));
      let previous = log.summary();
      for (let step = 0; step < 160; step++) {
        const roll = r.int(100);
        if (roll < 55) {
          clock += r.chance(0.1) ? 0 : 1 + r.int(5);
          const at = r.chance(0.04) ? clock - 1 - r.int(20) : clock;
          const visit = log.record(URLS[r.int(URLS.length)]!, r.chance(0.3) ? "" : `T${r.int(4)}`, "link", null, at);
          if (visit) visits.push(visit);
        } else if (roll < 85 && visits.length) {
          const index = r.chance(0.7) ? visits.length - 1 - r.int(Math.min(3, visits.length)) : r.int(visits.length);
          visits[index] = log.amend(visits[index]!, { title: r.chance(0.1) ? "" : `U${r.int(5)}` });
        } else if (roll < 89) {
          log.pruneBefore(clock - r.int(60));
        } else if (roll < 92) {
          log.clear(r.chance(0.5) ? null : clock - r.int(30));
        } else if (roll < 96) {
          log.removeVisits([URLS[r.int(URLS.length)]!], null);
        } else {
          const gone = URLS[r.int(URLS.length)]!;
          log.forget((url) => url === gone);
        }
        const rows = r.chance(0.8) ? log.summary() : null;
        if (!rows) continue;
        assert.deepEqual(rows, fresh(), `seed ${seed} step ${step}`);
        const allNotified = notified.every((urls) => urls !== null);
        if (allNotified) {
          const told = new Set(notified.flatMap((urls) => urls ?? []));
          for (const url of changedUrls(previous, rows)) assert.ok(told.has(url), `seed ${seed} step ${step}: ${url} changed without a notice`);
        }
        if (allNotified) {
          const told = new Set(notified.flatMap((urls) => urls ?? []));
          const before = new Map(previous.map((row) => [row.url, row]));
          for (const row of rows) if (!told.has(row.url) && before.has(row.url)) assert.equal(row, before.get(row.url), `seed ${seed} step ${step}: untouched row ${row.url} was rebuilt`);
        }
        previous = rows;
        notified = [];
      }
    }
  });
}

test("a new log reads the existing history once and then follows visits in place", () => {
  const { log, fresh, rereads } = world({ summaryLimit: 4, summaryScan: 10 }, (db) => {
    const seed = createHistoryLog(db);
    for (let i = 0; i < 25; i++) seed.record(URLS[i % URLS.length]!, i % 3 ? `T${i}` : "", "link", null, 100 + i);
  });
  const first = log.summary();
  assert.deepEqual(first, fresh());
  const visit = log.record("https://a.example/", "", "typed", null, 500)!;
  log.amend(visit, { title: "Late title" });
  assert.deepEqual(log.summary(), fresh());
  assert.equal(log.summary()[0]!.title, "Late title");
  assert.equal(rereads(), 0);
  log.clear(400);
  assert.deepEqual(log.summary(), fresh());
  assert.equal(rereads(), 1);
});

test("visits keep rows they don't touch as the same objects, so search caches keyed on rows still hit", () => {
  const { log } = world({ summaryLimit: 50, summaryScan: 500 });
  for (let i = 0; i < 40; i++) log.record(`https://site${i}.example/`, `Site ${i}`, "link", null, 1000 + i);
  const before = log.summary();
  log.record("https://site3.example/", "Site 3 again", "link", null, 2000);
  const after = log.summary();
  assert.notEqual(after, before);
  assert.equal(after[0]!.url, "https://site3.example/");
  assert.equal(after[0]!.visits, 2);
  const kept = after.slice(1);
  assert.equal(kept.length, 39);
  for (const row of kept) assert.equal(row, before.find((old) => old.url === row.url));
});

test("a visit recorded before the newest one falls back to a fresh read", () => {
  const { log, fresh, rereads } = world({ summaryLimit: 5, summaryScan: 20 });
  log.record("https://a.example/", "A", "link", null, 100);
  log.summary();
  const notices: (readonly string[] | null)[] = [];
  log.subscribe((urls) => notices.push(urls));
  log.record("https://b.example/page", "B", "link", null, 50);
  assert.deepEqual(notices, [null]);
  assert.deepEqual(log.summary(), fresh());
  assert.equal(rereads(), 1);
});

test("a failing re-read count never keeps deleted history in the summary", () => {
  const db = nodeDatabase();
  migrate(db);
  const limits = { summaryLimit: 50, summaryScan: 200 };
  const log = createHistoryLog(db, {
    ...limits,
    onReread: () => {
      throw new Error("preferences are read-only");
    },
  });
  log.record("https://a.example/", "A", "link", null, 100);
  log.record("https://b.example/page", "B", "link", null, 200);
  assert.equal(log.summary().length, 2);
  log.removeVisits(["https://a.example/"], null);
  assert.deepEqual(
    log.summary().map((row) => row.url),
    ["https://b.example/page"],
  );
  assert.deepEqual(log.summary(), summarizeVisits(newestVisits(db, limits.summaryScan), limits.summaryLimit));
});

test("a title or address with a NUL is kept as SQLite stores it, so the summary matches a fresh read", () => {
  const { log, fresh } = world({ summaryLimit: 50, summaryScan: 200 });
  log.summary();
  const visit = log.record("https://a.example/\0tail", "Inbox\0 junk", "link", null, 100)!;
  assert.equal(visit.title, "Inbox");
  assert.equal(visit.url, "https://a.example/");
  log.amend(visit, { title: "Inbox (2)\0 junk" });
  assert.equal(log.summary()[0]!.title, "Inbox (2)");
  assert.deepEqual(log.summary(), fresh());
});

test("repeating a title that is already stored writes nothing and keeps the summary in place", () => {
  const { log, fresh, rereads } = world({ summaryLimit: 50, summaryScan: 200 });
  log.summary();
  let visit = log.record("https://a.example/", "\0suffix", "link", null, 100)!;
  const before = log.summary();
  const revision = log.revision();
  for (let i = 0; i < 5; i++) visit = log.amend(visit, { title: "\0suffix" });
  assert.equal(log.revision(), revision);
  assert.equal(log.summary(), before);
  assert.equal(rereads(), 0);
  assert.deepEqual(log.summary(), fresh());
});
