import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, posix } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import baseline from "./gpui-invariants-baseline.json" with { type: "json" };

const root = fileURLToPath(new URL("../", import.meta.url));
const read = (path) => readFileSync(join(root, path), "utf8");
const matches = (text, pattern) => [...text.matchAll(pattern)].map((match) => match[1]);
const quoted = (text) => matches(text, /"([^"\n]+)"/g);
const withoutComments = (text) => text.replace(/\bb?r(#*)"[\s\S]*?"\1|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\\n])*'|`(?:\\.|[^`\\])*`|\/\/[^\n]*|\/\*[\s\S]*?\*\//g,
  (token) => token.startsWith("/") ? token.replace(/[^\n]/g, " ") : token);

function files(dir, filter) {
  return readdirSync(join(root, dir), { withFileTypes: true }).flatMap((entry) => {
    const path = `${dir}/${entry.name}`;
    if (entry.isDirectory() && !["node_modules", "tests", "race_lab", "fixtures"].includes(entry.name)) return files(path, filter);
    return entry.isFile() && filter(path) ? [path] : [];
  }).sort();
}

function block(text, pattern, name) {
  const match = pattern.exec(text);
  assert.ok(match?.[1]?.trim(), `cannot read ${name}`);
  return match[1];
}

function requireParity(wanted, actual, exceptions = {}) {
  assert.ok(wanted.length, "the source declares at least one item");
  const missing = new Set(wanted.filter((key) => !actual.has(key)));
  assert.deepEqual([...missing].filter((key) => !exceptions[key]).sort(), [], "missing GPUI equivalents");
  assert.deepEqual(Object.keys(exceptions).filter((key) => !missing.has(key)), [], "remove unused parity exemptions");
}

const rust = (dir) => files(dir, (path) => /\.rs$/.test(path) && !/(?:^|\/)[^/]*tests?\.rs$/.test(path));
const app = "crates/ardia-app/src";
const ui = "crates/ardia-ui/src";
const state = "crates/ardia-state/src";
const testModule = /^[ \t]*#\[cfg\((?:test|all\([^)]*\btest\b[^)]*\))\)\]\s*\n[ \t]*(?:pub(?:\([^)]*\))?\s+)?mod \w+\s*\{/gm;
const production = (text) => {
  const code = withoutComments(text);
  const literal = /\bb?r(#*)"[\s\S]*?"\1|"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\\n])'/g;
  const blank = code.replace(literal, (token) => token.replace(/[^\n]/g, " "));
  let kept = "";
  let from = 0;
  for (const match of blank.matchAll(testModule)) {
    if (match.index < from) continue;
    let at = match.index + match[0].length - 1;
    for (let depth = 0; at < blank.length; at++) {
      if (blank[at] === "{") depth++;
      else if (blank[at] === "}" && --depth === 0) break;
    }
    kept += code.slice(from, match.index) + code.slice(match.index, at + 1).replace(/[^\n]/g, "");
    from = at + 1;
  }
  return kept + code.slice(from);
};

const settingsTargets = () => {
  const rows = read(`${ui}/settings/rows.rs`);
  const detail = read(`${ui}/settings/destination.rs`);
  return new Set([
    ...matches(block(rows, /(?:const fn meta|pub const fn title)[\s\S]*?match self \{([\s\S]*?)\n        \}/, "GPUI pane titles"), /=>\s*\(?\s*"([^"]+)"/g),
    ...matches(block(rows, /const SECTION_ALIASES[^=]+=[^\[]*\[([\s\S]*?)\];/, "GPUI pane aliases"), /\("([^"]+)", Pane::/g),
    ...matches(block(detail, /pub fn from_section[\s\S]*?match lower\.as_str\(\) \{([\s\S]*?)\n            _ =>/, "GPUI Settings destinations"), /"([a-z]+)"(?=[ |])/g),
  ].map((name) => name.toLowerCase()));
};

const explicitRoutes = (source) => matches(source, /(?:["'`])ardia:\/\/([a-z][a-z\d-]*(?:\/[a-z][a-z\d-]*)?)(?=[/?#"'\x60\\])/gi);
const isDestination = (route, native, sections) => {
  const [host, section] = route.toLowerCase().split("/");
  return native.has(host) && (host !== "settings" || !section || sections.has(section));
};

test("desktop internal URLs are routed and native routes render through the GPUI page dispatcher", () => {
  const core = read("packages/core/src/appUrls.ts");
  const appPages = quoted(block(core, /APP_PAGE_HOSTS\s*=\s*\[([^\]]+)\]/, "desktop app URL hosts"));
  const router = read(`${state}/omnibox/url.rs`);
  const appHosts = quoted(block(router, /const APP_PAGES[^=]+=[^\[]*\[([^\]]+)\]/, "GPUI app URL hosts"));
  const renderHosts = matches(block(read(`${ui}/pages/mod.rs`), /pub fn of\([\s\S]*?match [^\n]+\.as_str\(\) \{([\s\S]*?)\n        \}\)?/, "GPUI page dispatcher"), /"([a-z-]+)"\s*=>/g);
  const destinations = settingsTargets();
  const native = new Set([...appHosts.filter((host) => renderHosts.includes(host)), ...renderHosts.filter((host) => host === "newtab"), "settings"]);
  const desktopRouter = block(core, /export function appUrlRoute[\s\S]*?\{\n([\s\S]*?)^\}/m, "desktop app URL router");
  const gpuiRouter = block(router, /pub fn app_url_route[\s\S]*?\{\n([\s\S]*?)^\}/m, "GPUI app URL router");
  const builtin = matches(desktopRouter, /parts\.host === "([^"]+)"/g);
  for (const host of builtin) assert.match(gpuiRouter, new RegExp(`"${host}"\\s*=>`));
  requireParity([...appPages, ...builtin], native);
  const exceptions = {
    "crates/ardia-ui/src/pages/history_model.rs#flags": "Chromium diagnostic WebUI",
    "crates/ardia-app/src/sync_engine/adapters/mod.rs#game": "Legacy game URL retained for data migration",
  };
  const unrouted = [];
  for (const path of [...rust(ui), ...rust(app)]) {
    for (const url of explicitRoutes(production(read(path)))) {
      if (exceptions[`${path}#${url}`] || isDestination(url, native, destinations)) continue;
      unrouted.push(`${path} → ardia://${url}`);
    }
  }
  assert.deepEqual([...new Set(unrouted)], []);
});

test("desktop settings panes, sections and deep-link targets have a native counterpart", () => {
  const rows = read(`${ui}/settings/rows.rs`);
  const sections = new Set(matches(rows, /\brow\(\s*"([a-z]+)\.[^"]+"\s*,\s*\w+\s*,\s*"[^"]+"/g));
  requireParity(baseline.settingsPanes, sections);
  const nativeSections = new Set([...rows.matchAll(/\brow\(\s*"([a-z]+)\.[^"]+"\s*,\s*\w+\s*,\s*"([^"]+)"/g)].map(([, pane, title]) => `${pane}/${title}`));
  requireParity(baseline.settingsSections, nativeSections, {
    "profiles/For all profiles": "GPUI places the shared profile controls in their feature sections",
  });
  for (const section of baseline.settingsLinks) assert.ok(settingsTargets().has(section.toLowerCase()), `Settings destination ${section}`);
});

test("desktop default shortcuts and native menu actions are registered in GPUI", () => {
  const rustCatalog = read(`${state}/commands.rs`);
  const ids = new Map([...rustCatalog.matchAll(/^    (\w+) = "([^"]+)",/gm)].map(([, variant, id]) => [variant, id]));
  const rustSpecs = [...rustCatalog.matchAll(/\bspec\(\s*Command::(\w+),([\s\S]*?)(?=\bspec\(\s*Command::|^\];)/gm)];
  const nativeKeys = new Set(rustSpecs.flatMap(([, id, spec]) => matches(spec, /\.keys\(\s*&\[([\s\S]*?)\]\)/g).flatMap(quoted).map((key) => `${ids.get(id)} ${key}`)));
  const nativeMenus = production(read("crates/ardia-engine/src/macos/menu.rs"));
  const actions = new Set(matches(nativeMenus, /\bcommand\(\s*(?:&?format!\([^\n]+?\)|&entry\.title|"[^"]+")\s*,\s*"([^"]+)"/g));
  for (const id of matches(nativeMenus, /\bentries\(\s*&context\.\w+\s*,\s*"([^"]+)"/g)) actions.add(id);
  const menuBridge = production(read(`${app}/menu_bridge.rs`));
  const appMenuActions = matches(menuBridge, /^\s*"([^"]+)"(?:\s*\|\s*"[^"]+")*\s*=>/gm);
  requireParity([...actions], new Set([...ids.values(), ...appMenuActions]));
  const macSwitcher = block(rustCatalog, /const SWITCHER: [^=]+=[^\[]*\[([\s\S]*?)\];/, "GPUI tab switcher variants");
  for (const [, variant, keys] of macSwitcher.matchAll(/variant\("([^"]+)", [^\n]+?\.keys\(&\[([^\]]+)\]/g)) {
    for (const key of quoted(keys)) nativeKeys.add(`tabSwitcher:${variant} ${key}`);
  }
  assert.ok(baseline.defaultShortcuts.some((key) => key.startsWith("tabSwitcher:")), "the baseline declares tab switcher keys");
  requireParity(baseline.defaultShortcuts, nativeKeys);
});

function expressionAt(source, start) {
  let depth = 0;
  for (let at = start; at < source.length; at++) {
    const c = source[at];
    if (c === "(") depth++;
    if (c === ")" && --depth === 0) return source.slice(start, at + 1);
  }
  return "";
}

function splitUseBranches(text) {
  const out = [];
  let depth = 0;
  let start = 0;
  for (let i = 0; i < text.length; i++) {
    if (text[i] === "{") depth++;
    else if (text[i] === "}") depth--;
    else if (text[i] === "," && depth === 0) {
      const part = text.slice(start, i).trim();
      if (part) out.push(part);
      start = i + 1;
    }
  }
  const tail = text.slice(start).trim();
  if (tail) out.push(tail);
  return out;
}

function walkUseTree(tree, prefix, out) {
  const trimmed = tree.trim();
  if (!trimmed) return;
  const open = trimmed.indexOf("{");
  const close = trimmed.lastIndexOf("}");
  if (open !== -1 && close > open) {
    const head = trimmed.slice(0, open).trim().replace(/::\s*$/, "");
    const nextPrefix = [...prefix, ...head.split("::").map((s) => s.trim()).filter(Boolean)];
    for (const branch of splitUseBranches(trimmed.slice(open + 1, close))) {
      walkUseTree(branch, nextPrefix, out);
    }
    return;
  }
  const asMatch = trimmed.match(/^([\s\S]+?)\s+as\s+([A-Za-z_]\w*)$/);
  const pathPart = (asMatch ? asMatch[1] : trimmed).trim();
  const alias = asMatch ? asMatch[2] : null;
  if (alias === "_") return;
  const full = [...prefix];
  for (const rawSeg of pathPart.split("::")) {
    const seg = rawSeg.trim();
    if (!seg) continue;
    if (seg === "self" && full.length > 0) continue;
    full.push(seg);
  }
  if (full.length === 2 && full[0] === "std" && full[1] === "thread" && alias) {
    out.threadModules.add(alias);
  } else if (full.length === 3 && full[0] === "std" && full[1] === "thread") {
    if (full[2] === "spawn") out.spawnNames.add(alias ?? "spawn");
    else if (full[2] === "Builder") out.builderNames.add(alias ?? "Builder");
    else if (full[2] === "sleep") out.sleepNames.add(alias ?? "sleep");
    else if (full[2] === "*") {
      out.spawnNames.add("spawn");
      out.builderNames.add("Builder");
      out.sleepNames.add("sleep");
    }
  }
}

function threadImports(code) {
  const out = {
    threadModules: new Set(["thread"]),
    spawnNames: new Set(),
    builderNames: new Set(),
    sleepNames: new Set(),
  };
  for (const [, stmt] of code.matchAll(/\buse\b([\s\S]*?);/g)) {
    walkUseTree(stmt, [], out);
  }
  return {
    threadModules: [...out.threadModules],
    spawnNames: [...out.spawnNames],
    builderNames: [...out.builderNames],
    sleepNames: [...out.sleepNames],
  };
}

function threadTimers(source) {
  const code = production(source).replace(/"(?:\\.|[^"\\])*"/g, '""');
  const { threadModules, spawnNames, builderNames, sleepNames } = threadImports(code);
  const mods = threadModules.join("|");
  const builders = ["Builder", ...builderNames].join("|");
  const spawnAlts = [
    String.raw`(?:${mods})\s*::\s*spawn`,
    String.raw`(?:(?:${builders})::new\(\)[^;]*?|\bthread_builder)\s*\.\s*spawn`,
    ...spawnNames.map((name) => String.raw`(?<![.:])\b${name}`),
  ];
  const spawnRe = new RegExp(String.raw`\b(?:${spawnAlts.join("|")})\s*\(`, "g");
  const sleepAlts = ["sleep", "park_timeout", "recv_timeout", ...sleepNames];
  const bodyRe = new RegExp(String.raw`\b(?:${sleepAlts.join("|")})\s*\(|\b(?:loop\s*\{|while\b)`);
  return [...code.matchAll(spawnRe)].flatMap((m) => {
    const body = expressionAt(code, m.index + m[0].length - 1);
    if (!bodyRe.test(body)) return [];
    const before = code.slice(0, m.index);
    const owner = matches(before, /\bfn\s+(\w+)\s*(?=[(<])/g).at(-1) ?? "<module>";
    return [{ owner, line: before.split("\n").length }];
  });
}

test("app and UI timers and loops never add a dedicated worker thread", () => {
  const approved = {
    "calendar.rs#start": 1,
    "context_menu_share.rs#sweep_when_due": 1,
    "control_decide.rs#request": 1,
    "control_events.rs#note_url_change": 1,
    "control_events.rs#queue_for": 1,
    "control_events.rs#start_idle_thread": 1,
    "control_holds.rs#keep_refreshing_cli_holds": 1,
    "control_signals.rs#watch_user_idle": 1,
    "counted.rs#start": 1,
    "intro_music.rs#play": 1,
    "native_messaging.rs#resync_after_activation": 1,
    "plugins/official.rs#download": 1,
    "report.rs#save_draft": 1,
    "report.rs#send": 1,
    "scripting.rs#ticks": 1,
    "shutdown_watchdog.rs#arm": 1,
    "symbols.rs#warm_from_last_launch": 1,
    "tab_lifecycle.rs#start_tab_lifecycle": 1,
    "webkit/notifications.rs#show_web_notification": 1,
  };
  const found = new Map();
  for (const path of [...rust(app), ...rust(ui)]) {
    for (const { owner, line } of threadTimers(read(path))) {
      const key = `${path.replace(/^crates\/ardia-app\/src\//, "")}#${owner}`;
      found.set(key, [...(found.get(key) ?? []), line]);
    }
  }
  const extra = [...found].filter(([key, lines]) => (approved[key] ?? 0) !== lines.length);
  assert.deepEqual(extra.flatMap(([key, lines]) => [`${key} at line(s) ${lines.join(", ")}`]), [],
    "use TimerWheel, the runtime or an approved worker pool");
  assert.deepEqual(Object.keys(approved).filter((key) => !found.has(key)), [], "remove unused worker exemptions");
});

function threadSleeps(source) {
  const code = production(source).replace(/"(?:\\.|[^"\\])*"/g, '""');
  const { threadModules, spawnNames, builderNames, sleepNames } = threadImports(code);
  const mods = threadModules.join("|");
  const bare = (names) => names.map((name) => String.raw`(?<![.:])\b${name}\s*\(`);
  const spawns = [
    String.raw`\b(?:${mods})\s*::\s*(?:spawn\s*\(|Builder\b)`,
    ...builderNames.map((name) => String.raw`\b${name}::new\b`),
    ...bare(spawnNames),
  ];
  if (!new RegExp(spawns.join("|")).test(code)) return 0;
  const sleeps = [String.raw`\b(?:${mods})\s*::\s*sleep\s*\(`, ...bare(sleepNames)];
  return code.match(new RegExp(sleeps.join("|"), "g"))?.length ?? 0;
}

test("production code drops test modules at any indent", () => {
  const source = "fn live() {}\nmod inner {\n    #[cfg(test)]\n    mod tests {\n        fn t() { sleep(); }\n    }\n}\n";
  assert.ok(!production(source).includes("sleep"));
  assert.ok(production(source).includes("fn live"));
});

test("app and UI files that spawn threads keep their thread::sleep budget", () => {
  const found = Object.fromEntries([...rust(app), ...rust(ui)]
    .map((path) => [path.replace(/^crates\/ardia-app\/src\//, ""), threadSleeps(read(path))])
    .filter(([, count]) => count > 0));
  assert.deepEqual(found, {
    "context_menu_share.rs": 1,
    "control_decide.rs": 1,
    "control_events.rs": 2,
    "control_holds.rs": 1,
    "import_readers/dia_tabs.rs": 2,
    "intro_music.rs": 2,
    "ipc.rs": 1,
    "native_messaging.rs": 1,
    "plugins/official.rs": 1,
    "program_control_recovery.rs": 1,
    "report.rs": 1,
    "scripting.rs": 1,
    "shutdown_watchdog.rs": 1,
    "symbols.rs": 1,
    "sync_engine/drive/oauth.rs": 1,
    "sync_engine/mod.rs": 2,
    "webkit/page_safety.rs": 1,
  }, "use counted::schedule_under or counted::sleep_under instead of a sleeping thread");
});

test("UI window-rect hit tests never pick from an unordered HashMap", () => {
  const offenders = rust(ui).filter((path) => {
    const code = production(read(path)).replace(/\s+/g, "");
    return /HashMap<(?:WindowId,(?:ScreenRect,?>|Bounds<)|String,ScreenRect,?>)/.test(code) &&
      /\.(?:iter|values)\(\)\.find(?:_map)?\(/.test(code);
  });
  assert.deepEqual(offenders, []);
});

function unbudgetedRows(source, horizontalByDefault = false) {
  const code = production(source).replace(/"(?:\\.|[^"\\])*"/g, '""');
  return [...code.matchAll(/\bdiv\(\)/g)].flatMap((match) => {
    let end = match.index + match[0].length;
    const methods = new Set();
    for (;;) {
      const method = /\s*\.(\w+)\(/y;
      method.lastIndex = end;
      const call = method.exec(code);
      if (!call) break;
      const args = expressionAt(code, method.lastIndex - 1);
      if (!args) break;
      methods.add(call[1]);
      end = method.lastIndex + args.length - 1;
    }
    const horizontal = methods.has("flex_row") ||
      (horizontalByDefault && methods.has("flex") && methods.has("children") && !methods.has("flex_col"));
    const bounded = ["w", "w_full", "max_w", "overflow_hidden", "overflow_x_hidden", "overflow_x_scroll"].some((name) => methods.has(name));
    return methods.has("flex_none") && horizontal && !bounded ? [code.slice(0, match.index).split("\n").length] : [];
  });
}

test("sidebar and toolbar rows reserve width or clip horizontal overflow", () => {
  const filesToCheck = [...rust(`${ui}/sidebar`), ...rust(`${ui}/content`)];
  const violations = filesToCheck.flatMap((path) => {
    const header = /\/(?:header|toolbar)\.rs$/.test(path);
    return unbudgetedRows(read(path), header).map((line) => `${path}:${line}`);
  });
  assert.deepEqual(violations, []);
});

const releaseSmoke = ".claude/skills/release/scripts";
const shell = (line) => line.replace(/(?:^|\s)#.*$/, "");
const scriptFiles = () => [
  ...files(".github/workflows", (path) => /\.ya?ml$/.test(path)),
  ...files(releaseSmoke, (path) => /(?:smoke|check)\.(?:mjs|sh)$/.test(path)),
  ...files("scripts", (path) => /(?:smoke|ux-invariants)(?:\.[^.]+)*\.(?:sh|mjs|py)$/.test(path) && !path.includes(".test.")),
];

function hiddenOpen(args) {
  const end = args.findIndex((arg) => arg === "--args" || arg === "--");
  const options = end === -1 ? args : args.slice(0, end);
  const background = options.filter((arg, i) => options[i - 1] === "--env" && arg.startsWith("ARDIA_BACKGROUND=")).at(-1);
  return background === "ARDIA_BACKGROUND=1" && options.some((arg) => /^-[a-z]*g[a-z]*$/.test(arg));
}

function unsafeLaunches(source) {
  const code = source.split("\n").map(shell).join("\n");
  const violations = new Set();
  const lineAt = (index) => code.slice(0, index).split("\n").length;
  for (const command of code.matchAll(/(?:[^;&|\n"'\\]|\\(?:\r?\n|.)|'[^']*'|"(?:\\[\s\S]|[^"\\])*")+/g)) {
    const joined = command[0].replace(/\\\r?\n/g, " ");
    const launch = /^\s*(?:run:\s+)?(?:env\s+)?(?:\/usr\/bin\/)?open(?=\s|$)/.exec(joined);
    if (!launch) continue;
    const args = [...joined.slice(launch[0].length).matchAll(/'([^']*)'|"((?:\\.|[^"\\])*)"|([^\s"']+)/g)]
      .map(([, single, double, plain]) => single ?? double ?? plain);
    if (!hiddenOpen(args)) violations.add(lineAt(command.index));
  }
  const scripted = withoutComments(code);
  const calls = /\b(?:execFile(?:Sync)?|spawn(?:Sync)?)\s*\(\s*(["'])(?:\/usr\/bin\/)?open\1\s*,/g;
  for (const call of scripted.matchAll(calls)) {
    const argv = /^\s*\[((?:[^[\]"']|"(?:(?:\\.)|[^"\\])*"|'(?:(?:\\.)|[^'\\])*')*)\]/.exec(scripted.slice(call.index + call[0].length))?.[1];
    const args = argv === undefined ? [] : [...argv.matchAll(/\s*(?:"((?:\\.|[^"\\])*)"|'((?:\\.|[^'\\])*)'|([^,"']+?))\s*(?:,|$)/g)]
      .map(([, double, single, plain]) => double ?? single ?? plain);
    if (!hiddenOpen(args)) violations.add(lineAt(call.index));
  }
  for (const [i, line] of code.split("\n").entries()) {
    const clipboard = /(?:^|[\s"'])(?:pbpaste|pbcopy|NSPasteboard\.general|kAXPasteboard)(?=$|[\s"'.])/.test(line);
    const profile = /(?:~|\$HOME|\$\{HOME\})\/Library\/(?:Application Support|Documents)\/(?:Ardia|Netnyahoo)(?=[/"'\s]|$)/.test(line);
    if (clipboard || profile) violations.add(i + 1);
  }
  return [...violations].sort((a, b) => a - b);
}

test("smoke scripts never launch in the foreground or touch live profiles or the pasteboard", () => {
  const violations = scriptFiles().flatMap((path) => unsafeLaunches(read(path)).map((line) => `${path}:${line}`));
  assert.deepEqual(violations, []);
});

function localPaths(source, path) {
  const repo = /(?:^|[\s"'=`(])((?:\.\/)?(?:scripts|\.github\/(?:workflows|release|actions)|\.claude\/skills)\/[\w./-]+\.(?:mjs|cjs|js|sh|ps1|py|swift|ya?ml|json|plist|html|png|svg|icns))(?=[\s"'\x60;),:|]|$)/gm;
  const paths = matches(source, repo);
  for (const action of matches(source, /\buses:\s*\.\/([^\s#"']+)/g)) {
    if (!action.endsWith(".yml") && !action.endsWith(".yaml")) {
      paths.push(existsSync(join(root, action, "action.yaml")) ? `${action}/action.yaml` : `${action}/action.yml`);
    } else {
      paths.push(action);
    }
  }
  if (!path.startsWith(".github/workflows/")) {
    paths.push(...matches(source, /(?:\bfrom\s+|\bnew URL\()"((?:\.\.\/|\.\/)[^"\n]+\.(?:mjs|js|swift|json|html|png|svg))"/g)
      .map((name) => posix.join(dirname(path), name)));
    paths.push(...matches(source, /\$\{?here\}?\/([\w./-]+\.(?:mjs|sh|py|swift|json|html|png|svg))(?=[\s"';)|]|$)/gm)
      .map((name) => posix.join(dirname(path), name)));
  }
  return paths;
}

test("workflow and smoke commands reference existing repository files", () => {
  const missing = scriptFiles().flatMap((path) => {
    const source = read(path).split("\n").map(shell).join("\n");
    return localPaths(source, path).filter((target) => !existsSync(join(root, target))).map((target) => `${path} → ${target}`);
  });
  assert.deepEqual([...new Set(missing)], []);
});

test("the lint rules reject the nightly regressions they target", () => {
  assert.deepEqual(threadTimers("std::thread::spawn(move || loop { std::thread::sleep(t); });"), [{ owner: "<module>", line: 1 }]);
  assert.deepEqual(threadTimers("thread::Builder::new().name(name).spawn(move || dispatch_once());"), []);
  assert.equal(threadSleeps("fn pause() { std::thread::sleep(t); }\nfn f() { std::thread::spawn(pause); }"), 1);
  assert.equal(threadSleeps("#[cfg(test)]\nmod tests;\nfn f() { std::thread::spawn(|| std::thread::sleep(t)); }"), 1);
  assert.equal(threadSleeps("#[cfg(test)]\nmod tests {\n    fn t() { let _ = \"}\"; }\n}\nfn pause() { std::thread::sleep(t); }\nfn f() { std::thread::spawn(pause); }"), 1);
  assert.equal(threadSleeps("fn f() { std::thread::spawn(g); }\n#[cfg(test)]\nmod tests {\n    fn t() { std::thread::sleep(t); }\n}"), 0);
  assert.equal(unbudgetedRows("div().flex().flex_row().flex_none().child(action),").length, 1);
  assert.equal(unbudgetedRows("div().flex_row().child(action).flex_none(),").length, 1);
  assert.equal(unbudgetedRows("div().flex().flex_none().children(actions),", true).length, 1);
  assert.equal(unbudgetedRows("div().flex_row().flex_none().max_w(width).child(action),").length, 0);
  assert.deepEqual(unsafeLaunches('open "$bundle"\npbpaste\nopen -ng --env ARDIA_BACKGROUND=1 "$bundle"'), [1, 2]);
  assert.deepEqual(localPaths('node scripts/missing.mjs\n"$here/gone.sh"', "scripts/release/smoke.sh"), ["scripts/missing.mjs", "scripts/release/gone.sh"]);
});

test("a worker with an ordinary while condition is detected", () => {
  assert.deepEqual(threadTimers("thread::spawn(move || { while running.load(Ordering::Relaxed) { poll_once(); } });"),
    [{ owner: "<module>", line: 1 }]);
  assert.deepEqual(threadTimers("thread::spawn(move || dispatch_once());"), []);
  assert.deepEqual(
    threadTimers("use std::{thread::sleep as pause, thread::spawn as start};\nfn f() { start(move || { pause(t); }); }"),
    [{ owner: "f", line: 2 }],
  );
  assert.deepEqual(
    threadTimers("use {crate::Settings, std::thread::{sleep as pause, spawn as start}};\nfn f() { start(move || { pause(t); }); }"),
    [{ owner: "f", line: 2 }],
  );
  assert.deepEqual(
    threadTimers("use {std::time::Duration, crate::thread::{sleep as pause, spawn as start}};\nfn f() { start(move || { pause(Duration::from_millis(1)); }); }"),
    [],
  );
  assert.deepEqual(
    threadTimers("use self::std::thread::{sleep as pause, spawn as start};\nfn f() { start(move || { pause(t); }); }"),
    [],
  );
  assert.deepEqual(
    threadTimers("use std::thread::{self as worker};\nfn f() { worker::spawn(move || { worker::sleep(t); }); }"),
    [{ owner: "f", line: 2 }],
  );
});

test("JavaScript open calls are checked across line boundaries", () => {
  assert.deepEqual(unsafeLaunches('const bundle = getBundle();\nspawn(\n  "open",\n  [bundle]\n);'), [2]);
  assert.deepEqual(unsafeLaunches('execFile(\n  "/usr/bin/open",\n  ["-g", "--env", "ARDIA_BACKGROUND=1", bundle]\n);'), []);
  assert.deepEqual(unsafeLaunches('spawn("open", ["-g", bundle]); spawn("other", ["--env", "ARDIA_BACKGROUND=1"]);'), [1]);
});

test("background mode belongs to the shell open command", () => {
  assert.deepEqual(unsafeLaunches('open -g "$bundle"\nARDIA_BACKGROUND=1'), [1]);
  assert.deepEqual(unsafeLaunches('open -g "$bundle"; ARDIA_BACKGROUND=1'), [1]);
  assert.deepEqual(unsafeLaunches('open -g "$bundle" --args --env ARDIA_BACKGROUND=1'), [1]);
  assert.deepEqual(unsafeLaunches('open -g -n \\\n  --env "ARDIA_BACKGROUND=1" "$bundle"'), []);
});
