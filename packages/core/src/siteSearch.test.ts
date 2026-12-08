import assert from "node:assert/strict";
import { test } from "node:test";
import { mobileFindScope, mobileSetSearch } from "./mobile.ts";
import { BUILT_IN_ENGINES, customEnginesFrom, engineHost, searchTemplateError, validSearchTemplate } from "./engines.ts";
import {
  MAX_CUSTOM_SITE_SEARCHES,
  MAX_SITE_SEARCH_NAME,
  asksForBackspace,
  customSiteSearchesFrom,
  findScope,
  keywordBySpace,
  makeCustomSiteSearch,
  offeredSiteSearch,
  scopedSearchUrl,
  siteSearchKey,
  validateSiteSearch,
  withoutEngineShortcuts,
  type SearchScope,
  type SiteSearchKeyState,
} from "./siteSearch.ts";

const sources = { engines: BUILT_IN_ENGINES };

function bar(typed: string, completion = "", scope: SearchScope | null = null, scopeFrom = ""): SiteSearchKeyState {
  return { typed, completion, scope, offered: scope ? null : offeredSiteSearch(typed, completion, sources), scopeFrom };
}

test("Tab enters site search while inline completion is showing: 'google' + '.com'", () => {
  const state = bar("google", ".com");
  assert.equal(state.offered?.name, "Google");
  const action = siteSearchKey("Tab", {}, state);
  assert.equal(action?.kind, "enter");
  assert.equal(action?.kind === "enter" && action.scope.name, "Google");
  assert.equal(action?.kind === "enter" && action.from, "google.com");
});

test("Tab enters site search from a short prefix the completion finishes: 'goo' + 'gle.com'", () => {
  const action = siteSearchKey("Tab", {}, bar("goo", "gle.com"));
  assert.deepEqual(action?.kind === "enter" && [action.scope.name, action.from], ["Google", "goo" + "gle.com"]);
});

test("Tab enters site search for a typed site with no completion: 'x.com'", () => {
  const action = siteSearchKey("Tab", {}, bar("x.com"));
  assert.deepEqual(action?.kind === "enter" && [action.scope.kind, action.scope.name, action.from], ["site", "X", "x.com"]);
});

test("Tab enters a Google site's search from its one-word name: maps, drive, gmail, translate", () => {
  for (const [word, name] of [["maps", "Google Maps"], ["Maps", "Google Maps"], ["drive", "Google Drive"], ["gmail", "Gmail"], ["translate", "Google Translate"]]) {
    const action = siteSearchKey("Tab", {}, bar(word!));
    assert.deepEqual(action?.kind === "enter" && [action.scope.kind, action.scope.name, action.from], ["site", name, word], word);
  }
  assert.equal(bar("map").offered, null);
  assert.equal(bar("maps near me").offered, null);
});

test("Tab accepts the completion when the row offers no site search", () => {
  const state = bar("exampl", "e.org");
  assert.equal(state.offered, null);
  assert.deepEqual(siteSearchKey("Tab", {}, state), { kind: "accept", text: "example.org" });
});

test("Tab with nothing to enter or accept is left to the caller (it moves the selection)", () => {
  assert.equal(siteSearchKey("Tab", {}, bar("hello world")), null);
  assert.equal(siteSearchKey("Tab", {}, bar("")), null);
});

test("Shift+Tab never enters site search", () => {
  assert.equal(siteSearchKey("Tab", { shiftKey: true }, bar("google", ".com")), null);
});

test("Tab inside site search does not enter it again", () => {
  const google = bar("google", ".com").offered!;
  assert.equal(siteSearchKey("Tab", {}, bar("", "", google, "google.com")), null);
});

test("Backspace in an empty site search field leaves it and restores the text that was there", () => {
  const x = bar("x.com").offered!;
  const state = bar("", "", x, "x.com");
  assert.deepEqual(siteSearchKey("Backspace", {}, state), { kind: "leave", text: "x.com" });
});

