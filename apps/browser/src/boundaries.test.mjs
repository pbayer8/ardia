import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import inventory from "./boundaries.json" with { type: "json" };
import { evaluateCalls, listenerCalls as parsedListenerCalls, messageCalls, rustTestOnlyFiles } from "../../../scripts/security/boundary-detectors.mjs";

const ROOT = fileURLToPath(new URL("../../../", import.meta.url));
const onDisk = new Map();
const readFromDisk = (path) => {
  if (!onDisk.has(path)) onDisk.set(path, readFileSync(join(ROOT, path), "utf8"));
  return onDisk.get(path);
};
const walk = (dir, pick) =>
  readdirSync(join(ROOT, dir), { withFileTypes: true }).flatMap((entry) => {
    const path = `${dir}/${entry.name}`;
    if (entry.isDirectory()) return entry.name === "node_modules" || entry.name === "test-native" || entry.name === "fixtures" ? [] : walk(path, pick);
    return pick(entry.name) ? [path] : [];
  });
const matches = (text, pattern) => [...text.matchAll(pattern)].map((m) => m[1]);
const count = (text, pattern) => [...text.matchAll(pattern)].length;
const unique = (list) => [...new Set(list)].sort();
const notTest = (name) => !/\.test\.|\.d\.ts$/.test(name);

const PAGE_SCRIPT = "packages/ardiacore/ios/page_script.js";

const KIND = /^[A-Za-z0-9_.:-]+$/;
const PLUGIN_METHOD_CASE = /case "([^"\n]*)":/g;
const quoted = (text, pattern) => [...text.matchAll(pattern)].map((m) => m[1] ?? m[2]);
const NATIVE_ADD_LISTENER = /(?:const|let|var)\s+(\w+)\s*=\s*(?:[\w.]+\s*&&\s*)?(?:window\.)?EventTarget\.prototype\.addEventListener\b|(\w+):\s*(?:window\.)?EventTarget\.prototype\.addEventListener\b/g;

function listenerAliases(text) {
  const aliases = new Set(["listen", "addListener"]);
  for (const m of text.matchAll(NATIVE_ADD_LISTENER)) aliases.add(m[1] ?? m[2]);
  for (const alias of [...aliases]) for (const m of text.matchAll(new RegExp(String.raw`(\w+):\s*${alias}\b`, "g"))) aliases.add(m[1]);
  return [...aliases];
}

function listenerPatterns(text) {
  const aliases = listenerAliases(text);
  const through = String.raw`|\bapply\(\s*(?:${aliases.join("|")})\s*,\s*[^,\[\]]+,\s*\[\s*`;
  return {
    named: new RegExp(String.raw`(?:addEventListener\(\s*${through})["']([^"']+)["']`, "g"),
    calls: new RegExp(String.raw`addEventListener\(|\bapply\(\s*(?:${aliases.join("|")})\s*,`, "g"),
  };
}

