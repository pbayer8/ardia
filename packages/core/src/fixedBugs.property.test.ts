import assert from "node:assert/strict";
import { test } from "node:test";
import { bangTable, findBang } from "./bangs.ts";
import { cleanUrl } from "./cleanUrl.ts";
import { BUILT_IN_ENGINES } from "./engines.ts";
import { classifyPaste, fixupUrl, isBookmarkletUrl, isJavaScriptUrl, pageSuggestionAction, resolveInput, sanitizePaste } from "./omnibox.ts";
import { asSecret, isSecret } from "./secret.ts";
import { buildSuggestions, pageKey } from "./suggest.ts";
import { chooseTextFragment, withTextFragment } from "./textFragment.ts";

function rng(seed: number) {
  let s = seed >>> 0;
  const next = () => {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    return s / 4294967296;
  };
  const int = (n: number) => Math.floor(next() * n);
  const pick = <T,>(list: readonly T[]): T => list[int(list.length)]!;
  return { next, int, pick };
}

const SEARCH = "https://www.google.com/search?q=%s";
const TRACKERS = ["utm_source", "utm_medium", "utm_campaign", "fbclid", "gclid", "mc_eid"] as const;
const VS_CASES = ["view-source:", "VIEW-SOURCE:", "View-Source:", "vIeW-sOuRcE:"] as const;
const JS_CASES = ["javascript:", "JAVASCRIPT:", "JavaScript:", "jAvAsCrIpT:"] as const;

test("nested view-source layers around javascript never navigate across 300 random inputs", () => {
  const r = rng(101);
  const pads = ["", " ", "\t", "\n", "  "];
  for (let i = 0; i < 300; i++) {
    const layers = 1 + r.int(6);
    let raw = "";
    for (let k = 0; k < layers; k++) raw += r.pick(pads) + r.pick(VS_CASES);
    raw += r.pick(pads) + r.pick(JS_CASES) + `alert(${r.int(999)})`;
    assert.equal(isJavaScriptUrl(raw), true, `isJavaScriptUrl missed: ${JSON.stringify(raw)}`);
    assert.equal(isBookmarkletUrl(raw), false, `isBookmarkletUrl accepted wrapped URL: ${JSON.stringify(raw)}`);
    for (const tabId of [undefined, `tab-${i}`]) {
      for (const openInstead of [false, true]) {
        assert.equal(pageSuggestionAction(raw, tabId, openInstead), "block", `pageSuggestionAction did not block ${JSON.stringify(raw)}`);
      }
    }
    assert.equal(fixupUrl(raw), null, `fixupUrl accepted: ${JSON.stringify(raw)}`);
    const resolved = resolveInput(raw, SEARCH);
    assert.ok(resolved.startsWith("https://www.google.com/search?q="), `resolved navigated: ${resolved}`);
    const paste = classifyPaste(raw);
    if (paste && paste.kind === "go") {
      assert.equal(isJavaScriptUrl(paste.url), false, `classifyPaste allowed Go(${paste.url})`);
    }
    const direct = `${r.pick(pads)}${r.pick(JS_CASES)}void(${r.int(999)})`;
    assert.equal(isBookmarkletUrl(direct), true, `isBookmarkletUrl missed direct bookmarklet: ${JSON.stringify(direct)}`);
    assert.equal(isJavaScriptUrl(direct), true, `isJavaScriptUrl missed direct javascript: ${JSON.stringify(direct)}`);
  }
});

test("impossible IPv4 addresses always search instead of opening across 300 random inputs", () => {
  const r = rng(202);
  for (let i = 0; i < 300; i++) {
    const octets = [r.int(256), r.int(256), r.int(256), r.int(256)];
    octets[r.int(4)] = 256 + r.int(9000);
    const ip = octets.join(".");
    assert.equal(fixupUrl(ip), null, `impossible IP accepted: ${ip}`);
    assert.ok(resolveInput(ip, SEARCH).startsWith("https://www.google.com/search?q="), ip);
  }
});

test("cleanUrl is idempotent and never skips tracker stripping across 300 random URLs", () => {
  const r = rng(303);
  const hosts = ["example.com", "news.ycombinator.com", "github.com", "docs.site.dev"];
  for (let i = 0; i < 300; i++) {
    const tracker = r.pick(TRACKERS);
    const keepKey = `k${r.int(50)}`;
    const keepVal = `v${r.int(500)}`;
    const url = `https://${r.pick(hosts)}/p/${r.int(99)}?${tracker}=tr${r.int(999)}&${keepKey}=${keepVal}#sec${r.int(9)}`;
    const once = cleanUrl(url);
    const twice = cleanUrl(once);
    assert.equal(once, twice, `not idempotent: ${once} vs ${twice}`);
    assert.ok(!once.includes(`${tracker}=`), `tracker leaked: ${once}`);
    assert.ok(once.includes(`${keepKey}=${keepVal}`), `kept param lost: ${once}`);
  }
});

test("sanitizePaste folds all line breaks across 300 random multiline strings", () => {
  const r = rng(404);
  const parts = ["hello", "world", "https://example.com/a", "foo=1", "bar"];
  const breaks = ["\n", "\r", "\r\n", "\n\n"];
  for (let i = 0; i < 300; i++) {
    const pieces = Array.from({ length: 2 + r.int(5) }, () => r.pick(parts));
    let raw = pieces[0]!;
    for (let j = 1; j < pieces.length; j++) raw += r.pick(breaks) + pieces[j]!;
    const out = sanitizePaste(raw);
    assert.ok(!/[\r\n]/.test(out), `line break remained in ${JSON.stringify(out)}`);
  }
});

