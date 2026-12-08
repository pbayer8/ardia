import assert from "node:assert/strict";
import { test } from "node:test";
import { canonical } from "../canon.ts";
import { Clock } from "../hlc.ts";
import { compact, syncScope, visible } from "../scope.ts";
import { emptyScope, type Adapter, type SyncRecord, type Listing, type LogFile, type ScopeState, type Transport } from "../scopeState.ts";
import { companionAcknowledge, companionAddBookmark, companionRemoveBookmark, companionRemovalsDone, companionSend, runCompanionCycle, type CycleInput } from "./cycle.ts";
import { companionSendPublished } from "./sendState.ts";
import { companionSaveLogin } from "./saves.ts";
import { companionChangeFolder, companionForgetView, companionLoad, companionUnload, loaded, type CompanionState, type Host } from "./state.ts";
import { escapedBytes, fillableOrigin, INDEX_HEADER_BYTES, LONGEST_OWNER_ESCAPED_BYTES, LONGEST_PROFILE_ESCAPED_BYTES, LONGEST_SEALED, LONGEST_USERNAME, MOST_INDEX_BYTES, MOST_LOGIN_BYTES, MOST_LOGINS, ROW_OVERHEAD } from "./logins.ts";
import { buildView, type ViewBookmark } from "./view.ts";
import type { LocalTab, LocalVisit } from "./adapters.ts";

const DAY = 86_400_000;
const START = Date.UTC(2026, 9, 1);
const PHONE = "phone0000000000000000000000";
const MAC = "mac00000000000000000000000";

type Entry = { payload: string; partial?: boolean };

class Folder {
  scopes = new Map<string, Map<string, Entry>>();
  counter = 0;
  now = START;
  chain = true;
  scope(name: string) {
    let s = this.scopes.get(name);
    if (!s) this.scopes.set(name, (s = new Map()));
    return s;
  }
  listing(scope: string, known: string[]): Listing {
    const listing: Listing = { files: [], pending: [], damaged: [], present: [] };
    for (const [id, e] of this.scope(scope)) {
      listing.present.push(id);
      if (known.includes(id)) continue;
      if (e.partial) listing.damaged.push({ id, age: 0 });
      else listing.files.push({ id, payload: e.payload });
    }
    return listing;
  }
  add(scope: string, payload: string, partial = false) {
    const id = `f${String(++this.counter).padStart(4, "0")}`;
    this.scope(scope).set(id, { payload, partial });
    return id;
  }
  transport(): Transport {
    return {
      write: async (scope, payload) => this.add(scope, payload),
      read: async (scope, known) => this.listing(scope, known),
      remove: async (scope, ids) => {
        for (const id of ids) this.scope(scope).delete(id);
      },
    };
  }
  logs(device: string): LogFile[] {
    const out: LogFile[] = [];
    for (const scope of this.scopes.values()) {
      for (const e of scope.values()) {
        const file = JSON.parse(e.payload) as LogFile;
        if (file.kind === "log" && file.device === device) out.push(file);
      }
    }
    return out;
  }
  fileCount() {
    return [...this.scopes.values()].reduce((n, s) => n + s.size, 0);
  }
}

type HistoryEntry = { t: string; vt: number[] };

class Mac {
  scopes: Record<string, ScopeState> = {};
  store: Record<string, Map<string, unknown>> = {};
  history: Record<string, Map<string, HistoryEntry>> = {};
  clock: Clock;
  readonly folder: Folder;
  readonly id: string;
  constructor(folder: Folder, id = MAC) {
    this.folder = folder;
    this.id = id;
    this.clock = new Clock(id, null, () => folder.now);
  }
  put(scope: string, key: string, value: unknown) {
    (this.store[scope] ??= new Map()).set(key, value);
  }
  remove(scope: string, key: string) {
    this.store[scope]?.delete(key);
  }
  visit(scope: string, url: string, title: string, at: number) {
    const map = (this.history[scope] ??= new Map());
    const e = map.get(url) ?? { t: title, vt: [] };
    e.vt = [...e.vt, at].sort((a, z) => a - z).slice(-50);
    e.t = title;
    map.set(url, e);
  }
  adapters(scope: string): Adapter[] {
    const store = (this.store[scope] ??= new Map());
    const history = (this.history[scope] ??= new Map());
    return [
      {
        prefix: "h:",
        extract: (base) => {
          const values = new Map<string, unknown>();
          for (const [url, e] of history) {
            const key = `h:${url}`;
            const local = { t: e.t, n: e.vt.length, vt: e.vt };
            const known = base(key) as { vt: number[] } | undefined;
            const edited = !known || local.vt.some((t) => !known.vt.some((k) => Math.abs(k - t) <= 1));
            values.set(key, edited ? local : known);
          }
          return { values };
        },
        editedAt: (v) => Math.max(...(v as { vt: number[] }).vt),
        apply: (view, changed) => {
          for (const key of changed) {
            const url = key.slice(2);
            const v = view.get(key) as { t: string; vt: number[] } | undefined;
            if (!v) {
              history.delete(url);
              continue;
            }
            const have = history.get(url)?.vt ?? [];
            const fresh = v.vt.filter((t) => !have.some((h) => Math.abs(h - t) <= 1));
            history.set(url, { t: v.t, vt: [...have, ...fresh].sort((a, z) => a - z).slice(-50) });
          }
        },
      },
      {
        prefix: "",
        extract: () => ({ values: new Map(store), ignore: (k) => k.startsWith("h:") }),
        apply: (view, changed) => {
          for (const key of changed) {
            if (key.startsWith("h:")) continue;
            if (view.has(key)) store.set(key, view.get(key));
            else store.delete(key);
          }
        },
      },
    ];
  }
  async sync(scopes: string[] = Object.keys({ app: 1, ...this.store, ...this.history })) {
    for (const scope of scopes) {
      await syncScope({
        scope,
        state: (this.scopes[scope] ??= emptyScope()),
        transport: this.folder.transport(),
        adapters: this.adapters(scope),
        clock: this.clock,
        device: this.id,
        now: () => this.folder.now,
      });
    }
  }
}

class Phone {
  stateJSON: string | null = null;
  journal: Record<string, LogFile[]> = {};
  failWrite: "before" | "after" | null = null;
  removed: string[] = [];
  tabs: LocalTab[] = [];
  visits: LocalVisit[] = [];
  name = "iPhone";
  readonly folder: Folder;
  readonly id: string;
  constructor(folder: Folder, id = PHONE) {
    this.folder = folder;
    this.id = id;
  }
  host(): Host {
    return {
      chainStatus: () => (this.folder.chain ? "ok" : "missing"),
      read: (scope, known) => JSON.stringify(this.folder.listing(scope, JSON.parse(known) as string[])),
      write: (scope, payload) => {
        if (this.failWrite === "before") throw new Error("disk full");
        const id = this.folder.add(scope, payload);
        if (this.failWrite === "after") throw new Error("crashed after the move");
        return id;
      },
      remove: (_scope, ids) => {
        this.removed.push(...(JSON.parse(ids) as string[]));
        return "";
      },
      persistJournal: (scope, batches) => {
        const list = (this.journal[scope] ??= []);
        for (const f of (JSON.parse(batches) as string[]).map((raw) => JSON.parse(raw) as LogFile)) if (!list.some((x) => x.seq === f.seq)) list.push(f);
        return "ok";
      },
      saveState: (json, seqs) => {
        this.stateJSON = json;
        const saved = JSON.parse(seqs) as Record<string, number>;
        for (const [scope, list] of Object.entries(this.journal)) {
          const left = list.filter((f) => f.seq > (saved[scope] ?? 0));
          if (left.length) this.journal[scope] = left;
          else delete this.journal[scope];
        }
        return "ok";
      },
    };
  }
  launch() {
    (globalThis as { __host?: Host }).__host = this.host();
    companionLoad({ device: this.id, state: this.stateJSON ? (JSON.parse(this.stateJSON) as CompanionState) : null, journal: this.journal, fresh: !this.stateJSON });
    return this;
  }
  cycle(extra: Partial<CycleInput> = {}) {
    (globalThis as { __host?: Host }).__host = this.host();
    return runCompanionCycle({ name: this.name, now: this.folder.now, tabs: this.tabs, visits: this.visits, ...extra });
  }
  state(): CompanionState {
    return JSON.parse(this.stateJSON!) as CompanionState;
  }
}

const P1 = "profile1default000000000000";
const P2 = "profile2work0000000000000000";
const P3 = "profile3school00000000000000";
const s1 = `p:${P1}`;
const s2 = `p:${P2}`;
const s3 = `p:${P3}`;

function seedMac(mac: Mac) {
  mac.put("app", `dev:${MAC}`, { n: "MacBook Pro" });
  mac.put("app", `prof:${P1}`, { n: "Personal", c: "blue", i: null, d: true });
  mac.put("app", `prof:${P2}`, { n: "Work", c: "green", i: "briefcase" });
  mac.put("app", `prof:${P3}`, { n: "School", c: "pink", i: null });
  mac.put("app", `share:${P3}`, { o: P1 });
  mac.put("app", `pth:${P1}`, { t: { stops: [{ color: { r: 1, g: 0.5, b: 0, a: 1 }, x: 0, y: 0 }, { color: { r: 0, g: 0, b: 1, a: 0.5 }, x: 1, y: 1 }], intensity: 0.6, grain: 0, texture: "grain", translucency: 1, mode: "auto" } });
  mac.put("app", `pth:${P1}:angle`, { a: 45 });
  mac.put("app", "set:searchEngine", { v: "duckduckgo" });
  mac.put("app", "set:customSearchUrl", { v: "" });
  mac.put("app", "set:customSearchEngines", { v: [{ id: "c1", name: "Docs", keyword: "docs", url: "https://docs.example/?q=%s" }] });
  mac.put("app", "set:appearance", { v: "dark" });
  mac.put("app", "set:interfaceStyle", { v: "classic" });
  mac.put("app", "set:shortcuts", { v: { newTab: "cmd+t" } });
  mac.put(s1, `tabs:${MAC}`, { n: "MacBook Pro", tabs: [{ u: "https://news.example/", t: "News" }, { u: "https://mail.example/", t: "Mail" }] });
  mac.put(s1, "pin:t:t1", { g: null, u: "https://calendar.example/", t: null, i: null, ti: "Calendar", pos: "1" });
  mac.put(s1, "pin:t:t2", { g: null, u: "https://a.example/", t: "A", i: null, ti: "A page", pos: "2" });
  mac.put(s1, "pin:t:t3", { g: null, u: "https://b.example/", t: null, i: "star", ti: "B page", pos: "3" });
  mac.put(s1, "tilefold:t2", { f: "F" });
  mac.put(s1, "tilefold:t3", { f: "F" });
  mac.put(s1, "tilefold:n:F", { n: "Reading" });
  mac.put(s1, "pin:t:r1", { g: null, u: "https://r1.example/", t: null, i: null, ti: "Row one", pos: "4" });
  mac.put(s1, "pin:t:r2", { g: null, u: "https://r2.example/", t: null, i: null, ti: "Row two", pos: "5" });
  mac.put(s1, "pinrow:r1", 1);
  mac.put(s1, "pinrow:r2", 1);
  mac.put(s1, "pinrow:t1", 0);
  mac.put(s1, "pin:g:G1", { n: "Projects", i: null, c: "blue", pos: "6" });
  mac.put(s1, "pin:t:m1", { g: "G1", u: "https://m1.example/", t: null, i: null, ti: "Member one", pos: "1" });
  mac.put(s1, "pin:t:m2", { g: "G1", u: "https://m2.example/", t: null, i: null, ti: "Member two", pos: "2" });
  mac.put(s1, "pinn:g:N1", { n: "Sub", i: null, c: "red", p: "G1" });
  mac.put(s1, "pinn:t:m2", { g: "N1" });
  mac.put(s1, "pord:g:G1", { a: "r1" });
  mac.put(s1, "bm:f1", { k: "f", p: "bar", t: "Work", a: 1, pos: "1" });
  mac.put(s1, "bm:b1", { k: "u", p: "f1", t: "Docs", u: "https://docs.example/", a: 2, pos: "2" });
  mac.put(s1, "bm:b0", { k: "u", p: "f1", t: "Wiki", u: "https://wiki.example/", a: 3, pos: "1" });
  mac.put(s1, "bm:orphan", { k: "u", p: "gone", t: "Orphan", u: "https://orphan.example/", a: 4, pos: "5" });
  mac.put(s1, "bm:c1", { k: "f", p: "c2", t: "Loop A", a: 5, pos: "1" });
  mac.put(s1, "bm:c2", { k: "f", p: "c1", t: "Loop B", a: 6, pos: "1" });
  mac.put(s1, "bm:legacy", { k: "u", p: "bar", t: "Game", u: "netnyahoo://yahu", a: 7, pos: "2" });
  mac.put(s1, "pws:https://bank.example\nluke", { o: "https://bank.example", u: "luke", s: "c2VhbGVkLWxvZ2lu" });
  mac.put(s1, "ext:abc", { on: true, inc: false, pin: true });
  mac.visit(s1, "https://read.example/", "Reading", START - 2 * DAY);
  mac.put(s2, `tabs:${MAC}`, { n: "MacBook Pro", tabs: [{ u: "https://work.example/", t: "Work" }] });
  mac.put(s3, `tabs:${MAC}`, { n: "MacBook Pro", tabs: [] });
}