test("site search entered by typing a space leaves with the space: 'x.com ' then Backspace gives 'x.com '", () => {
  const entry = keywordBySpace("x.com", "x.com ");
  assert.deepEqual(entry, { keyword: "x.com", from: "x.com " });
  const x = bar("x.com").offered!;
  assert.deepEqual(siteSearchKey("Backspace", {}, bar("", "", x, entry!.from)), { kind: "leave", text: "x.com " });
});

test("a space typed after the restored 'x.com ' is a plain space, it doesn't enter site search again", () => {
  assert.equal(keywordBySpace("x.com ", "x.com  "), null);
});

test("only a space typed at the end of the text enters site search by keyword", () => {
  assert.equal(keywordBySpace("x.com", "x.coma"), null);
  assert.equal(keywordBySpace("x.com", " x.com"), null);
  assert.equal(keywordBySpace("", " "), null);
});

test("site search asks for Backspace the whole time it is on, so typing never races the registration", () => {
  const x = bar("x.com").offered!;
  assert.equal(asksForBackspace(x), true);
  assert.equal(asksForBackspace(null), false);
});

test("a forwarded Backspace leaves even while JS still holds text the field already deleted", () => {
  const x = bar("x.com").offered!;
  assert.deepEqual(siteSearchKey("Backspace", {}, bar("a", "", x, "x.com")), { kind: "leave", text: "x.com" });
});

test("Backspace with a modifier never leaves site search: the field deletes as usual", () => {
  const state = bar("", "", bar("x.com").offered!, "x.com");
  for (const mods of [{ altKey: true }, { metaKey: true }, { shiftKey: true }, { ctrlKey: true }]) {
    assert.equal(siteSearchKey("Backspace", mods, state), null);
  }
});

test("Backspace outside site search is a plain delete", () => {
  assert.equal(siteSearchKey("Backspace", {}, bar("x.co")), null);
  assert.equal(siteSearchKey("Backspace", {}, bar("")), null);
});

test("Ctrl+Tab is left to the tab switcher", () => {
  assert.equal(siteSearchKey("Tab", { ctrlKey: true }, bar("google", ".com")), null);
});

test("no site search is offered for text with spaces", () => {
  assert.equal(offeredSiteSearch("google maps", "", sources), null);
  assert.equal(offeredSiteSearch("  ", ".com", sources), null);
});

test("Tab-to-search on claude.ai opens a prompt on Claude instead of falling back to site: search", () => {
  const withHistory = { engines: BUILT_IN_ENGINES, hosts: ["claude.ai"] };
  const scope = findScope("claude.ai", withHistory);
  assert.deepEqual(scope, {
    kind: "engine",
    name: "Claude",
    host: "claude.ai",
    url: "https://claude.ai/new?q=%s",
    engineId: "claude",
  });
  assert.equal(scopedSearchUrl(scope!, "hello world", BUILT_IN_ENGINES[0]!), "https://claude.ai/new?q=hello%20world");

  const action = siteSearchKey("Tab", {}, bar("cla", "ude.ai"));
  assert.deepEqual(action?.kind === "enter" && [action.scope.kind, action.scope.name, action.from], ["engine", "Claude", "claude.ai"]);
  assert.equal(findScope("claude", sources)?.engineId, "claude");
});

test("custom site search resolves by host, shortcut, and completion with optional brandColor", () => {
  const customSites = [
    makeCustomSiteSearch(
      { name: "Prshv", keyword: "p", url: "https://prshv.com/search?q=%s", brandColor: "#6366f1" },
      "site-prshv",
    ),
  ];
  const withCustom = { engines: BUILT_IN_ENGINES, customSites, hosts: ["prshv.com"] };

  const byHost = findScope("prshv.com", withCustom);
  assert.deepEqual(byHost, {
    kind: "site",
    name: "Prshv",
    host: "prshv.com",
    url: "https://prshv.com/search?q=%s",
    brandColor: "#6366F1",
  });
  assert.equal(scopedSearchUrl(byHost!, "test xyz", BUILT_IN_ENGINES[0]!), "https://prshv.com/search?q=test%20xyz");
  assert.deepEqual(findScope("p", withCustom), byHost);
  assert.deepEqual(findScope("www.prshv.com", withCustom), byHost);
  assert.deepEqual(offeredSiteSearch("prsh", "v.com", withCustom), byHost);
  assert.deepEqual(findScope("prshv", withCustom), byHost);
});