const CRATES = "crates";
const RUST_SCRIPT_HANDLER = /\b(?:method_id|method|sel!)\s*\(\s*userContentController\s*:\s*didReceiveScriptMessage\s*:/g;
const RUST_SCHEME_HANDLER = /\b(?:method_id|method|sel!)\s*\(\s*webView\s*:\s*startURLSchemeTask\s*:/g;
const RUST_EXTERNAL_DROP = /\bExternal(?:Paths|Items)\b/g;
const RUST_TOKEN = /->|=>|::|[A-Za-z_][A-Za-z0-9_]*|'[A-Za-z_][A-Za-z0-9_]*|\S/g;

function rustAdapterImpls(text) {
  const tokens = [...text.matchAll(RUST_TOKEN)].map((m) => m[0]);
  const skipAngles = (at) => {
    if (tokens[at] !== "<") return at;
    let depth = 0;
    for (let i = at; i < tokens.length; i++) {
      if (tokens[i] === "<") depth++;
      else if (tokens[i] === ">" && --depth === 0) return i + 1;
    }
    return tokens.length;
  };
  const path = (at) => {
    const names = [];
    let i = tokens[at] === "::" ? at + 1 : at;
    while (/^[A-Za-z_]/.test(tokens[i] ?? "")) {
      names.push(tokens[i]);
      i = skipAngles(i + 1);
      if (tokens[i] !== "::") break;
      i++;
    }
    return { names, next: i };
  };
  const found = [];
  tokens.forEach((token, at) => {
    if (token !== "impl") return;
    const trait = path(skipAngles(at + 1));
    if (trait.names.at(-1) !== "Adapter" || tokens[trait.next] !== "for") return;
    const target = path(trait.next + 1);
    if (target.names.length) found.push(target.names.at(-1));
  });
  return found;
}
const RUST_SOCKET_AREA = /^\s*area: "([^"\n]*)",/gm;
const RUST_TABLE_METHOD = /^\s*name: "([^".\n]*)\.[^"\n]*",/gm;
const RUST_TABLE_DIR = "crates/ardia-app/src/control_ops/";
const ALL_RUST_FILES = walk(CRATES, (n) => n.endsWith(".rs"));
const rustSources = (read) => {
  const testOnly = rustTestOnlyFiles(ALL_RUST_FILES, read);
  return ALL_RUST_FILES.filter((f) => !testOnly.has(f));
};

const listenedEvents = (text) => matches(text, listenerPatterns(text).named);

function detectedEntries(read = readFromDisk) {
  const entries = [];
  const outside = [];
  entries.outside = outside;
  const add = (surface, key, extra = {}) => entries.push({ id: `${surface}:${key}`, ...extra });
  const addKinds = (surface, kinds, where) => {
    for (const kind of unique(kinds)) {
      if (KIND.test(kind)) add(surface, kind);
      else outside.push(`${where}: ${JSON.stringify(kind)}`);
    }
  };

  const pageScript = read(PAGE_SCRIPT);
  const pageListeners = parsedListenerCalls(PAGE_SCRIPT, pageScript);
  const pageMessages = messageCalls(PAGE_SCRIPT, pageScript);
  addKinds("chromium-page-message", pageMessages.filter((m) => !m.computed).map((m) => m.name), "a Chromium page message kind");
  add("page-script-message-count", "page_script.js", { count: pageMessages.length });
  addKinds("page-script-listener", pageListeners.filter((l) => !l.computed).map((l) => l.name), "a page script event name");
  add("page-script-listener-count", "page_script.js", { count: pageListeners.length });

  for (const f of walk("apps/browser/src", (n) => /\.(ts|tsx)$/.test(n) && notTest(n))) {
    const n = evaluateCalls(f, read(f));
    if (n) add("evaluate-result", f.slice("apps/browser/src/".length), { count: n });
  }

  for (const f of walk("apps/browser/src/state/sync", (n) => n.endsWith(".ts") && notTest(n))) {
    const file = f.slice("apps/browser/src/state/sync/".length);
    for (const [, name, many] of read(f).matchAll(/^export function (\w+)\((?:(?!^export )[\s\S])*?\): (?:Adapter|ExtensionsAdapter|\(forced: boolean\) => Adapter)(\[\])? \{$/gm))
      add(many ? "sync-adapter-set" : "sync-adapter", `${file}#${name}`);
    for (const name of matches(read(f), /^export const (\w+): Adapter = /gm)) add("sync-adapter", `${file}#${name}`);
  }

  const channelApi = read("apps/browser/src/state/plugins/channelApi.ts");
  addKinds("plugin-method", quoted(channelApi, PLUGIN_METHOD_CASE), "a plugin method name");

  const catalog = read("apps/browser/src/state/automation/socketCatalog.ts");
  const families = /SOCKET_FAMILIES = \[([^\]]+)\]/.exec(catalog)[1];
  for (const family of matches(families, /"([a-z_]+)"/g)) add("socket-family", family);

  for (const f of walk("apps/browser/src/state", (n) => n.endsWith(".ts") && notTest(n))) {
    const n = count(read(f), /settings: \{ ?\.\.\.(?:s|state|before|now|prev|get\(\))\.settings\b/g);
    if (n) add("raw-settings-write", f.slice("apps/browser/src/".length), { count: n });
  }

  const rustFiles = rustSources(read);
  for (const f of rustFiles) {
    const text = read(f);
    const file = f.slice(CRATES.length + 1);
    const handlers = count(text, RUST_SCRIPT_HANDLER);
    if (handlers) add("rust-webkit-handler", file, { count: handlers });
    const schemes = count(text, RUST_SCHEME_HANDLER);
    if (schemes) add("rust-scheme-handler", file, { count: schemes });
    const drops = count(text, RUST_EXTERNAL_DROP);
    if (drops) add("rust-external-drop", file, { count: drops });
    for (const name of rustAdapterImpls(text)) add("rust-sync-adapter", `${file}#${name}`);
  }
  const tables = rustFiles.filter((f) => f.startsWith(RUST_TABLE_DIR) && read(f).includes("SocketMethod {"));
  const areas = [...matches(read(`${CRATES}/ardia-app/src/control_protocol.rs`), RUST_SOCKET_AREA), ...tables.flatMap((f) => matches(read(f), RUST_TABLE_METHOD))];
  for (const area of unique(areas)) {
    if (KIND.test(area)) add("rust-socket-area", area, { count: areas.filter((a) => a === area).length });
    else outside.push(`a Rust socket method area: ${JSON.stringify(area)}`);
  }
  return entries;
}

const rows = inventory.rows;
const rowById = new Map(rows.map((r) => [r.id, r]));

test("every boundary row is unique, says where its input comes from and names the check that guards it", () => {
  assert.equal(rowById.size, rows.length, "no row twice");
  for (const row of rows) {
    assert.match(row.id, /^[a-z-]+:.+$/, row.id);
    assert.ok(inventory.sources[row.source], `${row.id}: source ${row.source} is one of ${Object.keys(inventory.sources).join(", ")}`);
    assert.equal(typeof row.guard, "string", `${row.id}: says what guards it`);
    assert.ok(row.guard.length >= 8, `${row.id}: guard`);
  }
});

test("every check a row names still exists where the row says", () => {
  for (const row of rows) {
    for (const ref of row.checks ?? []) {
      const [path, symbol] = ref.split("#");
      assert.ok(existsSync(join(ROOT, path)), `${row.id}: ${path} exists`);
      if (symbol) assert.ok(readFromDisk(path).includes(symbol), `${row.id}: ${path} still has ${symbol}`);
    }
  }
});

function unlisted(found) {
  const detectedIds = new Set(found.map((e) => e.id));
  return {
    missing: found.filter((e) => !rowById.has(e.id)).map((e) => e.id),
    changed: found.filter((e) => rowById.has(e.id) && e.count !== undefined && rowById.get(e.id).count !== e.count).map((e) => `${e.id}: ${rowById.get(e.id).count} -> ${e.count}`),
    gone: rows.filter((r) => r.detected !== false && !detectedIds.has(r.id)).map((r) => r.id),
    outside: found.outside ?? [],
  };
}

test("every place page, sync, plugin, socket or other-app data enters the browser is in the boundary table", () => {
  const { missing, changed, gone, outside } = unlisted(detectedEntries());
  assert.deepEqual(outside, [], "a kind or event name outside the inventory's grammar (letters, digits, _ . : -): rename it, or the table can't hold its row");
  const advice = "Add or update its row in apps/browser/src/boundaries.json and name the check that guards it (docs/security-testing.md).";
  assert.deepEqual(missing, [], `new entry points with no row. ${advice}`);
  assert.deepEqual(changed, [], `entry points whose call count changed. ${advice}`);
  assert.deepEqual(gone, [], "rows whose entry point is gone: remove them, or mark a hand-kept row detected: false");
});

const withAdded = (additions) => (path) => readFromDisk(path) + (additions[path] ? `\n${/\.(?:m?js|tsx?)$/.test(path) ? ";\n" : ""}${additions[path]}\n` : "");

const NO_ROW_TS = "apps/browser/src/state/site/contentBlocking.ts";
const ROW_TS = "apps/browser/src/state/site/translate.ts";
const NEW_EVALUATE = "evaluate-result:state/site/contentBlocking.ts";

const PROMISED_FORMS = {
  "TypeScript (parsed): evaluate": [
    { form: "a plain call", code: "void web.evaluate(code);" },
    { form: "an optional-chained receiver", code: "void web?.evaluate(code);" },
    { form: "an optional call", code: "void web.evaluate?.(code);" },
    { form: "a function type in the generic", code: "void web.evaluate<() => void>(code);" },
    { form: "a nested generic", code: "void web?.evaluate<Array<Record<string, string>>>(code);" },
    { form: "computed access by name", code: 'void web["evaluate"](code);' },
    { form: "a destructured binding", code: "const { evaluate } = web;\nvoid evaluate(code);" },
    { form: "a renamed destructured binding", code: "const { evaluate: run } = web;\nvoid run(code);" },
    { form: "an alias variable", code: "const ev = web.evaluate;\nvoid ev(code);" },
    { form: "call and apply", code: "void web.evaluate.call(web, code);\nvoid web.evaluate.apply(web, [code]);" },
    { form: "a cast callee", code: "void (web.evaluate as (c: string) => Promise<unknown>)(code);" },
    { form: "an alias passed through an object and destructured", code: "const kit = { look: web.evaluate };\nconst { look } = kit;\nvoid look(code);" },
    { form: "an instantiation expression held in a variable", code: "const runFixture = web.evaluate<unknown>;\nvoid runFixture(code);" },
    { form: "a parenthesized computed key", code: 'void web[("evaluate")](code);' },
  ].map((f) => ({ ...f, file: NO_ROW_TS, missing: NEW_EVALUATE })).concat([{ form: "one more call in a file with a row", file: ROW_TS, code: "void webviews.get(tabId)?.evaluate?.(code);", changed: "evaluate-result:state/site/translate.ts" }]),
  "page_script.js (parsed): listeners": [
    { form: "addEventListener", code: 'window.addEventListener("fixture-a", f);', missing: "page-script-listener:fixture-a" },
    { form: "the event name on the next line", code: 'document.addEventListener(\n  "fixture-b",\n  f,\n);', missing: "page-script-listener:fixture-b" },
    { form: "an optional call", code: 'window.addEventListener?.("fixture-c", f);', missing: "page-script-listener:fixture-c" },
    { form: "apply through a variable alias", code: 'const listenOnFixture = window.EventTarget && EventTarget.prototype.addEventListener;\napply(listenOnFixture, window, ["fixture-d", f]);', missing: "page-script-listener:fixture-d" },
    { form: "apply through a destructured alias", code: 'const { addEventListener: hearFixture } = EventTarget.prototype;\napply(hearFixture, window, ["fixture-e", f]);', missing: "page-script-listener:fixture-e" },
    { form: "an alias's call", code: 'const { addEventListener: hearFixture } = EventTarget.prototype;\nhearFixture.call(window, "fixture-f", f);', missing: "page-script-listener:fixture-f" },
    { form: "Reflect.apply", code: 'Reflect.apply(EventTarget.prototype.addEventListener, window, ["fixture-g", f]);', missing: "page-script-listener:fixture-g" },
    { form: "an alias passed through an object and destructured", code: 'const kitFixture = { onFixture: EventTarget.prototype.addEventListener };\nconst { onFixture } = kitFixture;\napply(onFixture, document, ["fixture-h", f]);', missing: "page-script-listener:fixture-h" },
    { form: "the global addEventListener", code: 'addEventListener("fixture-i", f);', missing: "page-script-listener:fixture-i" },
    { form: "a key of an object passed to a function and destructured there", code: 'kitFixture({ hearKey: EventTarget.prototype.addEventListener });\nfunction kitFixture(env) {\n  const { hearKey } = env;\n  apply(hearKey, document, ["fixture-j", f]);\n}', missing: "page-script-listener:fixture-j" },
    { form: "a computed event name", code: "window.addEventListener(fixtureType, f);", changed: "page-script-listener-count:page_script.js" },
    { form: "a local function that shares an alias's name doesn't count", code: "function shadowFixture() {\n  const listen = () => 1;\n  listen();\n}", unchanged: "page-script-listener-count:page_script.js" },
    { form: "an event name outside the grammar fails", code: 'window.addEventListener("has space", f);', outside: '"has space"' },
  ].map((f) => ({ ...f, file: PAGE_SCRIPT })),
  "page_script.js (parsed): messages": [
    { form: "send", code: 'send("fixtureKind", {});', missing: "chromium-page-message:fixtureKind" },
    { form: "a kind beginning with a digit", code: 'send("2fa", {});', missing: "chromium-page-message:2fa" },
    { form: "single quotes and a hyphen", code: "send('pick-done', {});", missing: "chromium-page-message:pick-done" },
    { form: "a template literal", code: "send(`fixture.dotted`, {});", missing: "chromium-page-message:fixture.dotted" },
    { form: "an alias of send", code: 'const sendFixture = send;\nsendFixture("aliasedKind", {});', missing: "chromium-page-message:aliasedKind" },
    { form: "a computed kind", code: "send(fixtureKind, {});", changed: "page-script-message-count:page_script.js" },
    { form: "a call through a locally assigned object property", code: 'const bridgeFixture = { publish: send };\nbridgeFixture.publish("bridgedKind", {});', missing: "chromium-page-message:bridgedKind" },
    { form: "a kind with a space fails", code: 'send("has space", {});', outside: '"has space"' },
    { form: "an empty kind fails", code: 'send("", {});', outside: '""' },
  ].map((f) => ({ ...f, file: PAGE_SCRIPT })),
  "Rust (pattern)": [
    { form: "a WebKit script message handler in a file with no row", file: "crates/ardia-app/src/ipc.rs", code: "#[unsafe(method(userContentController:didReceiveScriptMessage:))]", missing: "rust-webkit-handler:ardia-app/src/ipc.rs" },
    { form: "a reply handler in a file with no row", file: "crates/ardia-app/src/ipc.rs", code: "#[unsafe(method(userContentController:didReceiveScriptMessage:replyHandler:))]", missing: "rust-webkit-handler:ardia-app/src/ipc.rs" },
    { form: "a handler added at run time with sel!", file: "crates/ardia-app/src/ipc.rs", code: "let handler = sel!(userContentController:didReceiveScriptMessage:);", missing: "rust-webkit-handler:ardia-app/src/ipc.rs" },
    { form: "whitespace inside the selector", file: "crates/ardia-app/src/ipc.rs", code: "#[unsafe(method( userContentController: didReceiveScriptMessage:))]", missing: "rust-webkit-handler:ardia-app/src/ipc.rs" },
    { form: "a space before the selector's parenthesis in sel!", file: "crates/ardia-app/src/ipc.rs", code: "let handler = sel! (userContentController:didReceiveScriptMessage:);", missing: "rust-webkit-handler:ardia-app/src/ipc.rs" },
    { form: "a handler declared with method_id", file: "crates/ardia-app/src/ipc.rs", code: "#[unsafe(method_id(userContentController:didReceiveScriptMessage:))]", missing: "rust-webkit-handler:ardia-app/src/ipc.rs" },
    { form: "one more handler in a file with a row", file: "crates/ardia-app/src/webkit/page.rs", code: "#[unsafe(method(userContentController:didReceiveScriptMessage:))]", changed: "rust-webkit-handler:ardia-app/src/webkit/page.rs" },
    { form: "a URL scheme handler", file: "crates/ardia-app/src/ipc.rs", code: "#[unsafe(method(webView:startURLSchemeTask:))]", missing: "rust-scheme-handler:ardia-app/src/ipc.rs" },
    { form: "a URL scheme handler with whitespace in its selector", file: "crates/ardia-app/src/ipc.rs", code: "#[unsafe(method( webView : startURLSchemeTask: ))]", missing: "rust-scheme-handler:ardia-app/src/ipc.rs" },
    { form: "a file drop from another app", file: "crates/ardia-ui/src/sidebar/footer.rs", code: "fn fixture() { div().on_drop(move |paths: &gpui::ExternalPaths, w, cx| {}); }", missing: "rust-external-drop:ardia-ui/src/sidebar/footer.rs" },
    { form: "a link or text drop from another app", file: "crates/ardia-ui/src/sidebar/footer.rs", code: "fn fixture() { div().on_drop(move |items: &gpui::ExternalItems, w, cx| {}); }", missing: "rust-external-drop:ardia-ui/src/sidebar/footer.rs" },
    { form: "one more drop in a file with a row", file: "crates/ardia-ui/src/window/browser_window.rs", code: "fn fixture(paths: &gpui::ExternalPaths) {}", changed: "rust-external-drop:ardia-ui/src/window/browser_window.rs" },
    { form: "a sync adapter", file: "crates/ardia-app/src/sync_engine/adapters/tabs.rs", code: "impl Adapter for FixtureAdapter {}", missing: "rust-sync-adapter:ardia-app/src/sync_engine/adapters/tabs.rs#FixtureAdapter" },
    { form: "an indented sync adapter inside a module", file: "crates/ardia-app/src/sync_engine/adapters/tabs.rs", code: "mod fixture {\n    impl Adapter for IndentedAdapter {}\n}", missing: "rust-sync-adapter:ardia-app/src/sync_engine/adapters/tabs.rs#IndentedAdapter" },
    { form: "a trait-qualified sync adapter", file: "crates/ardia-app/src/sync_engine/adapters/tabs.rs", code: "impl ardia_state::sync_engine::scope::Adapter for QualifiedAdapter {}", missing: "rust-sync-adapter:ardia-app/src/sync_engine/adapters/tabs.rs#QualifiedAdapter" },
    { form: "a generic sync adapter for a qualified type", file: "crates/ardia-app/src/sync_engine/adapters/tabs.rs", code: "impl<T: Send> super::Adapter for crate::fixture::GenericAdapter<T> {}", missing: "rust-sync-adapter:ardia-app/src/sync_engine/adapters/tabs.rs#GenericAdapter" },
    { form: "nested generic bounds", file: "crates/ardia-app/src/sync_engine/adapters/tabs.rs", code: "impl<A: Adapter<Item = Vec<Option<B>>>, B, F: Fn(A) -> B> Adapter for NestedAdapter<A, B, F> {}", missing: "rust-sync-adapter:ardia-app/src/sync_engine/adapters/tabs.rs#NestedAdapter" },
    { form: "generics over several lines", file: "crates/ardia-app/src/sync_engine/adapters/tabs.rs", code: "impl<\n    A: Adapter,\n    B: Clone,\n> Adapter\n    for MultilineAdapter<A, B>\n{}", missing: "rust-sync-adapter:ardia-app/src/sync_engine/adapters/tabs.rs#MultilineAdapter" },
    { form: "an absolute trait path", file: "crates/ardia-app/src/sync_engine/adapters/tabs.rs", code: "impl ::ardia_state::sync_engine::scope::Adapter for AbsoluteAdapter {}", missing: "rust-sync-adapter:ardia-app/src/sync_engine/adapters/tabs.rs#AbsoluteAdapter" },
    { form: "an impl of another trait named like Adapter doesn't count", file: "crates/ardia-app/src/sync_engine/adapters/tabs.rs", code: "impl FixtureAdapterLike for Thing {}\nimpl Adapters for Other {}", unchanged: "rust-sync-adapter:ardia-app/src/sync_engine/adapters/tabs.rs" },
    { form: "an Adapter impl in a #[cfg(test)] module doesn't count", file: "crates/ardia-app/src/sync_engine/adapters/tests_support.rs", code: "impl Adapter for TestOnlySupportAdapter {}", unchanged: "rust-sync-adapter:ardia-app/src/sync_engine/adapters/tests_support.rs" },
    { form: "an Adapter impl in a #[cfg(all(test, unix))] module doesn't count", file: "crates/ardia-app/src/sync_engine/growth_invariants.rs", code: "impl Adapter for TestOnlyGrowthAdapter {}", unchanged: "rust-sync-adapter:ardia-app/src/sync_engine/growth_invariants.rs" },
    { form: "a socket method in an area with a row", file: "crates/ardia-app/src/control_protocol.rs", code: '    area: "tabs",', changed: "rust-socket-area:tabs" },
    { form: "a socket method in a new area", file: "crates/ardia-app/src/control_protocol.rs", code: '    area: "fixture",', missing: "rust-socket-area:fixture" },
    { form: "a socket area outside the grammar fails", file: "crates/ardia-app/src/control_protocol.rs", code: '    area: "has space",', outside: '"has space"' },
    { form: "a table method in an area with a row", file: "crates/ardia-app/src/control_ops/splits.rs", code: '    name: "splits.fixture",', changed: "rust-socket-area:splits" },
    { form: "a table method in a new area", file: "crates/ardia-app/src/control_ops/splits.rs", code: '    name: "fixture.list",', missing: "rust-socket-area:fixture" },
  ],
  "Other tables (pattern)": [
    { form: 'a plugin method case "…":', file: "apps/browser/src/state/plugins/channelApi.ts", code: 'switch (method) { case "tabs.read-all": break; }', missing: "plugin-method:tabs.read-all" },
  ],
};

for (const [group, forms] of Object.entries(PROMISED_FORMS))
  test(`${group}: each promised form raises a missing row or a changed count when it appears in new code`, () => {
    for (const { form, file, code, missing, changed, unchanged, outside } of forms) {
      const found = unlisted(detectedEntries(withAdded({ [file]: code })));
      if (unchanged) assert.ok(!found.changed.some((c) => c.startsWith(`${unchanged}:`)) && found.missing.length === 0, `${form}: expected nothing new, got ${JSON.stringify([...found.changed, ...found.missing])}`);
      if (outside) assert.ok(found.outside.some((o) => o.endsWith(`: ${outside}`)), `${form}: expected ${outside} to fail the grammar, got ${JSON.stringify(found.outside)}`);
      if (missing) assert.ok(found.missing.includes(missing), `${form}: expected ${missing} to be reported, got ${JSON.stringify(found.missing)}`);
      if (changed) assert.ok(found.changed.some((c) => c.startsWith(`${changed}:`)), `${form}: expected ${changed} to be reported as changed, got ${JSON.stringify(found.changed)}`);
    }
  });

const customEventsIn = (path, text) => (path.endsWith(".js") ? parsedListenerCalls(path, text).map((l) => l.name).filter(Boolean) : listenedEvents(text)).filter((event) => /[-:]|ardia/i.test(event) && !inventory.customEvents?.[event]);

test("no page script listens for a DOM event a page can name itself", () => {
  for (const f of [PAGE_SCRIPT]) assert.deepEqual(customEventsIn(f, readFromDisk(f)), [], `${f}: a custom DOM event any page can dispatch needs a row in customEvents and a trusted-sender check`);
  assert.deepEqual(customEventsIn("fixture.js", 'const { addEventListener: hear } = EventTarget.prototype; document.addEventListener("ardia-hide-element", f); apply(hear, document, ["ardia-pick", f]);'), ["ardia-hide-element", "ardia-pick"]);
});

test("Rust test-only modules are skipped without hiding production modules", () => {
  const files = {
    "crates/demo/src/lib.rs": [
      "#[cfg(test)] mod unit_only;",
      "#[cfg(all(test, unix))] pub(crate) mod unix_only;",
      "#[cfg(test)] #[path = \"custom_cases.rs\"] mod cases;",
      "#[cfg(test)] mod dir_suite;",
      "#[cfg(any(test, windows))] pub mod prod_or_test;",
      "#[cfg(not(test))] mod prod_only;",
      "#[cfg(test)] pub fn helper() {}",
      "mod after_test_fn;",
      "const LITERAL: &str = \"#[cfg(test)] mod fake_skip;\";",
      "mod fake_skip;",
      "#[cfg(test)] mod shared_both;",
      "#[path = \"shared_both.rs\"] mod prod_shared_both;",
      "mod inner_cfg_file;",
    ].join("\n"),
    "crates/demo/src/unit_only.rs": "impl Adapter for UnitOnlyAdapter {}",
    "crates/demo/src/unix_only.rs": "impl Adapter for UnixOnlyAdapter {}",
    "crates/demo/src/custom_cases.rs": "impl Adapter for CasesAdapter {}",
    "crates/demo/src/dir_suite/mod.rs": "pub mod child;",
    "crates/demo/src/dir_suite/child.rs": "impl Adapter for ChildAdapter {}",
    "crates/demo/src/prod_or_test.rs": "impl Adapter for ProdOrTestAdapter {}",
    "crates/demo/src/prod_only.rs": "impl Adapter for ProdOnlyAdapter {}",
    "crates/demo/src/after_test_fn.rs": "impl Adapter for AfterTestFnAdapter {}",
    "crates/demo/src/fake_skip.rs": "impl Adapter for FakeSkipAdapter {}",
    "crates/demo/src/shared_both.rs": "impl Adapter for SharedBothAdapter {}",
    "crates/demo/src/inner_cfg_file.rs": "#![cfg(all(test, unix))]\nmod inner_child;",
    "crates/demo/src/inner_cfg_file/inner_child.rs": "impl Adapter for InnerChildAdapter {}",
  };
  const skipped = [...rustTestOnlyFiles(Object.keys(files), (p) => files[p])].sort();
  assert.deepEqual(skipped, [
    "crates/demo/src/custom_cases.rs",
    "crates/demo/src/dir_suite/child.rs",
    "crates/demo/src/dir_suite/mod.rs",
    "crates/demo/src/inner_cfg_file.rs",
    "crates/demo/src/inner_cfg_file/inner_child.rs",
    "crates/demo/src/unit_only.rs",
    "crates/demo/src/unix_only.rs",
  ]);
  const added = withAdded({
    "crates/ardia-app/src/sync_engine/adapters/tests_support.rs": "impl Adapter for FixtureOnlyAdapter {}",
    "crates/ardia-app/src/sync_engine/store/harness/crash.rs": "impl Adapter for HarnessOnlyAdapter {}",
  });
  assert.deepEqual(unlisted(detectedEntries(added)).missing, []);
});