test("bangs never allow query to pick host and ? always wins across 300 random queries", () => {
  const r = rng(505);
  const table = bangTable("gh\tGitHub\tgithub.com/search?q={s}\nw\tWikipedia\ten.wikipedia.org/wiki/{s}");
  const tokens = ["foo", "@evil.com", "//evil.com", "a/b?c=1#d", "react native", "100%"];
  for (let i = 0; i < 300; i++) {
    const q = Array.from({ length: 1 + r.int(3) }, () => r.pick(tokens)).join(" ");
    const input = r.int(2) ? `!gh ${q}` : `${q} !gh`;
    const matched = findBang(input, table);
    if (matched) {
      assert.ok(matched.url.startsWith("https://github.com/"), `bang hijacked host: ${matched.url}`);
    }
    assert.equal(findBang(`?${input}`, table), null, `? failed to override bang: ${input}`);
  }
});

test("hash-routed sites keep distinct pageKeys and matching open tabs rank before search", () => {
  const engine = BUILT_IN_ENGINES[0]!;
  for (let i = 0; i < 150; i++) {
    const a = `r${i}a`;
    const b = `r${i}b`;
    assert.notEqual(pageKey(`https://roam.example/app#/${a}`), pageKey(`https://roam.example/app#/${b}`));
    const slug = `proj${100 + i}xyz`;
    const url = `https://${slug}.example/board`;
    const res = buildSuggestions(
      slug,
      {
        history: [{ url, title: `${slug} Board`, favicon: null, visits: 1, lastVisit: Date.UTC(2026, 9, 6) }],
        bookmarks: [],
        tabs: [{ id: `t-${i}`, url, title: `${slug} Board`, customTitle: null, favicon: null }],
      },
      { now: Date.UTC(2026, 9, 6), engine, switchToOpenTab: true },
    );
    const tabIdx = res.items.findIndex((item) => item.kind === "page" && item.tabId === `t-${i}`);
    const searchIdx = res.items.findIndex((item) => item.kind === "search");
    assert.notEqual(tabIdx, -1, `open tab suggestion missing for ${slug}`);
    assert.notEqual(searchIdx, -1, `search suggestion missing for ${slug}`);
    assert.ok(tabIdx < searchIdx, `open tab (${tabIdx}) did not rank before search (${searchIdx})`);
  }
});

test("branded secrets stay branded and refuse JSON serialization across 200 random values", () => {
  const r = rng(707);
  for (let i = 0; i < 200; i++) {
    const raw = `sec_${r.int(1_000_000)}_${i}`;
    const secret = asSecret("apiToken", raw);
    assert.equal(isSecret(secret), true);
    assert.ok(!JSON.stringify({ s: secret }).includes(raw));
    assert.ok(!String(secret).includes(raw));
  }
});

test("text fragment generation handles arbitrary repeated unicode words cleanly", () => {
  const r = rng(808);
  const vocab = ["alpha", "beta", "élan", "中文字", "delta", "gamma"];
  for (let i = 0; i < 200; i++) {
    const words = Array.from({ length: 4 + r.int(10) }, () => r.pick(vocab));
    const idx = r.int(words.length);
    const before = idx === 0 ? "" : `${words.slice(0, idx).join(" ")} `;
    const after = idx + 1 >= words.length ? "" : ` ${words.slice(idx + 1).join(" ")}`;
    const frag = chooseTextFragment({
      selected: words[idx]!,
      before,
      after,
      pageText: words.join(" "),
    });
    assert.ok(frag, `expected text fragment for ${words[idx]} in ${words.join(" ")}`);
    assert.equal(frag.start, words[idx]);
    const built = withTextFragment("https://example.com/doc#top:~:text=%00", frag);
    assert.ok(built.startsWith("https://example.com/doc#top:~:text="));
    assert.ok(!built.includes(":~:text=%00"));
  }
});

test("typed URLs preserve trailing slashes and fragments, and hyphenated dotted words never crash", () => {
  const r = rng(909);
  const words = ["foo-bar", "baz-qux", "alpha", "beta-1", "test"];
  for (let i = 0; i < 200; i++) {
    const host = `${r.pick(words)}.com`;
    const frag = `sec${r.int(999)}`;
    const withSlash = `https://${host}/path/`;
    const withFrag = `https://${host}/page#${frag}`;
    assert.equal(resolveInput(withSlash, SEARCH), withSlash);
    assert.equal(resolveInput(withFrag, SEARCH), withFrag);
    const dotted = `${r.pick(words)}-.${r.pick(words)}-${r.int(9)}`;
    const res = resolveInput(dotted, SEARCH);
    assert.ok(res.length > 0);
  }
});

test("bookmark is found by name even when its URL is also in history", () => {
  const engine = BUILT_IN_ENGINES[0]!;
  for (let i = 0; i < 100; i++) {
    const alias = `mybookmark${i}zz`;
    const url = `https://opaque${i}.example/p/${i}`;
    const res = buildSuggestions(
      alias,
      {
        history: [{ url, title: "Generic Page Title", favicon: null, visits: 5, lastVisit: Date.UTC(2026, 9, 6) }],
        bookmarks: [{ url, title: alias, favicon: null }],
        tabs: [],
      },
      { now: Date.UTC(2026, 9, 6), engine },
    );
    assert.ok(
      res.items.some((item) => item.kind === "page" && item.url === url),
      `bookmark ${alias} not found when URL also in history`,
    );
  }
});