test("custom search engine host and optional brandColor resolve in Tab-to-search", () => {
  const custom = {
    id: "custom-phind",
    name: "Phind",
    keyword: "ph",
    url: "https://www.phind.com/search?q=%s",
    brandColor: "#20808d",
    custom: true,
  };
  const withCustom = { engines: [...BUILT_IN_ENGINES, custom], hosts: ["phind.com"] };
  const byHost = findScope("phind.com", withCustom);
  assert.equal(byHost?.kind, "engine");
  assert.equal(byHost?.engineId, "custom-phind");
  assert.equal(byHost?.brandColor, "#20808D");
  assert.equal(scopedSearchUrl(byHost!, "rust", BUILT_IN_ENGINES[0]!), "https://www.phind.com/search?q=rust");
});

test("validateSiteSearch validates URL, brandColor, and duplicate keywords", () => {
  const existing = [
    makeCustomSiteSearch({ name: "Prshv", keyword: "prshv", url: "https://prshv.com/search?q=%s" }, "s1"),
  ];
  assert.equal(
    validateSiteSearch({ name: "Bad", keyword: "b", url: "https://b.example/?q=%s", brandColor: "nope" }, existing, BUILT_IN_ENGINES),
    "Enter a hex colour like #D97757.",
  );
  assert.match(
    validateSiteSearch({ name: "Dup", keyword: "prshv", url: "https://other.example/?q=%s" }, existing, BUILT_IN_ENGINES) ?? "",
    /already used/,
  );
  assert.equal(
    validateSiteSearch({ name: "Self", keyword: "prshv", url: "https://prshv.com/search?q=%s", brandColor: "f0a" }, existing, BUILT_IN_ENGINES, "s1"),
    null,
  );
});

