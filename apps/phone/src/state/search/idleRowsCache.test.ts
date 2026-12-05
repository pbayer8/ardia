import assert from "node:assert/strict";
import test from "node:test";
import { nodeDatabase } from "../../../test/nodeDatabase.ts";
import { createHistoryLog, type HistoryLogLimits } from "../history/historyLog.ts";
import { migrate } from "../store/schema.ts";
import { createIdleRowsCache, IDLE_SCOPES_KEPT } from "./idleRowsCache.ts";
import { idleRows, searchEngineRevision, setSearchEngine, whenSearchEngineChanges } from "./omnibox.ts";
import { recentSearches } from "./sources.ts";

function fakeSignal() {
  const listeners = new Set<() => void>();
  return {
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    emit: () => {
      for (const listener of listeners) listener();
    },
    count: () => listeners.size,
  };
}

function harness(limits: HistoryLogLimits = {}) {
  const db = nodeDatabase();
  migrate(db);
  const log = createHistoryLog(db, limits);
  const sync = fakeSignal();
  const tabs = fakeSignal();
  let scope = "false:home:";
  let syncRevision = 0;
  let builds = 0;
  const cache = createIdleRowsCache({
    history: () => log,
    scope: () => scope,
    syncRevision: () => syncRevision,
    engineRevision: searchEngineRevision,
    subscribeSync: sync.subscribe,
    subscribeTabs: tabs.subscribe,
    subscribeEngine: whenSearchEngineChanges,
    buildRows: () => {
      builds += 1;
      return idleRows(recentSearches(log.summary()));
    },
  });
  return {
    log,
    sync,
    tabs,
    cache,
    setScope: (next: string) => {
      scope = next;
      tabs.emit();
    },
    bumpSync: () => {
      syncRevision += 1;
      sync.emit();
    },
    builds: () => builds,
  };
}

test("recording a search notifies waiting rows with the new key already visible and updates the cached rows", () => {
  const world = harness();
  const initialKey = world.cache.preparedKey(null);
  assert.deepEqual(world.cache.preparedRows(null), []);
  assert.equal(world.builds(), 1);
  assert.equal(world.cache.isCurrent(), true);

  const seenKeys: string[] = [];
  const stop = world.cache.subscribe(() => {
    seenKeys.push(world.cache.preparedKey(null));
  });
  try {
    world.log.record("https://www.google.com/search?q=otters", "otters", "typed", null, 10);
    assert.equal(seenKeys.length, 1);
    assert.notEqual(seenKeys[0], initialKey, "key already advanced before the subscriber ran");
    assert.equal(world.cache.isCurrent(), false);
    const rows = world.cache.preparedRows(null);
    assert.deepEqual(
      rows.map((row) => (row.kind === "query" ? row.query : row.title)),
      ["otters"],
    );
    assert.equal(world.builds(), 2);
    assert.equal(world.cache.isCurrent(), true);
  } finally {
    stop();
  }
});

test("ordinary visits within the summary window and title amendments keep cached waiting rows untouched", () => {
  const world = harness();
  world.log.record("https://www.google.com/search?q=otters", "otters", "typed", null, 10);
  const keyBefore = world.cache.preparedKey(null);
  assert.deepEqual(
    world.cache.preparedRows(null).map((row) => (row.kind === "query" ? row.query : row.title)),
    ["otters"],
  );
  const buildsBefore = world.builds();

  let notifications = 0;
  const stop = world.cache.subscribe(() => {
    notifications += 1;
  });
  try {
    const visit = world.log.record("https://example.com/article", "Example", "link", null, 20)!;
    world.log.amend(visit, { title: "Example Article" });
    assert.equal(notifications, 0);
    assert.equal(world.cache.preparedKey(null), keyBefore);
    assert.equal(world.cache.isCurrent(), true);
    assert.equal(world.cache.preparedRows(null).length, 1);
    assert.equal(world.builds(), buildsBefore);

    world.log.amend(visit, { url: "https://www.google.com/search?q=seals" });
    assert.equal(notifications, 1);
    assert.notEqual(world.cache.preparedKey(null), keyBefore);
    assert.deepEqual(
      world.cache.preparedRows(null).map((row) => (row.kind === "query" ? row.query : row.title)),
      ["seals", "otters"],
    );
  } finally {
    stop();
  }
});

test("forgetting, removing, pruning, and clearing history invalidate waiting rows", () => {
  const world = harness();
  world.log.record("https://www.google.com/search?q=otters", "otters", "typed", null, 10);
  world.log.record("https://www.google.com/search?q=seals", "seals", "typed", null, 20);
  world.log.record("https://www.google.com/search?q=whales", "whales", "typed", null, 30);
  assert.deepEqual(
    world.cache.preparedRows(null).map((row) => (row.kind === "query" ? row.query : row.title)),
    ["whales", "seals", "otters"],
  );

  let notifications = 0;
  const stop = world.cache.subscribe(() => {
    notifications += 1;
  });
  try {
    world.log.forget((url) => url.includes("seals"));
    assert.equal(notifications, 1);
    assert.deepEqual(
      world.cache.preparedRows(null).map((row) => (row.kind === "query" ? row.query : row.title)),
      ["whales", "otters"],
    );

    world.log.pruneBefore(25);
    assert.equal(notifications, 2);
    assert.deepEqual(
      world.cache.preparedRows(null).map((row) => (row.kind === "query" ? row.query : row.title)),
      ["whales"],
    );

    world.log.removeVisits(["https://www.google.com/search?q=whales"], null);
    assert.equal(notifications, 3);
    assert.deepEqual(world.cache.preparedRows(null), []);

    world.log.record("https://www.google.com/search?q=dolphins", "dolphins", "typed", null, 40);
    assert.equal(notifications, 4);
    assert.equal(world.cache.preparedRows(null).length, 1);

    world.log.clear(null);
    assert.equal(notifications, 5);
    assert.deepEqual(world.cache.preparedRows(null), []);
  } finally {
    stop();
  }
});