async function joined() {
  const folder = new Folder();
  const mac = new Mac(folder);
  seedMac(mac);
  await mac.sync();
  folder.now += 1000;
  const phone = new Phone(folder).launch();
  return { folder, mac, phone };
}

const recordsWithout = (scopes: Record<string, ScopeState>, keys: string[]) =>
  canonical(Object.fromEntries(Object.entries(scopes).map(([scope, s]) => [scope, Object.fromEntries(Object.entries(s.records).filter(([k]) => !keys.includes(k)))])));

test("Drive cycles report the kinds of oversized records until a smaller version syncs", async () => {
  const { folder, phone } = await joined();
  const options = { drivePayloadBytes: 2048 };
  await phone.cycle(options);
  phone.tabs = [{ u: "https://phone.example/", t: "x".repeat(4096), at: START }];
  folder.now += 1000;
  const skipped = await phone.cycle(options);
  assert.equal(skipped.oversized, 1);
  assert.deepEqual(skipped.skippedOversized, { "tab list": 1 });

  phone.launch();
  folder.now += 1000;
  const unchanged = await phone.cycle(options);
  assert.equal(unchanged.status, "ok");
  assert.equal(unchanged.oversized, undefined);
  assert.deepEqual(unchanged.skippedOversized, { "tab list": 1 });

  phone.tabs = [{ u: "https://phone.example/", t: "Shorter", at: START }];
  folder.now += 1000;
  const recovered = await phone.cycle(options);
  assert.equal(recovered.skippedOversized, undefined);
  assert.equal(recovered.published, 1);
});

test("the iPhone never tombstones or rewrites a record it doesn't own", async () => {
  const { folder, mac, phone } = await joined();
  phone.tabs = [{ u: "https://phone.example/", t: "Phone", at: START }];
  const before = recordsWithout(mac.scopes, []);
  for (let i = 0; i < 12; i++) {
    folder.now += 15_000;
    await phone.cycle();
    if (i === 5) {
      phone.launch();
      await mac.sync();
    }
  }
  await mac.sync();
  const own = [`dev:${PHONE}`, `tabs:${PHONE}`];
  assert.equal(recordsWithout(mac.scopes, own), before);
  const written = new Set(folder.logs(PHONE).flatMap((f) => f.ops.map((op) => op.k)));
  assert.deepEqual([...written].sort(), own);
  assert.ok(folder.logs(PHONE).every((f) => f.ops.every((op) => op.v !== null)));
});

const MAC2 = "mac2000000000000000000000000";
const OLD_MAC = "oldmac00000000000000000000";
const SEND_ELSEWHERE = "send:44444444-4444-4444-8444-444444444444";
const SEND_TO_MAC = "send:55555555-5555-4555-8555-555555555555";
const SEND_OLD = "send:66666666-6666-4666-8666-666666666666";
const SEND_TO_PHONE = "send:77777777-7777-4777-8777-777777777777";

function seedEveryKind(mac: Mac) {
  mac.put("app", `dev:${MAC}`, { n: "MacBook Pro", k: "mac", f: ["send"] });
  mac.put("app", `dev:${MAC2}`, { n: "Mac mini", k: "mac", f: ["send"] });
  mac.put("app", `dev:${OLD_MAC}`, { n: "iMac" });
  mac.put("app", `prof:${P2}`, { n: "Work", c: "green", i: "briefcase", th: { stops: [], intensity: 0.2 } });
  mac.put("app", `pth:${P2}`, { preset: true });
  mac.put("app", `pth:${P3}`, { t: { stops: [{ color: { r: 0, g: 1, b: 0, a: 1 }, x: 0.5, y: 0.5 }], intensity: 1, grain: 0.3, texture: "paper", translucency: 0.5, mode: "light", dark: { stops: [], intensity: 0 } } });
  mac.put("app", `pth:${P3}:angle`, { a: 10, d: 200 });
  mac.put("app", "set:tabLayout", { v: "top" });
  mac.put("app", "set:cleanUpInactiveTabsAfterMinutes", { v: 720 });
  mac.put("app", "set:windowStyle", { v: { glass: true, tint: [0.1, 0.2] } });
  mac.put("app", "set:retired", { v: true });
  mac.put("app", "future:kind", ["any", 1, { nested: [null, true] }]);
  mac.put("app", "zz", 42);
  mac.put(s1, `tabs:${MAC2}`, { n: "Mac mini", tabs: [{ u: "https://mini.example/", t: "Mini" }] });
  mac.put(s1, `tabs:${OLD_MAC}`, { n: "iMac", tabs: [] });
  mac.put(s1, "pin:t:gone", { g: null, u: "https://gone.example/", t: null, i: null, ti: "Gone", pos: "9" });
  mac.put(s1, "pin:g:G2", { n: "Nested only", i: "folder", c: null, pos: "7" });
  mac.put(s1, "pin:t:n1", { g: "G2", u: "https://n1.example/", t: null, i: null, ti: "Nested one", pos: "1" });
  mac.put(s1, "pinn:g:N2", { n: "Inner", i: null, c: null, p: "G2" });
  mac.put(s1, "pinn:t:n1", { g: "N2" });
  mac.put(s1, "pgc:G2", "none");
  mac.put(s1, "pgc:N2", "none");
  mac.put(s1, "pgh:m1", "https://home.example/start");
  mac.put(s1, "pgh:n1", "https://n1.example/home");
  mac.put(s1, "pord:g:G2", { a: null });
  mac.put(s1, "pinrow:gone", 1);
  mac.put(s1, "tilefold:n:Empty", { n: "" });
  mac.put(s1, "pws:https://shop.example\nada", { o: "https://shop.example", u: "ada", s: "sealed-two" });
  mac.put(s1, "ext:v:abc", { v: "1.2.3", fps: ["ab12"] });
  mac.put(s1, "ext:removedone", { removed: true });
  mac.put(s1, "bm:deleted", { k: "u", p: "other", t: "Deleted", u: "https://deleted.example/", a: 8, pos: "9" });
  mac.put(s1, SEND_ELSEWHERE, { u: "https://elsewhere.example/", t: "Elsewhere", to: MAC2, from: MAC, at: START });
  mac.put(s1, SEND_TO_MAC, { u: "https://to-mac.example/", t: "To Mac", to: MAC, from: MAC2, at: START });
  mac.put(s1, SEND_OLD, { u: "https://old.example/", t: "Old", to: OLD_MAC, from: MAC, at: START - 30 * DAY });
  mac.put(s1, SEND_TO_PHONE, { u: "https://to-phone.example/", t: "To iPhone", to: PHONE, from: MAC, at: START });
  mac.put(s1, "future:profile", { anything: "goes" });
  mac.visit(s1, "https://both.example/", "Both", START - DAY);
  mac.visit(s1, "https://mac-only.example/", "Mac only", START - 3 * DAY);
  mac.visit(s1, "https://stale.example/", "Stale", START - 80 * DAY);
  mac.put(s2, "pin:t:w1", { g: null, u: "https://w1.example/", t: null, i: null, ti: "W1", pos: "1" });
  mac.put(s2, "pinrow:w1", 0);
  mac.put(s2, "tilefold:w1", { f: "W" });
  mac.put(s2, "tilefold:n:W", { n: "Work folder" });
  mac.put(s2, "pws:https://work.example\nme", { o: "https://work.example", u: "me", s: "sealed-three" });
  mac.put(s2, "ext:xyz", { on: false, inc: true, pin: false });
}

test("the iPhone keeps every record kind the Mac writes byte for byte, and writes only its own", async () => {
  const folder = new Folder();
  const mac = new Mac(folder);
  seedMac(mac);
  seedEveryKind(mac);
  await mac.sync();
  folder.now += 1000;
  mac.remove("app", "set:retired");
  mac.remove(s1, "pin:t:gone");
  mac.remove(s1, "pinrow:gone");
  mac.remove(s1, "bm:deleted");
  mac.remove(s1, "ext:removedone");
  mac.history[s1]!.delete("https://stale.example/");
  await mac.sync();
  const own = [`dev:${PHONE}`, `tabs:${PHONE}`, "h:https://phone-only.example/", SEND_TO_PHONE];
  const storeBefore = canonical(Object.fromEntries(Object.entries(mac.store).map(([scope, map]) => [scope, Object.fromEntries([...map].filter(([k]) => !own.includes(k)))])));
  const before = recordsWithout(mac.scopes, own);
  const tombstones = Object.values(mac.scopes).flatMap((scope) => Object.entries(scope.records).filter(([, r]) => r.v === null).map(([k]) => k));
  assert.deepEqual(tombstones.sort(), ["bm:deleted", "ext:removedone", "h:https://stale.example/", "pin:t:gone", "pinrow:gone", "set:retired"]);

  folder.now += 1000;
  const phone = new Phone(folder).launch();
  phone.tabs = [{ u: "https://phone.example/", t: "Phone", at: START }];
  phone.visits = [
    { u: "https://both.example/", t: "Both", vt: [START - DAY], p: P1 },
    { u: "https://phone-only.example/", t: "Phone only", vt: [START], p: P1 },
  ];
  let received: string[] = [];
  let view: Awaited<ReturnType<typeof phone.cycle>>["view"];
  for (let i = 0; i < 10; i++) {
    folder.now += i === 6 ? 40 * DAY : 15_000;
    const out = await phone.cycle();
    view = out.view ?? view;
    received.push(...out.received.map((r) => r.key));
    if (i === 2) companionAcknowledge({ items: [{ profile: P1, key: SEND_TO_PHONE }] });
    if (i === 4) {
      phone.launch();
      await mac.sync();
    }
  }
  await mac.sync();
  assert.deepEqual([...new Set(received)], [SEND_TO_PHONE]);
  assert.deepEqual(view?.profiles.find((p) => p.syncId === P3)?.theme, {
    colors: ["#00FF00"],
    darkColors: null,
    mode: "light",
    look: { stops: [{ color: { r: 0, g: 1, b: 0, a: 1 }, x: 0.5, y: 0.5 }], intensity: 1, grain: 0.3, texture: "grain", translucency: 0.5, angle: 10 },
    dark: null,
  });

  assert.equal(recordsWithout(mac.scopes, own), before);
  const phoneScopes = phone.state().scopes;
  for (const [name, scope] of Object.entries(mac.scopes)) {
    for (const [key, record] of Object.entries(scope.records)) {
      if (own.includes(key)) continue;
      assert.equal(canonical(phoneScopes[name]?.records[key]), canonical(record), `the iPhone holds ${name} ${key} as the Mac wrote it`);
    }
  }
  const storeAfter = Object.fromEntries(Object.entries(mac.store).map(([scope, map]) => [scope, Object.fromEntries([...map].filter(([k]) => !own.includes(k)))]));
  assert.equal(canonical(storeAfter), storeBefore);
  assert.equal(mac.store[s1]!.has(SEND_TO_PHONE), false, "the send the iPhone took is gone");
  assert.deepEqual([...mac.history[s1]!.keys()].sort(), ["https://both.example/", "https://mac-only.example/", "https://phone-only.example/", "https://read.example/"]);

  const ops = folder.logs(PHONE).flatMap((f) => f.ops);
  assert.deepEqual([...new Set(ops.map((op) => op.k))].sort(), [...own].sort());
  assert.deepEqual(ops.filter((op) => op.v === null).map((op) => op.k), [SEND_TO_PHONE]);
  const phoneFiles = [...folder.scopes.values()].flatMap((scope) => [...scope.values()]).map((e) => JSON.parse(e.payload) as { device: string; kind: string }).filter((f) => f.device === PHONE);
  assert.ok(phoneFiles.every((f) => f.kind === "log"), "the iPhone never writes a snapshot");
  assert.deepEqual(phone.removed, [], "the iPhone never removes a file");
});

test("unchanged tabs and an idle iPhone write no files", async () => {
  const { folder, phone } = await joined();
  phone.tabs = [{ u: "https://phone.example/", t: "Phone", at: START }];
  await phone.cycle();
  const count = folder.fileCount();
  for (let i = 0; i < 5; i++) {
    folder.now += 15_000;
    const out = await phone.cycle();
    assert.equal(out.published, 0);
  }
  assert.equal(folder.fileCount(), count);
});