test("search templates keep the query out of the site address", () => {
  for (const good of [
    "https://docs.rs/?q=%s",
    "http://localhost:8080/search/%s",
    "https://user@intranet.example/find?q=%s#%s",
    "https://[::1]:443/?q=%s",
    "https://[2001:db8::192.168.0.1]/?q=%s",
    "https://%65xample.com/?q=%s",
    "https://a\\@%s/q",
    "https://intranet.example\\%s",
  ]) {
    assert.ok(validSearchTemplate(good), good);
  }
  for (const [bad, why] of [
    ["https://example.com:99999/?q=%s", /valid site address/],
    ["https://example.com:port/?q=%s", /valid site address/],
    ["https://%s.example.com/", /after the site's address/],
    ["https://example.%s/?q=1", /after the site's address/],
    ["https://example.com:%s/", /after the site's address/],
    ["https://%s@example.com/", /after the site's address/],
    ["https://exa mple.com/?q=%s", /valid site address/],
    ["https://%2Fevil.example/?q=%s", /valid site address/],
    ["https://%zzevil.example/?q=%s", /valid site address/],
    ["https://\\%s/", /after the site's address/],
    ["https://\\/%s", /after the site's address/],
    ["https://\\/%s@intranet.example/", /after the site's address/],
    ["https://\\/intranet.example:%s/", /valid site address/],
    ["https://\\/a:%s@intranet.example/", /after the site's address/],
    ["https://[::1::2]/?q=%s", /valid site address/],
    ["https://[1:2:3]/?q=%s", /valid site address/],
    ["https://[::1/?q=%s", /valid site address/],
    ["https://[1]/?q=%s", /valid site address/],
  ] as const) {
    assert.ok(!validSearchTemplate(bad), bad);
    assert.match(searchTemplateError(bad) ?? "", why, bad);
    assert.match(validateSiteSearch({ name: "Bad", keyword: "bad", url: bad }, [], BUILT_IN_ENGINES) ?? "", why, bad);
  }
});

test("site search shortcuts refuse bangs, built-ins and normalized duplicates on save and load", () => {
  const existing = [makeCustomSiteSearch({ name: "Intra", keyword: "intra.example", url: "https://intra.example/?q=%s" }, "s1")];
  const error = (keyword: string) => validateSiteSearch({ name: "Site", keyword, url: "https://site.example/?q=%s" }, existing, BUILT_IN_ENGINES) ?? "";
  assert.match(error("!w"), /!/);
  for (const builtIn of ["bing.com", "Google.com", "maps", "youtube.com", "www.youtube.com"]) assert.match(error(builtIn), /built-in/, builtIn);
  assert.match(error("www.intra.example"), /another site search/);
  const site = (id: string, keyword: string) => ({ id, name: `Site ${id}`, keyword, url: `https://${id}.example/?q=%s` });
  const loaded = customSiteSearchesFrom([
    site("a", "alpha"),
    site("a", "other"),
    site("b", "ALPHA"),
    site("c", "www.alpha"),
    site("d", "!bang"),
    site("e", "bing.com"),
    site("f", "maps"),
    site("g", "gamma"),
  ]);
  assert.deepEqual(loaded.map((s) => [s.id, s.keyword]), [["a", "alpha"], ["g", "gamma"]]);
});

test("site search count and field lengths are capped on save and load", () => {
  const site = (i: number) => makeCustomSiteSearch({ name: `Site ${i}`, keyword: `k${i}`, url: `https://s${i}.example/?q=%s` }, `s${i}`);
  const full = Array.from({ length: MAX_CUSTOM_SITE_SEARCHES }, (_, i) => site(i));
  const input = { name: "New", keyword: "new", url: "https://new.example/?q=%s" };
  assert.match(validateSiteSearch(input, full, BUILT_IN_ENGINES) ?? "", new RegExp(String(MAX_CUSTOM_SITE_SEARCHES)));
  assert.equal(validateSiteSearch({ ...input, keyword: "k0" }, full, BUILT_IN_ENGINES, "s0"), null);
  assert.match(validateSiteSearch({ ...input, name: "n".repeat(MAX_SITE_SEARCH_NAME + 1) }, [], BUILT_IN_ENGINES) ?? "", /name/);
  const loaded = customSiteSearchesFrom([
    { id: "long", name: "n".repeat(MAX_SITE_SEARCH_NAME + 1), keyword: "long", url: "https://long.example/?q=%s" },
    ...Array.from({ length: MAX_CUSTOM_SITE_SEARCHES * 2 }, (_, i) => site(i)),
  ]);
  assert.equal(loaded.length, MAX_CUSTOM_SITE_SEARCHES);
  assert.equal(loaded[0]!.id, "s0");
});

test("an exact custom shortcut resolves even when it normalizes to nothing", () => {
  const slash = customSiteSearchesFrom([{ id: "slash", name: "Slash", keyword: "/", url: "https://slash.example/?q=%s" }]);
  assert.equal(slash.length, 1);
  assert.equal(validateSiteSearch({ name: "Slash", keyword: "/", url: "https://slash.example/?q=%s" }, [], BUILT_IN_ENGINES), null);
  const withSlash = { engines: BUILT_IN_ENGINES, customSites: slash };
  assert.equal(findScope("/", withSlash)?.name, "Slash");
  assert.equal(findScope(" / ", withSlash)?.name, "Slash");
  for (const empty of ["", "   ", "https://", "//"]) assert.equal(findScope(empty, withSlash), null, JSON.stringify(empty));
  assert.equal(offeredSiteSearch("/", "", withSlash)?.name, "Slash");
  for (const schemeOnly of ["https://", "HTTP://", "ftp://"]) assert.notEqual(offeredSiteSearch(schemeOnly, "", withSlash)?.name, "Slash", schemeOnly);
  assert.equal(findScope("/", sources), null);
});

test("synced site searches never shadow a custom engine shortcut", () => {
  const engines = [{ id: "e1", name: "Docs", keyword: "docs", url: "https://docs.rs/?q=%s" }];
  const sites = customSiteSearchesFrom([
    { id: "s1", name: "Docs Site", keyword: "DOCS", url: "https://docs.example/?q=%s" },
    { id: "s2", name: "Www Docs", keyword: "www.docs", url: "https://w.example/?q=%s" },
    { id: "s3", name: "Intra", keyword: "intra", url: "https://intra.example/?q=%s" },
  ]);
  assert.deepEqual(withoutEngineShortcuts(sites, engines).map((s) => s.id), ["s3"]);
});

test("a custom engine with a percent-encoded host survives loading, as it does on the Mac", () => {
  const engines = customEnginesFrom([{ id: "e1", name: "Escaped", keyword: "esc", url: "https://%65xample.com/?q=%s" }]);
  assert.deepEqual(engines.map((e) => e.id), ["e1"]);
});

test("a site search dropped as a duplicate never reserves its id or shortcut for a later one", () => {
  const site = (id: string, keyword: string) => ({ id, name: `Site ${id}`, keyword, url: `https://${id}.example/?q=%s` });
  const kept = customSiteSearchesFrom([site("x", "alpha"), site("y", "ALPHA"), site("y", "zeta"), site("x", "omega"), site("z", "omega")]);
  assert.deepEqual(kept.map((s) => [s.id, s.keyword]), [["x", "alpha"], ["y", "zeta"], ["z", "omega"]]);
});

test("escaped template hosts match the host people type", () => {
  const escaped = customSiteSearchesFrom([{ id: "esc", name: "Escaped", keyword: "esc", url: "https://%65xample.com/?q=%s" }]);
  const withEscaped = { engines: BUILT_IN_ENGINES, customSites: escaped };
  for (const typed of ["example.com", "www.example.com", "example"]) assert.equal(findScope(typed, withEscaped)?.name, "Escaped", typed);
  const scope = findScope("example.com", withEscaped)!;
  assert.equal(scope.host, "example.com");
  assert.equal(scopedSearchUrl(scope, "rust", BUILT_IN_ENGINES[0]!), "https://%65xample.com/?q=rust");
  const engines = [...BUILT_IN_ENGINES, { id: "esc-engine", name: "Escaped Engine", keyword: "ee", url: "https://intranet.%65xample/find\\%s", custom: true }];
  assert.equal(engineHost(engines[engines.length - 1]!), "intranet.example");
  assert.equal(findScope("intranet.example", { engines })?.engineId, "esc-engine");
});

test("the legacy custom engine and exact-only engine shortcuts keep their shortcut on the phone", () => {
  const site = (id: string, keyword: string) => ({ id, name: id, keyword, url: `https://${id}.example/?q=%s` });
  assert.deepEqual(withoutEngineShortcuts(customSiteSearchesFrom([site("slash", "/"), site("www", "www.")]), [{ keyword: "/" }]).map((s) => s.id), ["www"]);
  const sites = [site("legacy", "custom"), site("slash", "/"), site("www", "www.")];
  mobileSetSearch({ engineId: "google", customUrl: "https://legacy.example/?q=%s", customEngines: [{ id: "e1", name: "Slash", keyword: "/", url: "https://slash-engine.example/?q=%s" }], customSites: sites });
  assert.equal(mobileFindScope("custom")?.engineId, "custom");
  assert.equal(mobileFindScope("/")?.engineId, "e1");
  assert.equal(mobileFindScope("www.")?.name, "www");
  mobileSetSearch({ engineId: "google", customSites: sites });
  assert.equal(mobileFindScope("custom")?.name, "legacy");
  assert.equal(mobileFindScope("/")?.name, "slash");
  mobileSetSearch({ engineId: "google" });
});