test("an ordinary visit that evicts an old search past the summary row limit invalidates cached waiting rows", () => {
  const world = harness({ summaryLimit: 3, summaryScan: 10 });
  world.log.record("https://www.google.com/search?q=otters", "otters", "typed", null, 1);
  world.log.record("https://one.example/", "One", "link", null, 2);
  world.log.record("https://two.example/", "Two", "link", null, 3);
  const keyBefore = world.cache.preparedKey(null);
  assert.deepEqual(
    world.cache.preparedRows(null).map((row) => (row.kind === "query" ? row.query : row.title)),
    ["otters"],
  );

  let notifications = 0;
  const stop = world.cache.subscribe(() => {
    notifications += 1;
  });
  try {
    world.log.record("https://three.example/", "Three", "link", null, 4);
    assert.equal(notifications, 1);
    assert.notEqual(world.cache.preparedKey(null), keyBefore);
    assert.equal(world.cache.isCurrent(), false);
    assert.deepEqual(world.cache.preparedRows(null), []);
  } finally {
    stop();
  }
});

test("an ordinary revisit that pushes an old search past the summary scan limit invalidates cached waiting rows while title edits do not", () => {
  const world = harness({ summaryLimit: 10, summaryScan: 4 });
  world.log.record("https://www.google.com/search?q=seals", "seals", "typed", null, 1);
  world.log.record("https://same.example/", "Same", "link", null, 2);
  world.log.record("https://same.example/", "Same", "link", null, 3);
  const latest = world.log.record("https://same.example/", "Same", "link", null, 4)!;
  const keyBefore = world.cache.preparedKey(null);
  assert.deepEqual(
    world.cache.preparedRows(null).map((row) => (row.kind === "query" ? row.query : row.title)),
    ["seals"],
  );

  let notifications = 0;
  const stop = world.cache.subscribe(() => {
    notifications += 1;
  });
  try {
    world.log.amend(latest, { title: "Same Updated" });
    assert.equal(notifications, 0);
    assert.equal(world.cache.preparedKey(null), keyBefore);

    world.log.record("https://same.example/", "Same", "link", null, 5);
    assert.equal(notifications, 1);
    assert.notEqual(world.cache.preparedKey(null), keyBefore);
    assert.deepEqual(world.cache.preparedRows(null), []);
  } finally {
    stop();
  }
});

test("sync, scope, and search engine changes notify waiting rows, rewrite cached press rows, and cap stored scopes", () => {
  setSearchEngine("google");
  const world = harness();
  world.log.record("https://www.google.com/search?q=otters", "otters", "typed", null, 10);
  const initialRows = world.cache.preparedRows(null);
  assert.equal(initialRows[0]?.kind, "query");
  assert.match(initialRows[0]!.url, /google\.com/);

  let notifications = 0;
  const stop = world.cache.subscribe(() => {
    notifications += 1;
  });
  try {
    const beforeSync = world.cache.preparedKey(null);
    world.bumpSync();
    assert.equal(notifications, 1);
    assert.notEqual(world.cache.preparedKey(null), beforeSync);

    const beforeScope = world.cache.preparedKey(null);
    world.setScope("false:work:");
    assert.equal(notifications, 2);
    assert.notEqual(world.cache.preparedKey(null), beforeScope);
    world.cache.preparedRows(null);

    setSearchEngine("duckduckgo");
    assert.equal(notifications, 3);
    const pressRows = world.cache.cachedRows();
    assert.equal(pressRows[0]?.kind, "query");
    assert.match(pressRows[0]!.url, /duckduckgo\.com/);

    for (let i = 0; i <= IDLE_SCOPES_KEPT; i += 1) {
      world.setScope(`false:space-${i}:`);
      world.cache.preparedRows(null);
    }
    world.setScope("false:space-0:");
    assert.equal(world.cache.hasScope(), false);
  } finally {
    stop();
    setSearchEngine("google");
  }
});

test("unsubscribing removes every listener from history, sync, tabs, and the search engine", () => {
  setSearchEngine("google");
  const world = harness();
  let notifications = 0;
  const stop = world.cache.subscribe(() => {
    notifications += 1;
  });
  assert.equal(world.sync.count(), 1);
  assert.equal(world.tabs.count(), 1);

  stop();
  assert.equal(world.sync.count(), 0);
  assert.equal(world.tabs.count(), 0);

  try {
    world.log.record("https://www.google.com/search?q=otters", "otters", "typed", null, 10);
    world.log.clear(null);
    world.bumpSync();
    world.setScope("true:home:");
    setSearchEngine("bing");
    assert.equal(notifications, 0);
  } finally {
    setSearchEngine("google");
  }
});