test("the tabs record holds the 30 most recently active web tabs", async () => {
  const { mac, phone } = await joined();
  phone.tabs = [
    ...Array.from({ length: 40 }, (_, i) => ({ u: `https://site${i}.example/`, t: `Site ${i}`, at: START + i })),
    { u: "about:blank", t: "Blank", at: START + 100 },
    { u: "https://work-phone.example/", t: "Work on phone", at: START, p: P2 },
  ];
  await phone.cycle();
  await mac.sync();
  const tabs = mac.scopes[s1]!.records[`tabs:${PHONE}`]!.v as { n: string; k: string; tabs: { u: string }[] };
  assert.equal(tabs.k, "phone");
  assert.equal(tabs.tabs.length, 30);
  assert.equal(tabs.tabs[0]!.u, "https://site39.example/");
  assert.equal(tabs.tabs.at(-1)!.u, "https://site10.example/");
  assert.deepEqual((mac.scopes[s2]!.records[`tabs:${PHONE}`]!.v as { tabs: unknown[] }).tabs, [{ u: "https://work-phone.example/", t: "Work on phone" }]);
  assert.deepEqual(mac.scopes.app!.records[`dev:${PHONE}`]!.v, { n: "iPhone", k: "phone", f: ["send"], s: new Date(START + 1000).toISOString().slice(0, 10).replaceAll("-", "") });
});

test("history is the union both ways, and a deletion made on the Mac sticks", async () => {
  const { folder, mac, phone } = await joined();
  const read = "https://read.example/";
  const fresh = "https://fresh.example/";
  phone.visits = [
    { u: read, t: "Reading on phone", vt: [START - DAY] },
    { u: fresh, t: "Fresh", vt: [START - 3 * DAY] },
    { u: "https://old.example/", t: "Old", vt: [START - 120 * DAY] },
  ];
  await phone.cycle();
  await mac.sync();
  assert.deepEqual(mac.history[s1]!.get(read)!.vt, [START - 2 * DAY, START - DAY]);
  assert.deepEqual(mac.history[s1]!.get(fresh)!.vt, [START - 3 * DAY]);
  assert.equal(mac.history[s1]!.has("https://old.example/"), false);

  folder.now += 60_000;
  mac.visit(s1, read, "Reading", folder.now);
  await mac.sync();
  const logsBefore = folder.logs(PHONE).length;
  folder.now += 15_000;
  const out = await phone.cycle();
  assert.equal(folder.logs(PHONE).length, logsBefore);
  const item = out.view!.profiles.find((p) => p.syncId === P1)!.history.find((h) => h.url === read)!;
  assert.equal(item.lastVisit, folder.now - 15_000);

  folder.now += 60_000;
  mac.history[s1]!.delete(fresh);
  await mac.sync();
  folder.now += 15_000;
  const removed = await phone.cycle();
  assert.deepEqual(removed.historyRemoved, [
    { profile: P1, urls: [fresh], unassigned: true },
    { profile: P3, urls: [fresh], unassigned: false },
  ]);
  for (let i = 0; i < 3; i++) {
    folder.now += 15_000;
    await phone.cycle();
  }
  await mac.sync();
  assert.equal(mac.scopes[s1]!.records[`h:${fresh}`]!.v, null);
  assert.equal(mac.history[s1]!.has(fresh), false);

  folder.now += 60_000;
  phone.visits = [{ u: fresh, t: "Fresh again", vt: [START - 3 * DAY, folder.now] }];
  await phone.cycle();
  await mac.sync();
  assert.deepEqual(mac.history[s1]!.get(fresh)!.vt, [folder.now]);
});

test("visits in a profile that shares data go to the owner's history", async () => {
  const { mac, phone } = await joined();
  phone.visits = [{ u: "https://school.example/", t: "School", vt: [START], p: P3 }];
  const out = await phone.cycle();
  await mac.sync();
  assert.ok(mac.history[s1]!.has("https://school.example/"));
  assert.equal(mac.scopes[s3]!.records["h:https://school.example/"], undefined);
  const school = out.view!.profiles.find((p) => p.syncId === P3)!;
  assert.ok(school.history.some((h) => h.url === "https://school.example/"));
  assert.ok(school.history.some((h) => h.url === "https://read.example/"));
});

test("a send goes round trip both ways and is applied once", async () => {
  const { folder, mac, phone } = await joined();
  await phone.cycle();
  companionSend({ profile: P1, key: "11111111-1111-4111-8111-111111111111", u: "https://shared.example/", t: "Shared", to: MAC, at: folder.now });
  folder.now += 1000;
  await phone.cycle();
  await mac.sync();
  const key = "send:11111111-1111-4111-8111-111111111111";
  assert.deepEqual(mac.store[s1]!.get(key), { u: "https://shared.example/", t: "Shared", to: MAC, from: PHONE, at: folder.now - 1000 });
  mac.remove(s1, key);
  await mac.sync();
  folder.now += 1000;
  await phone.cycle();
  assert.equal(phone.state().sends.length, 0);
  assert.equal(mac.scopes[s1]!.records[key]!.v, null);

  const incoming = "send:22222222-2222-4222-8222-222222222222";
  mac.put(s1, incoming, { u: "https://from-mac.example/", t: "From Mac", to: PHONE, from: MAC, at: folder.now });
  mac.put(s1, "send:33333333-3333-4333-8333-333333333333", { u: "https://other.example/", t: "Other", to: "someoneelse00000000000000", from: MAC, at: folder.now });
  await mac.sync();
  folder.now += 1000;
  const first = await phone.cycle();
  assert.deepEqual(first.received.map((r) => [r.key, r.fromName, r.profile]), [[incoming, "MacBook Pro", P1]]);
  phone.launch();
  const again = await phone.cycle();
  assert.equal(again.received.length, 1);
  companionAcknowledge({ items: [{ profile: P1, key: incoming }] });
  phone.launch();
  folder.now += 1000;
  const acked = await phone.cycle();
  assert.equal(acked.received.length, 0);
  await mac.sync();
  assert.equal(mac.store[s1]!.has(incoming), false);
  assert.ok(mac.store[s1]!.has("send:33333333-3333-4333-8333-333333333333"));
  assert.equal(phone.state().acks.length, 0);
});

test("a send retried with the same key after a relaunch is never published again, even once its tombstone is gone", async () => {
  const { folder, mac, phone } = await joined();
  await phone.cycle();
  const id = "55555555-5555-4555-8555-555555555555";
  const key = `send:${id}`;
  const send = () => companionSend({ profile: P1, key: id, u: "https://once.example/", t: "Once", to: MAC, at: folder.now });
  send();
  folder.now += 1000;
  await phone.cycle();
  await mac.sync();
  assert.ok(mac.store[s1]!.has(key));
  phone.launch();
  send();
  folder.now += 1000;
  await phone.cycle();
  mac.remove(s1, key);
  await mac.sync();
  folder.now += 1000;
  await phone.cycle();
  assert.equal(phone.state().sends.length, 0);
  const forgotten = phone.state();
  delete forgotten.scopes[s1]!.records[key];
  phone.stateJSON = JSON.stringify(forgotten);
  phone.launch();
  send();
  folder.now += 1000;
  await phone.cycle();
  const writes = folder.logs(PHONE).flatMap((f) => f.ops).filter((op) => op.k === key && op.v !== null);
  assert.equal(writes.length, 1);
  folder.now += 8 * DAY;
  await phone.cycle();
  assert.deepEqual(phone.state().sent, {});
});

test("a send to a device that stays offline is dropped after 7 days", async () => {
  const { folder, mac, phone } = await joined();
  await phone.cycle();
  companionSend({ profile: P1, key: "44444444-4444-4444-8444-444444444444", u: "https://later.example/", t: "Later", to: "offline0000000000000000000", at: folder.now });
  await phone.cycle();
  folder.now += 6 * DAY;
  await phone.cycle();
  assert.equal(phone.state().sends.length, 1);
  folder.now += 2 * DAY;
  await phone.cycle();
  assert.equal(phone.state().sends.length, 0);
  await mac.sync();
  assert.equal(mac.scopes[s1]!.records["send:44444444-4444-4444-8444-444444444444"]!.v, null);
});

for (const when of ["before", "after"] as const) {
  test(`a crash ${when} a write sends the journalled batch again byte for byte and never reuses its seq`, async () => {
    const { folder, phone } = await joined();
    await phone.cycle();
    const saved = phone.stateJSON;
    phone.tabs = [{ u: "https://crash.example/", t: "Crash", at: folder.now }];
    phone.failWrite = when;
    folder.now += 1000;
    await assert.rejects(phone.cycle());
    const journalled = Object.values(phone.journal).flat();
    assert.equal(journalled.length, 1);
    const batch = JSON.stringify(journalled[0]);
    phone.stateJSON = saved;
    phone.failWrite = null;
    phone.launch();
    const before = folder.counter;
    folder.now += 1000;
    await phone.cycle();
    const written = [...folder.scopes.values()].flatMap((s) => [...s].filter(([id]) => Number(id.slice(1)) > before).map(([, e]) => e.payload));
    assert.equal(written[0], batch);
    const logs = folder.logs(PHONE);
    assert.equal(new Set(logs.map((f) => JSON.stringify(f))).size, when === "after" ? logs.length - 1 : logs.length);
    phone.tabs = [{ u: "https://next.example/", t: "Next", at: folder.now }];
    folder.now += 1000;
    await phone.cycle();
    const tabSeqs = folder.logs(PHONE).filter((f) => f.ops.some((op) => op.k === `tabs:${PHONE}` && (op.v as { tabs: { u: string }[] }).tabs[0]?.u === "https://next.example/")).map((f) => f.seq);
    assert.deepEqual(tabSeqs, [journalled[0]!.seq + 1]);
    assert.deepEqual(Object.keys(phone.journal), []);
  });
}

test("the iPhone joins a folder that already has a Mac snapshot and logs", async () => {
  const folder = new Folder();
  const mac = new Mac(folder);
  seedMac(mac);
  await mac.sync();
  for (let i = 0; i < 5; i++) {
    folder.now += 1000;
    mac.put(s1, `bm:extra${i}`, { k: "u", p: "other", t: `Extra ${i}`, u: `https://extra${i}.example/`, a: i, pos: `${i + 6}` });
    await mac.sync([s1]);
  }
  folder.now += 2 * 3_600_000;
  await compact(mac.scopes[s1]!, folder.transport(), s1, MAC, folder.now, {}, true);
  folder.now += 1000;
  mac.put(s1, "bm:afterSnapshot", { k: "u", p: "other", t: "After", u: "https://after.example/", a: 9, pos: "z" });
  await mac.sync([s1]);
  const kinds = [...folder.scope(s1).values()].map((e) => (JSON.parse(e.payload) as { kind: string }).kind);
  assert.ok(kinds.includes("snapshot") && kinds.includes("log"));
  const phone = new Phone(folder).launch();
  const out = await phone.cycle();
  const personal = out.view!.profiles.find((p) => p.syncId === P1)!;
  const other = personal.bookmarks.filter((b) => b.root === "other").map((b) => b.title);
  assert.ok(["Extra 0", "Extra 4", "After"].every((t) => other.includes(t)));
  assert.equal(personal.deviceTabs[0]!.tabs.length, 2);
});

test("a phone that forgets the view it last emitted gets the next one even when nothing changed", async () => {
  const { phone } = await joined();
  let first = await phone.cycle();
  for (let i = 0; i < 5 && !first.view; i++) first = await phone.cycle();
  assert.ok(first.view, "a first view");
  assert.equal((await phone.cycle()).view, undefined, "an identical view is not sent twice");
  companionForgetView();
  const again = await phone.cycle();
  assert.ok(again.view, "after the phone forgets, the same view is sent again");
  assert.deepEqual(again.view.profiles.map((p) => p.syncId), first.view.profiles.map((p) => p.syncId));
});

test("R1 changing the phone's folder forgets remote records while preserving its pending writes", async () => {
  const { folder, phone } = await joined();
  const first = await phone.cycle();
  assert.equal(first.view!.logins.flatMap((owner) => owner.logins).length, 1);
  const next = new Folder();
  for (const [id, data] of folder.scope("app")) next.scope("app").set(id, data);
  next.counter = folder.counter;
  next.now = folder.now + 1000;
  assert.equal(next.scope(s1).size, 0);
  const freshPhone = new Phone(next, "other000000000000000000000").launch();
  assert.equal((await freshPhone.cycle()).view!.logins.flatMap((owner) => owner.logins).length, 0);
  phone.launch();
  const originalState = phone.stateJSON;
  for (const throwing of [false, true]) {
    assert.equal((await phone.cycle()).view!.logins.flatMap((owner) => owner.logins).length, 1);
    const original = loaded();
    const originalScopes = original.scopes;
    const unavailable = { ...phone.host(), saveState: () => {
      if (throwing) throw new Error("disk full");
      return "failed";
    } };
    (globalThis as { __host?: Host }).__host = unavailable;
    if (throwing) assert.throws(() => companionChangeFolder({ folder: "new-folder" }), /disk full/);
    else assert.deepEqual(companionChangeFolder({ folder: "new-folder" }), { saved: false });
    const continued = loaded();
    const continuedCycle = await phone.cycle();
    const oldFolderState = phone.state();
    Object.assign(phone, { folder: next });
    (globalThis as { __host?: Host }).__host = phone.host();
    companionLoad({ device: phone.id, folder: "new-folder", state: oldFolderState });
    const restarted = await phone.cycle();
    assert.equal(restarted.view!.logins.flatMap((owner) => owner.logins).length, 0);
    assert.equal(continuedCycle.view, undefined);
    assert.equal(continued, original);
    assert.equal(continued.scopes, originalScopes);
    assert.equal(original.folder, undefined);
    Object.assign(phone, { folder });
    phone.stateJSON = originalState;
    phone.launch();
  }
  companionSend({ profile: P1, key: "pending-folder-send", u: "https://pending.example/", t: "Pending", to: MAC, at: folder.now });
  phone.failWrite = "before";
  await assert.rejects(phone.cycle());
  const durable = structuredClone(phone.journal);
  assert.ok(Object.keys(durable).length > 0);
  const device = phone.state().device;
  const clock = phone.state().clock;
  const previous = { ...phone.state(), folder: "old-folder" };
  const seqs = Object.fromEntries(Object.entries(phone.state().scopes).map(([name, state]) => [name, state.seq]));
  assert.deepEqual(companionChangeFolder({ folder: "new-folder" }), { saved: true });
  assert.equal(phone.state().device, device);
  assert.ok(phone.state().clock! >= clock!);
  for (const [name, seq] of Object.entries(seqs)) assert.ok(phone.state().scopes[name]!.seq >= seq);
  const invalidated = phone.state();
  Object.assign(phone, { folder: next });
  phone.failWrite = null;
  phone.launch();
  const after = await phone.cycle();
  assert.equal(after.status, "ok");
  assert.equal(after.view!.logins.flatMap((owner) => owner.logins).length, 0);
  assert.ok(Object.values(invalidated.scopes).every((state) => !Object.keys(state.records).some((key) => key.startsWith("pws:")) && !Object.keys(state.files).length));
  assert.deepEqual(after.view!.profiles.find((profile) => profile.syncId === P1)!.bookmarks, []);
  for (const [scope, batches] of Object.entries(durable)) for (const batch of batches) assert.ok([...next.scope(scope).values()].some((entry) => entry.payload === JSON.stringify(batch)));
  const writes = next.logs(PHONE).flatMap((batch) => batch.ops);
  assert.ok(writes.some((op) => op.k === "send:pending-folder-send"));
  assert.ok(writes.every((op) => !op.k.startsWith("pws:") && !op.k.startsWith("set:") && !op.k.startsWith("prof:")));
  for (const identity of ["old-folder", undefined]) {
    companionLoad({ device, folder: "new-folder", state: { ...structuredClone(previous), folder: identity }, journal: durable });
    assert.equal(phone.state().folder, "new-folder");
    const relaunched = await phone.cycle();
    assert.equal(relaunched.status, "ok");
    assert.equal(relaunched.view!.logins.flatMap((owner) => owner.logins).length, 0);
  }
  for (const saveState of [() => "failed", () => { throw new Error("state unavailable"); }]) {
    (globalThis as { __host?: Host }).__host = { ...phone.host(), saveState };
    assert.equal(companionLoad({ device, folder: "new-folder", state: structuredClone(previous), journal: durable }).saved, false);
    assert.equal(loaded().folder, previous.folder);
  }
});

test("a damaged file is not applied until it is whole", async () => {
  const { folder, mac, phone } = await joined();
  await phone.cycle();
  const payload = JSON.stringify({ v: 1, kind: "log", device: MAC, seq: 999, at: folder.now, ops: [{ k: "bm:late", h: new Clock(MAC, null, () => folder.now).tick(), v: { k: "u", p: "other", t: "Late", u: "https://late.example/", a: 1, pos: "y" } }] });
  const id = folder.add(s1, payload, true);
  const out = await phone.cycle();
  assert.equal(phone.state().scopes[s1]!.records["bm:late"], undefined);
  assert.equal(out.view, undefined);
  folder.scope(s1).get(id)!.partial = false;
  const whole = await phone.cycle();
  assert.ok(whole.view!.profiles.find((p) => p.syncId === P1)!.bookmarks.some((b) => b.title === "Late"));
  void mac;
});

test("the view orders pins, bookmarks, profiles and search as the Mac does", async () => {
  const { phone } = await joined();
  const { view } = await phone.cycle();
  assert.ok(view);
  assert.deepEqual(
    view.profiles.map((p) => [p.name, p.isDefault]),
    [["Personal", true], ["School", false], ["Work", false]],
  );
  const personal = view.profiles[0]!;
  assert.deepEqual(personal.theme, {
    colors: ["#FF8000", "#0000FF80"],
    darkColors: null,
    mode: "auto",
    look: {
      stops: [
        { color: { r: 1, g: 0.5, b: 0, a: 1 }, x: 0, y: 0 },
        { color: { r: 0, g: 0, b: 1, a: 0.5 }, x: 1, y: 1 },
      ],
      intensity: 0.6,
      grain: 0,
      texture: "grain",
      translucency: 1,
      angle: 45,
    },
    dark: null,
  });
  assert.deepEqual(
    personal.pinned.tiles.map((t) => [t.key, t.title, t.folder?.map((f) => f.title) ?? null]),
    [["t1", "Calendar", null], ["tilefold:F", "Reading", ["A", "B page"]]],
  );
  const describe = (s: (typeof personal.pinned.sections)[number]): unknown =>
    "tab" in s ? s.tab.key : { [s.group.name]: s.group.items.map(describe) };
  assert.deepEqual(personal.pinned.sections.map(describe), ["r1", { Projects: ["m1", { Sub: ["m2"] }] }, "r2"]);
  const shape = (b: (typeof personal.bookmarks)[number]): unknown => (b.children ? { [b.title]: b.children.map(shape) } : b.title);
  assert.deepEqual(personal.bookmarks.filter((b) => b.root === "bar").map(shape), [{ Work: ["Wiki", "Docs"] }, "Game"]);
  assert.deepEqual(personal.bookmarks.filter((b) => b.root === "other").map(shape), [{ "Loop A": [{ "Loop B": [] }] }, "Orphan"]);
  assert.equal(personal.bookmarks.find((b) => b.title === "Game")!.url, "ardia://game");
  assert.deepEqual(view.search, { engineId: "duckduckgo", customURL: null, customEngines: [{ id: "c1", name: "Docs", keyword: "docs", url: "https://docs.example/?q=%s" }] });
  assert.deepEqual(view.look, { interfaceStyle: "classic", appearance: "dark" });
  const school = view.profiles.find((p) => p.name === "School")!;
  assert.deepEqual(school.bookmarks, personal.bookmarks);
  assert.deepEqual(school.deviceTabs, []);
  assert.deepEqual(
    view.devices.map((d) => [d.name, d.kind, d.isCurrent, d.canReceiveTabs]),
    [["iPhone", "phone", true, true], ["MacBook Pro", "mac", false, false]],
  );
});

test("bookmarks added on the iPhone land after the last of Other Bookmarks, and a folder delete takes its children", async () => {
  const { folder, mac, phone } = await joined();
  await phone.cycle();
  companionAddBookmark({ profile: P1, key: "55555555-5555-4555-8555-555555555555", u: "https://saved.example/", t: "Saved", at: folder.now });
  companionAddBookmark({ profile: P3, key: "66666666-6666-4666-8666-666666666666", u: "https://saved2.example/", t: "Saved two", at: folder.now });
  await phone.cycle();
  await mac.sync();
  const first = mac.store[s1]!.get("bm:55555555-5555-4555-8555-555555555555") as { p: string; pos: string };
  const second = mac.store[s1]!.get("bm:66666666-6666-4666-8666-666666666666") as { p: string; pos: string };
  assert.equal(first.p, "other");
  assert.ok(first.pos > "5" && second.pos > first.pos && !first.pos.endsWith("0"));
  assert.equal(phone.state().bookmarks.length, 0);
  companionRemoveBookmark({ profile: P1, key: "f1" });
  folder.now += 1000;
  await phone.cycle();
  await mac.sync();
  assert.deepEqual(["bm:f1", "bm:b0", "bm:b1"].map((k) => mac.store[s1]!.has(k)), [false, false, false]);
  assert.ok(mac.store[s1]!.has("bm:orphan"));
  assert.equal(phone.state().bookmarks.length, 0);
});

test("a login saved on the phone reaches the Mac as one upsert in its owner's scope, and the phone never deletes or rewrites another login", async () => {
  const { folder, mac, phone } = await joined();
  mac.put(s1, "pws:https://shop.example\nzed", { o: "https://shop.example", u: "zed", s: "c2VhbGVkLXplZA==" });
  await mac.sync();
  folder.now += 1000;
  await phone.cycle();
  const saved = { o: "https://shop.example", u: "ada", s: "c2VhbGVkLWFkYQ==" };
  const updated = { o: "https://bank.example", u: "luke", s: "dXBkYXRlZC1sdWtl" };
  assert.deepEqual(companionSaveLogin({ profile: P1, owner: P1, origin: saved.o, username: saved.u, sealed: "c3RhbGU=" }), { saved: true });
  assert.deepEqual(companionSaveLogin({ profile: P1, owner: P1, origin: saved.o, username: saved.u, sealed: saved.s }), { saved: true });
  assert.deepEqual(companionSaveLogin({ profile: P1, owner: P1, origin: updated.o, username: updated.u, sealed: updated.s }), { saved: true });
  const rejected: [string, string, string][] = [["http://plain.example", "ada", saved.s], ["https://path.example/login", "ada", saved.s], [saved.o, "x".repeat(LONGEST_USERNAME + 1), saved.s], [saved.o, "ada", "not a seal"], [saved.o, "ada", ""]];
  for (const [origin, username, sealed] of rejected) {
    assert.deepEqual(companionSaveLogin({ profile: P1, owner: P1, origin, username, sealed }), { saved: false, refused: true });
  }
  assert.deepEqual(companionSaveLogin({ profile: P3, owner: P3, origin: saved.o, username: saved.u, sealed: saved.s }), { saved: false, refused: true }, "a profile whose data another owns is refused for an owner the phone decided against");
  assert.deepEqual(companionSaveLogin({ profile: "gone", owner: "gone", origin: saved.o, username: saved.u, sealed: saved.s }), { saved: false, refused: true });
  folder.now += 1000;
  await phone.cycle();
  await mac.sync();
  assert.deepEqual(mac.store[s1]!.get("pws:https://shop.example\nada"), saved);
  assert.deepEqual(mac.store[s1]!.get("pws:https://bank.example\nluke"), updated);
  assert.deepEqual(mac.store[s1]!.get("pws:https://shop.example\nzed"), { o: "https://shop.example", u: "zed", s: "c2VhbGVkLXplZA==" });
  assert.equal(phone.state().logins!.length, 0);
  folder.now += 1000;
  await phone.cycle();
  const ops = folder.logs(PHONE).flatMap((f) => f.ops).filter((op) => op.k.startsWith("pws:"));
  assert.deepEqual(ops.map((op) => [op.k, op.v]).sort(), [["pws:https://bank.example\nluke", updated], ["pws:https://shop.example\nada", saved]]);

  const stale = { o: "https://shop.example", u: "zed", s: "c3RhbGUtemVk" };
  assert.deepEqual(companionSaveLogin({ profile: P1, owner: P1, origin: stale.o, username: stale.u, sealed: stale.s, at: folder.now }), { saved: true });
  folder.now += 60_000;
  const newer = { o: "https://shop.example", u: "zed", s: "bmV3ZXItemVk" };
  mac.put(s1, "pws:https://shop.example\nzed", newer);
  await mac.sync();
  folder.now += 1000;
  await phone.cycle();
  await mac.sync();
  assert.deepEqual(mac.store[s1]!.get("pws:https://shop.example\nzed"), newer, "a save made before a newer record won is dropped, not published over it");
  assert.equal(phone.state().logins!.length, 0);
});

test("a queued login save is discarded if its source profile changes owner or is deleted before sync", async () => {
  const { folder, mac, phone } = await joined();
  await phone.cycle();
  const retargeted = { o: "https://school.example", u: "ada", s: "c2Nob29sLWFkYQ==" };
  assert.deepEqual(companionSaveLogin({ profile: P3, owner: P1, origin: retargeted.o, username: retargeted.u, sealed: retargeted.s, at: folder.now }), { saved: true });
  folder.now += 1000;
  mac.put("app", `share:${P3}`, { o: P2 });
  await mac.sync();
  folder.now += 1000;
  await phone.cycle();
  await mac.sync();
  assert.equal(mac.store[s1]?.has("pws:https://school.example\nada") ?? false, false);
  assert.equal(mac.store[s2]?.has("pws:https://school.example\nada") ?? false, false);
  assert.equal(phone.state().logins!.length, 0);

  const orphaned = { o: "https://club.example", u: "ada", s: "Y2x1Yi1hZGE=" };
  assert.deepEqual(companionSaveLogin({ profile: P3, owner: P2, origin: orphaned.o, username: orphaned.u, sealed: orphaned.s, at: folder.now }), { saved: true });
  folder.now += 1000;
  mac.remove("app", `prof:${P3}`);
  await mac.sync();
  folder.now += 1000;
  await phone.cycle();
  await mac.sync();
  assert.equal(mac.store[s1]?.has("pws:https://club.example\nada") ?? false, false);
  assert.equal(mac.store[s2]?.has("pws:https://club.example\nada") ?? false, false);
  assert.equal(phone.state().logins!.length, 0);
});

test("retiring does not publish an expired queued login save", async () => {
  const { folder, mac, phone } = await joined();
  await phone.cycle();
  const expired = { o: "https://expired.example", u: "ada", s: "ZXhwaXJlZC1hZGE=" };
  assert.deepEqual(companionSaveLogin({ profile: P1, owner: P1, origin: expired.o, username: expired.u, sealed: expired.s, at: folder.now }), { saved: true });
  folder.now += 11 * 60_000;
  await phone.cycle({ retiring: true });
  await mac.sync();
  assert.equal(mac.store[s1]?.has("pws:https://expired.example\nada") ?? false, false);
  assert.equal(phone.state().logins!.length, 0);
});
test("pinning a page that already has a bookmark adds nothing, whether a Mac or the iPhone made it", async () => {
  const { folder, mac, phone } = await joined();
  await phone.cycle();
  const urlBookmarks = () => [...mac.store[s1]!.values()].filter((v) => (v as { u?: unknown })?.u === "https://tromso.example/").length;
  const existing = (result: ReturnType<typeof companionAddBookmark>) => "existing" in result && result.existing;
  const first = companionAddBookmark({ profile: P1, key: "77777777-7777-4777-8777-777777777777", u: "https://tromso.example/", t: "Tromsø", at: folder.now });
  const again = companionAddBookmark({ profile: P1, key: "88888888-8888-4888-8888-888888888888", u: "https://tromso.example/", t: "Tromsø", at: folder.now });
  assert.deepEqual([existing(first), existing(again)], [false, true]);
  await phone.cycle();
  const afterCycle = companionAddBookmark({ profile: P1, key: "99999999-9999-4999-8999-999999999999", u: "https://tromso.example/", t: "Tromsø", at: folder.now });
  assert.equal(existing(afterCycle), true);
  const shared = companionAddBookmark({ profile: P3, key: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa", u: "https://tromso.example/", t: "Tromsø", at: folder.now });
  assert.equal(existing(shared), true);
  const fromMac = companionAddBookmark({ profile: P1, key: "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb", u: "https://wiki.example/", t: "Wiki", at: folder.now });
  assert.equal(existing(fromMac), true);
  await phone.cycle();
  await mac.sync();
  assert.equal(urlBookmarks(), 1);
  assert.equal([...mac.store[s1]!.values()].filter((v) => (v as { u?: unknown })?.u === "https://wiki.example/").length, 1);
});

test("stopping removes the iPhone's device and tabs from the Mac's view", async () => {
  const { folder, mac, phone } = await joined();
  phone.tabs = [{ u: "https://phone.example/", t: "Phone", at: START }];
  await phone.cycle();
  await mac.sync();
  assert.ok(mac.store.app!.has(`dev:${PHONE}`));
  folder.now += 1000;
  companionChangeFolder({ folder: "same-folder-resolved-again" });
  await phone.cycle({ retiring: true });
  await mac.sync();
  assert.equal(mac.store.app!.has(`dev:${PHONE}`), false);
  assert.equal(visible(mac.scopes[s1]!, "tabs:").has(`tabs:${PHONE}`), false);
  assert.ok(mac.store[s1]!.has("bm:f1"));
});

test("a chain that disappeared reports a reset and writes nothing", async () => {
  const { folder, phone } = await joined();
  await phone.cycle();
  folder.chain = false;
  const count = folder.fileCount();
  const out = await phone.cycle();
  assert.equal(out.status, "missing");
  assert.equal(folder.fileCount(), count);
});

test("history a Mac deleted stays deleted after its tombstone is collected into a snapshot", async () => {
  const { folder, mac, phone } = await joined();
  const url = "https://secret.example/";
  phone.visits = [{ u: url, t: "Secret", vt: [START - DAY] }];
  await phone.cycle();
  await mac.sync();
  assert.ok(mac.history[s1]!.has(url));
  folder.now += 60_000;
  mac.history[s1]!.delete(url);
  await mac.sync();
  folder.now += 46 * DAY;
  await compact(mac.scopes[s1]!, folder.transport(), s1, MAC, folder.now, {}, true);
  assert.equal(mac.scopes[s1]!.records[`h:${url}`], undefined);
  folder.now += 15_000;
  phone.launch();
  const first = await phone.cycle();
  assert.deepEqual(first.historyRemoved, [
    { profile: P1, urls: [url], unassigned: true },
    { profile: P3, urls: [url], unassigned: false },
  ]);
  for (let i = 0; i < 3; i++) {
    folder.now += 15_000;
    await phone.cycle();
  }
  await mac.sync();
  assert.equal(mac.history[s1]!.has(url), false);
  assert.equal(mac.scopes[s1]!.records[`h:${url}`], undefined);
});

test("a saved state is never swapped for a fresh one under the same device id", async () => {
  const { phone } = await joined();
  await phone.cycle();
  assert.throws(() => companionLoad({ device: PHONE, state: null, journal: {} }));
  assert.throws(() => companionLoad({ device: PHONE, state: { ...phone.state(), device: "someoneelse00000000000000" }, journal: {} }));
  assert.throws(() => companionLoad({ device: PHONE, state: { ...phone.state(), v: 2 } as unknown as CompanionState, journal: {} }));
  assert.doesNotThrow(() => companionLoad({ device: "brandnew00000000000000000", state: null, journal: {}, fresh: true }));
});

test("only devices that sync a profile receive tabs sent in it, and a send in a profile that isn't synced is refused", async () => {
  const { folder, mac, phone } = await joined();
  mac.put("app", `dev:${MAC}`, { n: "MacBook Pro", k: "mac", f: ["send"] });
  await mac.sync();
  const out = await phone.cycle();
  const targets = Object.fromEntries(out.view!.profiles.map((p) => [p.name, p.sendTargets]));
  assert.deepEqual(targets, { Personal: [MAC], School: [MAC], Work: [MAC] });
  const other = new Mac(folder, "macmini0000000000000000000");
  other.put("app", `dev:${other.id}`, { n: "Mac mini", k: "mac", f: ["send"] });
  await other.sync(["app"]);
  const later = await phone.cycle();
  assert.deepEqual(later.view!.profiles.find((p) => p.name === "Personal")!.sendTargets, [MAC]);
  assert.ok(later.view!.devices.some((d) => d.id === other.id && d.canReceiveTabs));
  assert.deepEqual(companionSend({ profile: "notaprofile000000000000000", key: "77777777-7777-4777-8777-777777777777", u: "https://x.example/", t: "X", to: MAC, at: folder.now }), { saved: false, refused: true });
  assert.deepEqual(companionAddBookmark({ profile: "notaprofile000000000000000", key: "88888888-8888-4888-8888-888888888888", u: "https://x.example/", t: "X", at: folder.now }), { saved: false, refused: true });
  assert.equal(phone.state().sends.length, 0);
  assert.equal(phone.state().bookmarks.length, 0);
});

test("an idle cycle doesn't serialize the whole state", async () => {
  const { folder, phone } = await joined();
  phone.tabs = [{ u: "https://phone.example/", t: "Phone", at: START }];
  await phone.cycle();
  await phone.cycle();
  const stringify = JSON.stringify;
  let whole = 0;
  JSON.stringify = ((value: unknown, ...rest: unknown[]) => {
    if (value && typeof value === "object" && "scopes" in value && "device" in value) whole++;
    return (stringify as (...a: unknown[]) => string)(value, ...rest);
  }) as typeof JSON.stringify;
  try {
    for (let i = 0; i < 3; i++) {
      folder.now += 15_000;
      await phone.cycle();
    }
  } finally {
    JSON.stringify = stringify;
  }
  assert.equal(whole, 0);
});

test("a phone visit that lost to a concurrent Mac record is sent again from its full local list", async () => {
  const { folder, mac, phone } = await joined();
  const url = "https://shared.example/";
  await phone.cycle({ visits: [] });
  await mac.sync();
  folder.now += 60_000;
  const lost = folder.now;
  await phone.cycle({ visits: [{ u: url, t: "Shared", vt: [lost], p: P1 }] });
  folder.now += 20_000;
  mac.visit(s1, url, "Shared", folder.now);
  await mac.sync();
  folder.now += 15_000;
  const noticed = await phone.cycle({ visits: null });
  assert.deepEqual(noticed.visitsDue, [url]);
  folder.now += 15_000;
  const repaired = await phone.cycle({ visits: [{ u: url, t: "Shared", vt: [lost], p: P1 }], fetchedDue: [url] });
  assert.deepEqual(repaired.visitsDue, []);
  await mac.sync();
  assert.ok(mac.history[s1]!.get(url)!.vt.includes(lost));
  folder.now += 15_000;
  assert.deepEqual((await phone.cycle({ visits: null })).visitsDue, []);
});

test("a removal stays pending until the phone says it removed it, even when the cycle that found it fails", async () => {
  const { folder, mac, phone } = await joined();
  const url = "https://secret.example/";
  await phone.cycle({ visits: [{ u: url, t: "Secret", vt: [START - DAY], p: P1 }] });
  await mac.sync();
  folder.now += 60_000;
  mac.history[s1]!.delete(url);
  await mac.sync();
  folder.now += 15_000;
  const host = phone.host();
  (globalThis as { __host?: Host }).__host = { ...host, read: (scope, known) => (scope === s2 ? (() => { throw new Error("timed out"); })() : host.read(scope, known)) };
  await assert.rejects(runCompanionCycle({ name: "iPhone", now: folder.now, tabs: [], visits: null }));
  folder.now += 15_000;
  const first = await phone.cycle({ visits: null });
  assert.deepEqual(first.historyRemoved.map((r) => [r.profile, r.urls, r.unassigned]), [[P1, [url], true], [P3, [url], false]]);
  folder.now += 15_000;
  assert.equal((await phone.cycle({ visits: null })).historyRemoved.length, 2);
  companionRemovalsDone({ items: first.historyRemoved });
  folder.now += 15_000;
  assert.deepEqual((await phone.cycle({ visits: null })).historyRemoved, []);
});

test("a record that only aged out of a snapshot is not a deletion, and a Mac clock ahead never sets a future floor", async () => {
  const { folder, mac, phone } = await joined();
  const old = "https://old.example/";
  await phone.cycle({ visits: [{ u: old, t: "Old", vt: [START - 80 * DAY], p: P1 }] });
  await mac.sync();
  folder.now += 11 * DAY;
  await compact(mac.scopes[s1]!, folder.transport(), s1, MAC, folder.now, { expired: (k, v, now) => k.startsWith("h:") && Math.max(...(v as { vt: number[] }).vt) < now - 90 * DAY }, true);
  const out = await phone.cycle({ visits: null });
  assert.deepEqual(out.historyRemoved, []);
  assert.equal(phone.state().floors[s1]?.[old], undefined);

  const ahead = new Mac(folder, "macahead000000000000000000");
  ahead.clock = new Clock(ahead.id, null, () => folder.now + 30 * DAY);
  const url = "https://ahead.example/";
  ahead.put(s1, `h:${url}`, { t: "Ahead", n: 1, vt: [folder.now - DAY] });
  await ahead.sync([s1]);
  await phone.cycle({ visits: null });
  ahead.remove(s1, `h:${url}`);
  await ahead.sync([s1]);
  folder.now += 15_000;
  await phone.cycle({ visits: null });
  assert.ok(phone.state().floors[s1]![url]! <= folder.now);
});

test("the phone's device record carries the day, so an idle phone still says it's around once a day", async () => {
  const { folder, phone } = await joined();
  await phone.cycle();
  const day = (at: number) => new Date(at).toISOString().slice(0, 10).replaceAll("-", "");
  const records = () => folder.logs(PHONE).flatMap((f) => f.ops).filter((op) => op.k === `dev:${PHONE}`);
  assert.deepEqual(records().map((op) => op.v), [{ n: "iPhone", k: "phone", f: ["send"], s: day(folder.now) }]);
  for (let i = 0; i < 4; i++) {
    folder.now += 3_600_000;
    await phone.cycle();
  }
  assert.equal(records().length, day(folder.now) === day(folder.now - 4 * 3_600_000) ? 1 : 2);
  folder.now += DAY;
  await phone.cycle();
  assert.equal((records().at(-1)!.v as { s: string }).s, day(folder.now));
});

test("a phone that starts over under a new id deletes its old device and tabs records", async () => {
  const { folder, mac, phone } = await joined();
  phone.tabs = [{ u: "https://old-id.example/", t: "Old", at: START }];
  await phone.cycle();
  await mac.sync();
  const fresh = new Phone(folder, "phonenew00000000000000000");
  fresh.tabs = [{ u: "https://new-id.example/", t: "New", at: folder.now }];
  (globalThis as { __host?: Host }).__host = fresh.host();
  companionLoad({ device: fresh.id, state: null, journal: {}, fresh: true, ghosts: [PHONE] });
  for (let i = 0; i < 2; i++) {
    folder.now += 15_000;
    await fresh.cycle();
  }
  await mac.sync();
  assert.equal(mac.store.app!.has(`dev:${PHONE}`), false);
  for (const scope of [s1, s2, s3]) assert.equal(mac.store[scope]!.has(`tabs:${PHONE}`), false);
  assert.ok(mac.store.app!.has(`dev:${fresh.id}`));
  assert.ok(mac.store[s1]!.has("bm:f1"));
});

type CrashStep = { call: "persistJournal" | "write" | "remove" | "saveState"; nth: number; moment: "before" | "after" | "beforePruning" };

class KilledPhone extends Phone {
  crash: CrashStep | null = null;
  counts: Record<string, number> = {};
  killed = false;
  override host(): Host {
    const real = super.host();
    const reach = (call: CrashStep["call"]) => {
      if (this.killed) throw new Error("the process is gone");
      const nth = (this.counts[call] = (this.counts[call] ?? 0) + 1);
      return this.crash && this.crash.call === call && this.crash.nth === nth ? this.crash.moment : null;
    };
    const kill = (): never => {
      this.killed = true;
      throw new Error("killed");
    };
    return {
      chainStatus: () => {
        if (this.killed) throw new Error("the process is gone");
        return real.chainStatus();
      },
      read: (scope, known) => {
        if (this.killed) throw new Error("the process is gone");
        return real.read(scope, known);
      },
      write: (scope, payload) => {
        const moment = reach("write");
        if (moment === "before") kill();
        const id = real.write(scope, payload);
        if (moment === "after") kill();
        return id;
      },
      remove: (scope, ids) => {
        const moment = reach("remove");
        if (moment === "before") kill();
        const out = real.remove(scope, ids);
        if (moment === "after") kill();
        return out;
      },
      persistJournal: (scope, batches) => {
        const moment = reach("persistJournal");
        if (moment === "before") kill();
        const out = real.persistJournal(scope, batches);
        if (moment === "after") kill();
        return out;
      },
      saveState: (json, seqs) => {
        const moment = reach("saveState");
        if (moment === "before") kill();
        if (moment === "beforePruning") {
          this.stateJSON = json;
          kill();
        }
        const out = real.saveState(json, seqs);
        if (moment === "after") kill();
        return out;
      },
    };
  }
  restart() {
    companionUnload();
    this.killed = false;
    this.crash = null;
    return this.launch();
  }
}

async function crashScenario(step: CrashStep | null) {
  const folder = new Folder();
  const mac = new Mac(folder);
  seedMac(mac);
  await mac.sync();
  folder.now += 1000;
  const phone = new KilledPhone(folder).launch();
  phone.tabs = [{ u: "https://before.example/", t: "Before", at: folder.now }];
  phone.visits = [{ u: "https://before.example/", t: "Before", vt: [folder.now] }];
  await phone.cycle();
  folder.now += 15_000;
  phone.tabs = [
    { u: "https://during.example/", t: "During", at: folder.now },
    { u: "https://work.example/", t: "Work", at: folder.now, p: P2 },
  ];
  phone.visits = [...phone.visits, { u: "https://during.example/", t: "During", vt: [folder.now] }, { u: "https://work.example/", t: "Work", vt: [folder.now], p: P2 }];
  phone.counts = {};
  phone.crash = step;
  await phone.cycle().catch(() => null);
  const reached = phone.killed;
  phone.restart();
  for (let i = 0; i < 3; i++) {
    folder.now += 15_000;
    await phone.cycle();
  }
  await mac.sync();
  return { folder, mac, phone, reached };
}

function assertNothingLostOrReused(folder: Folder, mac: Mac, label: string) {
  const tabs = (mac.scopes[s1]!.records[`tabs:${PHONE}`]!.v as { tabs: { u: string }[] }).tabs.map((t) => t.u);
  assert.deepEqual(tabs, ["https://during.example/"], `${label}: the Mac sees the phone's latest tabs`);
  assert.deepEqual((mac.scopes[s2]!.records[`tabs:${PHONE}`]!.v as { tabs: { u: string }[] }).tabs.map((t) => t.u), ["https://work.example/"], `${label}: and its Work tabs`);
  for (const url of ["https://before.example/", "https://during.example/"]) assert.ok(mac.history[s1]!.has(url), `${label}: the Mac has the visit to ${url}`);
  assert.ok(mac.history[s2]!.has("https://work.example/"), `${label}: the Mac has the Work visit`);
  const seen = new Map<string, string>();
  for (const [scope, entries] of folder.scopes) {
    for (const entry of entries.values()) {
      const file = JSON.parse(entry.payload) as LogFile;
      if (file.kind !== "log" || file.device !== PHONE) continue;
      const key = `${scope}#${file.seq}`;
      const body = canonical(file);
      const before = seen.get(key);
      assert.ok(before === undefined || before === body, `${label}: ${scope} sequence ${file.seq} was written twice with different contents`);
      seen.set(key, body);
    }
  }
}

test("a phone killed at any durable step of a cycle loses no write and reuses no sequence after it restarts", async () => {
  const calm = await crashScenario(null);
  assertNothingLostOrReused(calm.folder, calm.mac, "without a crash");
  const steps: CrashStep[] = [];
  for (const call of ["persistJournal", "write", "remove"] as const) {
    for (let nth = 1; nth <= 6; nth++) for (const moment of ["before", "after"] as const) steps.push({ call, nth, moment });
  }
  for (let nth = 1; nth <= 3; nth++) for (const moment of ["before", "beforePruning", "after"] as const) steps.push({ call: "saveState", nth, moment });
  const reached: string[] = [];
  for (const step of steps) {
    const run = await crashScenario(step);
    if (run.reached) reached.push(`${step.moment} ${step.call} #${step.nth}`);
    assertNothingLostOrReused(run.folder, run.mac, `killed ${step.moment} ${step.call} #${step.nth}`);
  }
  const required = [
    "before persistJournal #1", "after persistJournal #1", "before write #1", "after write #1",
    "before persistJournal #2", "after persistJournal #2", "before write #2", "after write #2",
    "before saveState #1", "beforePruning saveState #1", "after saveState #1",
  ];
  assert.deepEqual(required.filter((step) => !reached.includes(step)), [], `crash points the cycle no longer reaches; reached ${reached.join(", ")}`);
});

test("spaces take the order of the Mac that last republished its device record, and browsing on another Mac never moves it", async () => {
  const { folder, mac, phone } = await joined();
  const names = async () => {
    folder.now += 1000;
    return (await phone.cycle()).view!.profiles.map((p) => p.name);
  };
  assert.deepEqual(await names(), ["Personal", "School", "Work"]);
  mac.put("app", `dev:${MAC}`, { n: "MacBook Pro", k: "mac", f: ["send"], o: [P2, P3, P1] });
  await mac.sync();
  assert.deepEqual(await names(), ["Work", "School", "Personal"]);
  folder.now += 60_000;
  const mini = new Mac(folder, MAC2);
  mini.put("app", `dev:${MAC2}`, { n: "Mac mini", k: "mac", f: ["send"], o: [42, P3, "notaprofile", P3, P1] });
  await mini.sync(["app"]);
  assert.deepEqual(await names(), ["School", "Personal", "Work"]);
  for (let i = 0; i < 3; i++) {
    folder.now += 60_000;
    mac.put(s1, `bm:browsing${i}`, { k: "u", p: "other", t: `Page ${i}`, u: `https://page${i}.example/`, a: i, pos: `z${i}` });
    mac.visit(s1, `https://visit${i}.example/`, "Visit", folder.now);
    await mac.sync();
    assert.deepEqual(await names(), ["School", "Personal", "Work"], "the other Mac's browsing leaves the order alone");
  }
  folder.now += 60_000;
  mac.put("app", `dev:${MAC}`, { n: "MacBook Pro", k: "mac", f: ["send"], o: [P1, P2, P3] });
  await mac.sync();
  assert.deepEqual(await names(), ["Personal", "Work", "School"]);
  folder.now += 60_000;
  mini.clock = new Clock(MAC2, mini.clock.last, () => folder.now + 30 * DAY);
  mini.put("app", `dev:${MAC2}`, { n: "Mac mini", k: "mac", f: ["send"], o: [P3, P2, P1] });
  await mini.sync(["app"]);
  assert.deepEqual(await names(), ["School", "Work", "Personal"]);
  folder.now += 60_000;
  await mac.sync(["app"]);
  mac.put("app", `dev:${MAC}`, { n: "MacBook Pro", k: "mac", f: ["send"], o: [P2, P1, P3] });
  await mac.sync(["app"]);
  assert.deepEqual(await names(), ["Work", "Personal", "School"], "a reorder made after seeing a record from a Mac whose clock runs ahead still wins");
  folder.now += 60_000;
  await mini.sync(["app"]);
  mini.put("app", `dev:${MAC2}`, { n: "Mac mini", k: "mac", f: ["send"], o: [] });
  await mini.sync(["app"]);
  assert.deepEqual(await names(), ["Work", "Personal", "School"], "a newer record with no order passes to the next");
  mac.put("app", `dev:${MAC}`, { n: "MacBook Pro", k: "mac", f: ["send"], o: "Work" });
  await mac.sync(["app"]);
  assert.deepEqual(await names(), ["Personal", "School", "Work"]);
  const written = new Set(folder.logs(PHONE).flatMap((f) => f.ops.map((op) => op.k)));
  assert.deepEqual([...written].sort(), [`dev:${PHONE}`, `tabs:${PHONE}`]);
});

test("two device records stamped alike give the order of the lower device id, whatever order they are read in", () => {
  const record = (v: unknown, h: string): SyncRecord => ({ h, v, o: ["x", 1] });
  for (const flipped of [false, true]) {
    const app = emptyScope();
    app.records[`prof:${P1}`] = record({ n: "Personal", c: "blue", i: null, d: true }, "a");
    app.records[`prof:${P2}`] = record({ n: "Work", c: "green", i: null }, "a");
    app.records[`prof:${P3}`] = record({ n: "School", c: "pink", i: null }, "a");
    const devices: [string, SyncRecord][] = [
      [`dev:${MAC2}`, record({ n: "Mac mini", o: [P3, P1, P2] }, "same")],
      [`dev:${MAC}`, record({ n: "MacBook Pro", o: [P2, P3, P1] }, "same")],
    ];
    for (const [key, value] of flipped ? [...devices].reverse() : devices) app.records[key] = value;
    assert.deepEqual(buildView({ app }, PHONE).profiles.map((p) => p.name), MAC2 < MAC ? ["School", "Personal", "Work"] : ["Work", "School", "Personal"]);
  }
});

test("a damaged history record with 200,000 visit times, and a folder with 200,000 bookmarks don't overflow the phone's stack", async () => {
  const { folder, phone } = await joined();
  const url = "https://long.example/";
  const times = Array.from({ length: 200_000 }, (_, i) => START - 3 * DAY + i * 1000);
  const writer = new Clock("foreign0000000000000000000", null, () => folder.now);
  const ops = [
    { k: `h:${url}`, h: writer.tick(), v: { t: "Long", n: times.length, vt: times } },
    { k: "bm:wide", h: writer.tick(), v: { k: "f", p: "bar", t: "Wide", a: 8, pos: "3" } },
    ...Array.from({ length: 200_000 }, (_, i) => ({ k: `bm:w${i}`, h: writer.tick(), v: { k: "u", p: "wide", t: `W${i}`, u: `https://w${i}.example/`, a: 9, pos: "1" } })),
  ];
  folder.add(s1, JSON.stringify({ v: 1, kind: "log", device: "foreign0000000000000000000", seq: 1, at: folder.now, ops } satisfies LogFile));
  folder.now += 15_000;
  const out = await phone.cycle({ visits: [{ u: url, t: "Long", vt: times, p: P1 }] });
  const personal = out.view!.profiles.find((p) => p.syncId === P1)!;
  assert.equal(personal.history.find((h) => h.url === url)!.lastVisit, times.at(-1));
  assert.equal(personal.bookmarks.find((b) => b.title === "Wide")!.children!.length, 200_000);
  companionRemoveBookmark({ profile: P1, key: "wide" });
  folder.now += 1000;
  await phone.cycle({ visits: null });
  assert.equal(phone.state().bookmarks.length, 0);
});

test("pulling 20,000 history deletions lists each once and acknowledging them clears them, without scanning the whole list for each URL", async () => {
  const { folder, mac, phone } = await joined();
  const urls = Array.from({ length: 20_000 }, (_, i) => `https://gone${i}.example/`);
  await phone.cycle({ visits: urls.map((u) => ({ u, t: "Gone", vt: [START - DAY], p: P1 })) });
  await mac.sync([s1]);
  folder.now += 60_000;
  for (const u of urls) mac.history[s1]!.delete(u);
  await mac.sync([s1]);
  folder.now += 15_000;
  const includes = Array.prototype.includes;
  let scanned = 0;
  Array.prototype.includes = function (this: unknown[], ...args: [unknown, number?]) {
    scanned += this.length;
    return includes.apply(this, args);
  };
  let out;
  try {
    out = await phone.cycle({ visits: null });
    companionRemovalsDone({ items: out.historyRemoved });
  } finally {
    Array.prototype.includes = includes;
  }
  const mine = out.historyRemoved.find((r) => r.profile === P1)!;
  assert.equal(mine.urls.length, urls.length);
  assert.equal(new Set(mine.urls).size, urls.length);
  assert.ok(scanned < 10 * urls.length, `${scanned} list entries scanned`);
  folder.now += 15_000;
  assert.deepEqual((await phone.cycle({ visits: null })).historyRemoved, []);
});

test("a 20,000-deep folder chain, and folders named like the roots, give the phone a bookmark tree it can serialize and decode", () => {
  const app = emptyScope();
  app.records[`prof:${P1}`] = { h: "a", v: { n: "Personal", c: "blue", i: null, d: true }, o: ["x", 1] };
  const scope = emptyScope();
  const depth = 20_000;
  for (let i = 0; i < depth; i++) scope.records[`bm:d${String(i).padStart(5, "0")}`] = { h: "a", v: { k: "f", p: i ? `d${String(i - 1).padStart(5, "0")}` : "other", t: `D${i}`, a: 1, pos: "1" }, o: ["x", 1] };
  scope.records["bm:other"] = { h: "a", v: { k: "f", p: "other", t: "Not a root", a: 1, pos: "2" }, o: ["x", 1] };
  scope.records["bm:bar"] = { h: "a", v: { k: "f", p: "bar", t: "Not a root either", a: 1, pos: "2" }, o: ["x", 1] };
  const started = performance.now();
  const bookmarks = buildView({ app, [`p:${P1}`]: scope }, PHONE).profiles[0]!.bookmarks;
  let levels = 0;
  for (let at: ViewBookmark | undefined = bookmarks[0]; at; at = at.children?.[0]) levels++;
  assert.equal(levels, 100);
  assert.deepEqual(bookmarks.map((b) => b.title), ["D0"]);
  assert.ok(JSON.stringify(bookmarks).length > 0);
  assert.ok(performance.now() - started < 5_000, `${Math.round(performance.now() - started)} ms`);
});

test("the view lists each owner's logins once: only the sealed ones a phone may open", async () => {
  const app = emptyScope();
  app.records[`prof:${P1}`] = { h: "a", v: { n: "Personal", c: "blue", i: null, d: true }, o: ["x", 1] };
  const scope = emptyScope();
  const put = (key: string, v: unknown) => (scope.records[key] = { h: "a", v, o: ["x", 1] });
  put("pws:https://shop.example\nzed", { o: "https://shop.example", u: "zed", s: "c2VhbGVkLXplZA==" });
  put("pws:https://shop.example\nada", { o: "https://shop.example", u: "ada", s: "c2VhbGVkLWFkYQ==" });
  put("pws:https://bank.example:8443\n", { o: "https://bank.example:8443", u: "", s: "c2VhbGVkLWJsYW5rLXVzZXI=" });
  put("pws:https://big.example\nada", { o: "https://big.example", u: "ada", s: "s".repeat(LONGEST_SEALED + 1) });
  put("pws:https://empty.example\nada", { o: "https://empty.example", u: "ada", s: "" });
  put("pws:https://nulled.example\nada", { o: "https://nulled.example", u: "ada", s: null });
  put("pws:https://keyless.example\nada", { o: "https://keyless.example", u: "ada", passwordless: true });
  put("pws:https://numbered.example\nada", { o: "https://numbered.example", u: "ada", s: 7 });
  put("pws:http://plain.example\nada", { o: "http://plain.example", u: "ada", s: "c2VhbGVkLXBsYWlu" });
  put("pws:https://moved.example\nada", { o: "https://other.example", u: "ada", s: "c2VhbGVkLW1vdmVk" });
  put("pws:https://path.example/login\nada", { o: "https://path.example/login", u: "ada", s: "c2VhbGVkLXBhdGg=" });
  put("pws:javascript:alert(1)\nada", { o: "javascript:alert(1)", u: "ada", s: "c2VhbGVkLXNjcmlwdA==" });
  put("pws:https://shape.example\nada", { o: "https://shape.example", u: 7, s: "c2VhbGVkLXNoYXBl" });
  put("pws:https://text.example\nada", "c2VhbGVkLXRleHQ=");
  put("pws:https://gone.example\nada", null);
  put("pw:https://old.example\nada", { o: "https://old.example", u: "ada", p: "plain" });
  const view = buildView({ app, [`p:${P1}`]: scope }, PHONE);
  assert.equal(view.profiles[0]!.loginsOwner, P1);
  assert.equal("logins" in view.profiles[0]!, false, "logins sit once per owner, not on each profile");
  assert.deepEqual(view.logins, [
    {
      owner: P1,
      logins: [
        { origin: "https://bank.example:8443", username: "", sealed: "c2VhbGVkLWJsYW5rLXVzZXI=" },
        { origin: "https://shop.example", username: "ada", sealed: "c2VhbGVkLWFkYQ==" },
        { origin: "https://shop.example", username: "zed", sealed: "c2VhbGVkLXplZA==" },
      ],
    },
  ]);
  assert.equal(view.loginsTruncated, false);
  assert.equal(JSON.stringify(view).includes("plain"), false, "a legacy pw: record never reaches the view");
  const { phone } = await joined();
  let synced: ReturnType<typeof buildView> | undefined;
  for (let i = 0; i < 10 && !synced?.logins.some((o) => o.logins.length); i++) synced = (await phone.cycle()).view ?? synced;
  assert.deepEqual(synced?.logins.find((o) => o.owner === P1)?.logins, [{ origin: "https://bank.example", username: "luke", sealed: "c2VhbGVkLWxvZ2lu" }]);
});

test("one budget across owners bounds the logins a phone gets, and says when it cut any", () => {
  const app = emptyScope();
  const put = (scope: ScopeState, key: string, v: unknown) => (scope.records[key] = { h: "a", v, o: ["x", 1] });
  put(app, `prof:${P1}`, { n: "Personal", c: "blue", i: null, d: true });
  put(app, `prof:${P2}`, { n: "Work", c: "red", i: null, d: false });
  const first = emptyScope();
  const second = emptyScope();
  for (let i = 0; i < MOST_LOGINS - 2; i++) put(first, `pws:https://site${i}.example\nu`, { o: `https://site${i}.example`, u: "u", s: Buffer.from(`sealed-${i}`).toString("base64") });
  for (let i = 0; i < 5; i++) put(second, `pws:https://work${i}.example\nu`, { o: `https://work${i}.example`, u: "u", s: Buffer.from(`sealed-w${i}`).toString("base64") });
  const [a, z] = [P1, P2].sort();
  const view = buildView({ app, [`p:${a}`]: a === P1 ? first : second, [`p:${z}`]: z === P1 ? first : second }, PHONE);
  assert.equal(view.logins.reduce((sum, owner) => sum + owner.logins.length, 0), MOST_LOGINS);
  assert.equal(view.loginsTruncated, true);
  const small = buildView({ app, [`p:${P1}`]: second }, PHONE);
  assert.equal(small.loginsTruncated, false);
  const heavy = emptyScope();
  const seal = "A".repeat(LONGEST_SEALED);
  const fits = Math.floor(MOST_LOGIN_BYTES / (LONGEST_SEALED + escapedBytes("https://big0000.example") + 1));
  for (let i = 0; i < fits + 3; i++) put(heavy, `pws:https://big${String(i).padStart(4, "0")}.example\nu`, { o: `https://big${String(i).padStart(4, "0")}.example`, u: "u", s: seal });
  const bytes = buildView({ app, [`p:${P1}`]: heavy }, PHONE);
  assert.equal(bytes.logins.find((o) => o.owner === P1)?.logins.length, fits);
  assert.equal(bytes.loginsTruncated, true);
  const longOwner = "0" + '"'.repeat(LONGEST_OWNER_ESCAPED_BYTES / 2);
  put(app, `prof:${longOwner}`, { n: "Long", c: "green", i: null, d: false });
  const capped = buildView({ app, [`p:${longOwner}`]: first, [`p:${P1}`]: second }, PHONE);
  assert.deepEqual(capped.logins.find((o) => o.owner === longOwner)?.logins, [], "the phone refuses an owner over its cap, so it costs nothing here");
  assert.equal(capped.logins.find((o) => o.owner === P1)?.logins.length, 5);
  assert.equal(capped.loginsTruncated, false);
  const atCap = '"'.repeat(LONGEST_OWNER_ESCAPED_BYTES / 2);
  put(app, `prof:${atCap}`, { n: "At cap", c: "green", i: null, d: false });
  assert.equal(buildView({ app, [`p:${atCap}`]: second }, PHONE).logins.find((o) => o.owner === atCap)?.logins.length, 5);
});

test("only Base64 seals are offered, and origin, username and seal are charged by their JSON-escaped UTF-8 bytes", () => {
  const app = emptyScope();
  const put = (scope: ScopeState, key: string, v: unknown) => (scope.records[key] = { h: "a", v, o: ["x", 1] });
  put(app, `prof:${P1}`, { n: "Personal", c: "blue", i: null, d: true });
  const scope = emptyScope();
  const escaped = ['"'.repeat(4000), "\u0001".repeat(4000), "\\".repeat(4000), "QUJD\n", "QUJD=", "QU JD", "QUJ", "QUJD===", "=QUJ", "QUJD!", "4pyT"];
  escaped.forEach((s, i) => put(scope, `pws:https://e${i}.example\nu`, { o: `https://e${i}.example`, u: "u", s }));
  const quotes = (n: number) => '"'.repeat(n);
  put(scope, "pws:https://long.example\n" + quotes(LONGEST_USERNAME / 2 + 1), { o: "https://long.example", u: quotes(LONGEST_USERNAME / 2 + 1), s: "QUJD" });
  put(scope, "pws:https://fits.example\n" + quotes(LONGEST_USERNAME / 2), { o: "https://fits.example", u: quotes(LONGEST_USERNAME / 2), s: "QUJD" });
  const owner = buildView({ app, [`p:${P1}`]: scope }, PHONE).logins[0]!;
  assert.deepEqual(owner.logins.map((l) => l.origin), ["https://e10.example", "https://fits.example"], "a username is bounded by its escaped bytes");
  for (const text of ["é😀a", '"\\/', "\u0000\u001f\n\t\b", "\u2028\u2029", "\ud800", "x\udc00y", "\u{1F600}", "plain", ""]) {
    assert.ok(escapedBytes(text) >= Buffer.byteLength(JSON.stringify(text)) - 2, JSON.stringify(text));
    assert.ok(escapedBytes(text) >= Buffer.byteLength(JSON.stringify(text).replaceAll("/", "\\/")) - 2, `${JSON.stringify(text)} with escaped slashes`);
  }
  assert.equal(escapedBytes("é😀a"), 7);
  assert.equal(escapedBytes('"\\/'), 6);
  const charged = emptyScope();
  const name = "ü".repeat(200);
  const perRow = escapedBytes(`https://site0000.example`) + escapedBytes(name) + 8192;
  for (let i = 0; i < Math.floor(MOST_LOGIN_BYTES / perRow) + 2; i++) put(charged, `pws:https://site${String(i).padStart(4, "0")}.example\n${name}`, { o: `https://site${String(i).padStart(4, "0")}.example`, u: name, s: "A".repeat(8192) });
  const cut = buildView({ app, [`p:${P1}`]: charged }, PHONE);
  assert.equal(cut.logins[0]!.logins.length, Math.floor(MOST_LOGIN_BYTES / perRow), "escaped bytes, not UTF-16 units, fill the budget");
  assert.equal(cut.loginsTruncated, true);
});

test("the worst list the companion can emit fits the phone's index file, with room for every row's own fields", () => {
  const app = emptyScope();
  const put = (scope: ScopeState, key: string, v: unknown) => (scope.records[key] = { h: "a", v, o: ["x", 1] });
  put(app, `prof:${P1}`, { n: "Personal", c: "blue", i: null, d: true });
  const username = '"'.repeat(LONGEST_USERNAME / 2);
  const origin = (i: number) => `https://w${String(i).padStart(4, "0")}.example`;
  const perLogin = MOST_LOGIN_BYTES / MOST_LOGINS;
  const written = (text: string) => Buffer.byteLength(text.replaceAll("/", "\\/"));
  const profile = '"'.repeat(LONGEST_PROFILE_ESCAPED_BYTES / 2);
  const header = written(JSON.stringify({ activation: "0".repeat(36), connection: "/".repeat(128), truncated: false, entries: [] })) + 28;
  assert.ok(header <= INDEX_HEADER_BYTES, `${header}`);
  assert.equal(MOST_INDEX_BYTES, MOST_LOGIN_BYTES + MOST_LOGINS * ROW_OVERHEAD + INDEX_HEADER_BYTES);
  const emitted = (sealLength: number) => {
    const scope = emptyScope();
    const seal = "/".repeat(sealLength);
    for (let i = 0; i < MOST_LOGINS; i++) put(scope, `pws:${origin(i)}\n${username}`, { o: origin(i), u: username, s: seal });
    const view = buildView({ app, [`p:${P1}`]: scope }, PHONE);
    const logins = view.logins.flatMap((o) => o.logins);
    const charged = logins.reduce((sum, l) => sum + escapedBytes(l.origin) + escapedBytes(l.username) + escapedBytes(l.sealed), 0);
    assert.ok(charged <= MOST_LOGIN_BYTES && charged > MOST_LOGIN_BYTES * 0.95, `${charged}`);
    const rows = logins.map((l) => written(JSON.stringify({ id: Buffer.alloc(16, 0xff).toString("base64url"), owner: "\"".repeat(LONGEST_OWNER_ESCAPED_BYTES / 2), profile, origin: l.origin, username: l.username, sealed: l.sealed })) + 1);
    for (const [i, row] of rows.entries()) assert.ok(row <= escapedBytes(logins[i]!.origin) + escapedBytes(logins[i]!.username) + escapedBytes(logins[i]!.sealed) + ROW_OVERHEAD, `row ${i}: ${row}`);
    assert.ok(rows.reduce((a, b) => a + b, 0) + header <= MOST_INDEX_BYTES, `${logins.length} rows`);
    return { count: logins.length, truncated: view.loginsTruncated };
  };
  const atTheLimits = emitted(Math.floor((perLogin - escapedBytes(origin(0)) - escapedBytes(username)) / 8) * 4);
  assert.deepEqual(atTheLimits, { count: MOST_LOGINS, truncated: false });
  const sizedByRawBytes = emitted(Math.floor((perLogin - origin(0).length - username.length) / 4) * 4);
  assert.ok(sizedByRawBytes.truncated && sizedByRawBytes.count < MOST_LOGINS, `${sizedByRawBytes.count}`);
});

test("a linked profile names its owner, and the owner's logins appear once", () => {
  const app = emptyScope();
  const put = (scope: ScopeState, key: string, v: unknown) => (scope.records[key] = { h: "a", v, o: ["x", 1] });
  put(app, `prof:${P1}`, { n: "Personal", c: "blue", i: null, d: true });
  put(app, `prof:${P2}`, { n: "Work", c: "red", i: null, d: false });
  put(app, `share:${P2}`, { o: P1 });
  const owner = emptyScope();
  put(owner, "pws:https://shop.example\nada", { o: "https://shop.example", u: "ada", s: "c2VhbGVkLWFkYQ==" });
  const view = buildView({ app, [`p:${P1}`]: owner, [`p:${P2}`]: emptyScope() }, PHONE);
  const byId = new Map(view.profiles.map((p) => [p.syncId, p]));
  assert.equal(byId.get(P1)?.loginsOwner, P1);
  assert.equal(byId.get(P2)?.loginsOwner, P1);
  assert.deepEqual(view.logins.map((o) => [o.owner, o.logins.length]), [[P1, 1]]);
});

test("an owner with no logins is listed empty", () => {
  const app = emptyScope();
  app.records[`prof:${P1}`] = { h: "a", v: { n: "Personal", c: "blue", i: null, d: true }, o: ["x", 1] };
  assert.deepEqual(buildView({ app, [`p:${P1}`]: emptyScope() }, PHONE).logins, [{ owner: P1, logins: [] }]);
  assert.deepEqual(buildView({ app }, PHONE).logins, [{ owner: P1, logins: [] }]);
});

test("only an origin a browser would write back unchanged, over https, can be filled", () => {
  const fine = ["https://shop.example", "https://shop.example:8443", "https://a.b-c.shop.example", "https://xn--bcher-kva.example", "https://my_host.example", "https://shop.example.", "https://192.168.1.10", "https://192.168.1.10:8443", "https://localhost", "https://shop.0xg", "https://0xcafe.example", "https://a.0x-ray"];
  const refused = [
    "http://shop.example",
    "https://shop.example/",
    "https://shop.example:443",
    "https://shop.example:0",
    "https://shop.example:65536",
    "https://shop.example:08443",
    "https://Shop.example",
    "https://user@shop.example",
    "https://user:pass@shop.example",
    "https://shop.example?next=https://evil.example",
    "https://shop.example#frag",
    "https://shop.example\\evil.example",
    "https://shop.example\u0000.evil.example",
    "https://shop%2eexample",
    "https://b\u00fccher.example",
    "https://shop..example",
    "https://-shop.example",
    "https://shop-.example",
    "https://.shop.example",
    "https://[::1]",
    "https://2130706433",
    "https://0x7f.0.0.1",
    "https://a.0x",
    "https://a.0x1f",
    "https://a.0XFF",
    "https://127.1",
    "https://127.0.0.01",
    "https://256.1.1.1",
    "https://1.2.3.4.5",
    "https://shop.example\n",
    " https://shop.example",
    "https://",
    "https://:8443",
    "ftp://shop.example",
    "javascript:alert(1)",
    `https://${"a".repeat(64)}.example`,
    `https://${Array(130).fill("a").join(".")}`,
  ];
  assert.deepEqual(fine.filter((o) => !fillableOrigin(o)), []);
  assert.deepEqual(refused.filter((o) => fillableOrigin(o)), []);
});

test("a record holding one time many times over keeps its other times when the phone adds a visit", async () => {
  const { folder, mac, phone } = await joined();
  const url = "https://repeat.example/";
  const older = Array.from({ length: 49 }, (_, i) => START - 3 * DAY + i * 60_000);
  const repeated = START - 2 * DAY;
  const writer = new Clock("foreign0000000000000000000", null, () => folder.now);
  const vt = [...older, ...Array.from({ length: 50 }, () => repeated)];
  const ops = [{ k: `h:${url}`, h: writer.tick(), v: { t: "Repeat", n: vt.length, vt } }];
  folder.add(s1, JSON.stringify({ v: 1, kind: "log", device: "foreign0000000000000000000", seq: 1, at: folder.now, ops } satisfies LogFile));
  folder.now += 15_000;
  const visit = START - DAY;
  await phone.cycle({ visits: [{ u: url, t: "Repeat", vt: [visit], p: P1 }] });
  await mac.sync([s1]);
  const kept = (mac.scopes[s1]!.records[`h:${url}`]!.v as { vt: number[] }).vt;
  assert.deepEqual(kept, [...older.slice(1), repeated, visit]);
});

test("a remote record's visits a millisecond apart stay apart when the phone adds its own", async () => {
  const { folder, mac, phone } = await joined();
  const url = "https://close.example/";
  const at = START - DAY;
  const writer = new Clock("foreign0000000000000000000", null, () => folder.now);
  const ops = [{ k: `h:${url}`, h: writer.tick(), v: { t: "Close", n: 2, vt: [at, at + 1] } }];
  folder.add(s1, JSON.stringify({ v: 1, kind: "log", device: "foreign0000000000000000000", seq: 1, at: folder.now, ops } satisfies LogFile));
  folder.now += 15_000;
  await phone.cycle({ visits: [{ u: url, t: "Close", vt: [at - 1, at + 10], p: P1 }] });
  await mac.sync([s1]);
  assert.deepEqual((mac.scopes[s1]!.records[`h:${url}`]!.v as { vt: number[] }).vt, [at - 1, at + 1, at + 10]);
});

test("a phone visit within a millisecond of a remote record's newest visit isn't due again", async () => {
  const { folder, phone } = await joined();
  const url = "https://covered.example/";
  const at = START - DAY;
  await phone.cycle({ visits: [{ u: url, t: "Covered", vt: [at + 2], p: P1 }] });
  folder.now += 60_000;
  const writer = new Clock("foreign0000000000000000000", null, () => folder.now);
  const ops = [{ k: `h:${url}`, h: writer.tick(), v: { t: "Covered", n: 2, vt: [at, at + 1] } }];
  folder.add(s1, JSON.stringify({ v: 1, kind: "log", device: "foreign0000000000000000000", seq: 1, at: folder.now, ops } satisfies LogFile));
  folder.now += 15_000;
  const out = await phone.cycle({ visits: null });
  assert.ok(!out.visitsDue.includes(url), "the remote visit a millisecond away already covers it");
});

test("companionSendPublished distinguishes queued, deleted-space, published, and acknowledged sends", async () => {
  const { folder, mac, phone } = await joined();
  mac.put("app", `prof:${P2}`, { n: "Work", c: "green", i: null });
  await mac.sync(["app"]);
  await phone.cycle();

  assert.equal(companionSend({ profile: P2, key: "send-deleted-space", u: "https://work.example/", t: "Work", to: MAC, at: folder.now }).saved, true);
  assert.deepEqual(companionSendPublished({ key: "send-deleted-space" }), { published: false, state: "queued" });
  folder.now += 1000;
  mac.remove("app", `prof:${P2}`);
  await mac.sync(["app"]);
  const afterDelete = await phone.cycle();
  assert.equal(afterDelete.status, "ok");
  assert.deepEqual(companionSendPublished({ key: "send-deleted-space" }), { published: false, state: "missingSpace" });

  assert.equal(companionSend({ profile: P1, key: "send-live-space", u: "https://live.example/", t: "Live", to: MAC, at: folder.now }).saved, true);
  assert.deepEqual(companionSendPublished({ key: "send-live-space" }), { published: false, state: "queued" });
  folder.now += 1000;
  const afterPublish = await phone.cycle();
  assert.equal(afterPublish.status, "ok");
  assert.deepEqual(companionSendPublished({ key: "send-live-space" }), { published: true, state: "published" });

  folder.chain = false;
  const offlineCycle = await phone.cycle();
  assert.equal(offlineCycle.status, "missing");
  assert.deepEqual(companionSendPublished({ key: "send-live-space" }), { published: true, state: "published" });

  folder.chain = true;
  await mac.sync([s1]);
  mac.remove(s1, "send:send-live-space");
  await mac.sync([s1]);
  await phone.cycle();
  assert.deepEqual(companionSendPublished({ key: "send-live-space" }), { published: true, state: "published" });
});

test("companionSendPublished keeps a send queued while app files are still downloading and publishes once they arrive", async () => {
  const { folder, phone } = await joined();
  await phone.cycle();
  assert.equal(companionSend({ profile: P1, key: "send-pending-app", u: "https://pending.example/", t: "Pending", to: MAC, at: folder.now }).saved, true);

  const nextFolder = new Folder();
  nextFolder.now = folder.now + 1000;
  const nextMac = new Mac(nextFolder, MAC);
  nextMac.put("app", `prof:${P1}`, { n: "Personal", c: "blue", i: null });
  nextMac.put("app", `dev:${MAC}`, { n: "Mac", k: "mac", f: ["send"] });
  await nextMac.sync(["app"]);

  Object.assign(phone, { folder: nextFolder });
  companionChangeFolder({ folder: "next-folder" });
  const baseHost = phone.host();
  (globalThis as { __host?: Host }).__host = {
    ...baseHost,
    read: (scope, known) => {
      const listing = JSON.parse(baseHost.read(scope, known)) as Listing;
      if (scope !== "app") return JSON.stringify(listing);
      return JSON.stringify({
        files: [],
        pending: listing.files.map((f) => f.id),
        damaged: listing.damaged,
        present: listing.present,
      } satisfies Listing);
    },
  };
  await runCompanionCycle({ name: "iPhone", now: nextFolder.now, tabs: [], visits: null });
  assert.deepEqual(companionSendPublished({ key: "send-pending-app" }), { published: false, state: "queued" });

  nextFolder.now += 1000;
  await phone.cycle();
  assert.deepEqual(companionSendPublished({ key: "send-pending-app" }), { published: true, state: "published" });
});

test("companionSendPublished reports oversized sends skipped by the Drive payload limit", async () => {
  const { folder, phone } = await joined();
  const options = { drivePayloadBytes: 2048 };
  await phone.cycle(options);
  assert.equal(companionSend({ profile: P1, key: "send-oversized", u: "https://oversized.example/", t: "x".repeat(4096), to: MAC, at: folder.now }).saved, true);
  folder.now += 1000;
  const out = await phone.cycle(options);
  assert.equal(out.status, "ok");
  assert.deepEqual(companionSendPublished({ key: "send-oversized" }), { published: false, state: "oversized" });
});
