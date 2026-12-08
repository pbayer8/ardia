import { hostOf, searchUrlFor } from "./omnibox.ts";

export type SearchEngine = {
  id: string;
  name: string;
  keyword: string;
  url: string;
  suggestUrl?: string;
  custom?: boolean;
  extension?: { id: string; name: string };
  brandColor?: string;
};

export type CustomSearchEngine = { id: string; name: string; keyword: string; url: string; brandColor?: string };

export type ExtensionSearchEngine = {
  profile: string;
  extensionId: string;
  extensionName: string;
  name: string;
  keyword: string;
  url: string;
  suggestUrl?: string;
  isDefault: boolean;
};

export const BUILT_IN_ENGINES: readonly SearchEngine[] = [
  {
    id: "google",
    name: "Google",
    keyword: "google.com",
    url: "https://www.google.com/search?q=%s",
    suggestUrl: "https://www.google.com/complete/search?client=chrome&q=%s",
  },
  { id: "bing", name: "Bing", keyword: "bing.com", url: "https://www.bing.com/search?q=%s", suggestUrl: "https://api.bing.com/osjson.aspx?query=%s" },
  {
    id: "duckduckgo",
    name: "DuckDuckGo",
    keyword: "duckduckgo.com",
    url: "https://duckduckgo.com/?q=%s",
    suggestUrl: "https://duckduckgo.com/ac/?q=%s&type=list",
  },
  { id: "perplexity", name: "Perplexity", keyword: "perplexity.ai", url: "https://www.perplexity.ai/search?q=%s" },
  { id: "chatgpt", name: "ChatGPT", keyword: "chatgpt.com", url: "https://chatgpt.com/?q=%s" },
  { id: "claude", name: "Claude", keyword: "claude.ai", url: "https://claude.ai/new?q=%s" },
  {
    id: "ecosia",
    name: "Ecosia",
    keyword: "ecosia.org",
    url: "https://www.ecosia.org/search?q=%s",
    suggestUrl: "https://ac.ecosia.org/autocomplete?q=%s&type=list",
  },
  {
    id: "brave",
    name: "Brave Search",
    keyword: "search.brave.com",
    url: "https://search.brave.com/search?q=%s",
    suggestUrl: "https://search.brave.com/api/suggest?q=%s",
  },
  { id: "kagi", name: "Kagi", keyword: "kagi.com", url: "https://kagi.com/search?q=%s" },
  {
    id: "startpage",
    name: "Startpage",
    keyword: "startpage.com",
    url: "https://www.startpage.com/do/search?q=%s",
    suggestUrl: "https://www.startpage.com/osuggestions?q=%s",
  },
  {
    id: "yahoo",
    name: "Yahoo",
    keyword: "yahoo.com",
    url: "https://search.yahoo.com/search?p=%s",
    suggestUrl: "https://search.yahoo.com/sugg/ff?output=fxjson&command=%s",
  },
  {
    id: "baidu",
    name: "Baidu",
    keyword: "baidu.com",
    url: "https://www.baidu.com/s?wd=%s",
    suggestUrl: "https://www.baidu.com/su?action=opensearch&ie=utf-8&wd=%s",
  },
  {
    id: "yandex",
    name: "Yandex",
    keyword: "yandex.com",
    url: "https://yandex.com/search/?text=%s",
    suggestUrl: "https://suggest.yandex.com/suggest-ff.cgi?part=%s",
  },
];

const TEMPLATE_QUERY_PROBES = ["ardiaprobeone", "ardiaprobetwo"] as const;
const QUERY_IN_ADDRESS = "Put %s after the site's address, in its path or query.";
const FORBIDDEN_HOST_CHARACTER = /[\u0000-\u0020#%/:<>?@[\\\]^|\u007f]/;

type TemplateSite = { scheme: string; host: string; port: number; userinfo: string };

function validIpv6(text: string): boolean {
  let address = text.toLowerCase();
  const embedded = /^(.*:)(\d{1,3}(?:\.\d{1,3}){3})$/.exec(address);
  if (embedded) {
    if (embedded[2]!.split(".").some((part) => Number(part) > 255 || (part.length > 1 && part.startsWith("0")))) return false;
    address = `${embedded[1]}0:0`;
  }
  const halves = address.split("::");
  if (halves.length > 2) return false;
  const groupsOf = (half: string) => (half === "" ? [] : half.split(":"));
  const groups = halves.flatMap(groupsOf);
  if (!groups.every((group) => /^[0-9a-f]{1,4}$/.test(group))) return false;
  return halves.length === 2 ? groups.length <= 7 : groups.length === 8;
}

function canonicalHost(raw: string): string | null {
  if (raw.startsWith("[")) return raw.endsWith("]") && validIpv6(raw.slice(1, -1)) ? raw.toLowerCase() : null;
  let decoded: string;
  try {
    decoded = decodeURIComponent(raw);
  } catch {
    return null;
  }
  return decoded && !FORBIDDEN_HOST_CHARACTER.test(decoded) ? decoded.toLowerCase() : null;
}

function templateSite(url: string): TemplateSite | null {
  const flat = url.replace(/[\t\n\r]/g, "");
  const scheme = /^(https?):/i.exec(flat);
  if (!scheme) return null;
  const rest = flat.slice(scheme[0].length).replace(/^[/\\]+/, "");
  const authorityEnd = rest.search(/[/\\?#]/);
  const authority = authorityEnd < 0 ? rest : rest.slice(0, authorityEnd);
  const at = authority.lastIndexOf("@");
  const address = /^(\[[^\]]*\]|[^:]*)(?::(\d*))?$/.exec(authority.slice(at + 1));
  if (!address) return null;
  const host = canonicalHost(address[1]!);
  if (!host) return null;
  const name = scheme[1]!.toLowerCase();
  const port = address[2] ? Number(address[2]) : name === "https" ? 443 : 80;
  if (port > 65535) return null;
  return { scheme: name, host, port, userinfo: at < 0 ? "" : authority.slice(0, at) };
}

const sameSite = (a: TemplateSite, b: TemplateSite) => a.scheme === b.scheme && a.host === b.host && a.port === b.port && a.userinfo === b.userinfo;

export function searchTemplateError(url: unknown): string | null {
  if (typeof url !== "string" || !/^https?:\/\/[^/?#\s]/i.test(url)) return "Enter a URL that starts with http:// or https://.";
  if (!url.includes("%s")) return "The URL must contain %s where the search terms go.";
  const afterScheme = url.slice(url.indexOf("://") + 3);
  const authorityEnd = afterScheme.search(/[/\\?#]/);
  const authority = authorityEnd < 0 ? afterScheme : afterScheme.slice(0, authorityEnd);
  if (authority.includes("%s")) return QUERY_IN_ADDRESS;
  const [one, two] = TEMPLATE_QUERY_PROBES.map((probe) => templateSite(url.split("%s").join(probe)));
  if (!one || !two) return "Enter a URL with a valid site address.";
  return sameSite(one, two) ? null : QUERY_IN_ADDRESS;
}

export const validSearchTemplate = (url: unknown): url is string => searchTemplateError(url) === null;

export function normalizeBrandColor(raw: unknown): string | undefined {
  if (typeof raw !== "string") return undefined;
  const trimmed = raw.trim();
  if (!trimmed) return undefined;
  const digits = trimmed.startsWith("#") ? trimmed.slice(1) : trimmed;
  if (!/^[0-9a-f]+$/i.test(digits)) return undefined;
  if (digits.length === 3) {
    return `#${digits[0]}${digits[0]}${digits[1]}${digits[1]}${digits[2]}${digits[2]}`.toUpperCase();
  }
  if (digits.length === 6) return `#${digits.toUpperCase()}`;
  return undefined;
}

export function validateBrandColor(raw: string | undefined): string | null {
  if (raw === undefined || !raw.trim()) return null;
  return normalizeBrandColor(raw) ? null : "Enter a hex colour like #D97757.";
}

export function customEngineFrom(raw: unknown): CustomSearchEngine | null {
  if (!raw || typeof raw !== "object") return null;
  const { id, name, keyword, url, brandColor } = raw as Record<string, unknown>;
  if (typeof id !== "string" || typeof name !== "string" || typeof keyword !== "string" || !validSearchTemplate(url)) return null;
  const normalized = normalizeBrandColor(brandColor);
  return normalized ? { id, name, keyword, url, brandColor: normalized } : { id, name, keyword, url };
}

export const customEnginesFrom = (raw: unknown): CustomSearchEngine[] =>
  Array.isArray(raw) ? raw.flatMap((e) => customEngineFrom(e) ?? []) : [];

export function allEngines(custom: readonly CustomSearchEngine[] = [], extension: readonly ExtensionSearchEngine[] = []): SearchEngine[] {
  const engines: SearchEngine[] = [...BUILT_IN_ENGINES, ...customEnginesFrom(custom).map((e) => ({ ...e, custom: true }))];
  const seen = new Set<string>();
  for (const e of extension) {
    if (seen.has(e.extensionId)) continue;
    seen.add(e.extensionId);
    engines.push({
      id: extensionEngineId(e.extensionId),
      name: e.name,
      keyword: e.keyword,
      url: e.url,
      suggestUrl: e.suggestUrl || undefined,
      extension: { id: e.extensionId, name: e.extensionName },
    });
  }
  return engines;
}

export const extensionEngineId = (extensionId: string) => `extension:${extensionId}`;

export function controllingExtensionEngine(extension: readonly ExtensionSearchEngine[]): ExtensionSearchEngine | undefined {
  return extension.find((e) => e.isDefault);
}

export function engineById(engines: readonly SearchEngine[], id: string | undefined): SearchEngine {
  return engines.find((e) => e.id === id) ?? BUILT_IN_ENGINES[0]!;
}

export const searchUrl = (engine: Pick<SearchEngine, "url">, query: string) => searchUrlFor(engine.url, query);

export const MAX_SUGGEST_QUERY = 200;
const MAX_SUGGEST_URL = 2048;

export const suggestRequestUrl = (engine: SearchEngine, query: string) => {
  const trimmed = query.trim();
  if (!engine.suggestUrl || engine.custom || !trimmed || trimmed.length > MAX_SUGGEST_QUERY) return null;
  const url = searchUrlFor(engine.suggestUrl, trimmed);
  return url.length <= MAX_SUGGEST_URL ? url : null;
};

export function templateHost(template: string): string {
  const probe = template.split("%s").join("q");
  const site = templateSite(probe);
  return site ? site.host.replace(/^www\./, "") : hostOf(probe);
}

export const engineHost = (engine: Pick<SearchEngine, "url">) => templateHost(engine.url);

const NOT_QUERIES = new Set(["NAVIGATION", "PERSONALIZED_NAVIGATION", "CALCULATOR"]);
const SITES = new Set(["NAVIGATION", "PERSONALIZED_NAVIGATION"]);

export type RemoteSite = { url: string; title: string };
export type RemoteSuggestions = { queries: string[]; sites: RemoteSite[] };

export const suggestReplyJson = (text: string): unknown => JSON.parse(text.replace(/^\)\]\}'\s*/, ""));

export const isSuggestReplyShape = (body: unknown): body is [unknown, unknown[], ...unknown[]] =>
  Array.isArray(body) && Array.isArray(body[1]);

export function parseRemoteSuggestions(body: unknown): RemoteSuggestions {
  if (!isSuggestReplyShape(body)) return { queries: [], sites: [] };
  const extras = body[4] as { "google:suggesttype"?: unknown } | undefined;
  const types = Array.isArray(extras?.["google:suggesttype"]) ? (extras["google:suggesttype"] as unknown[]) : [];
  const titles = Array.isArray(body[2]) ? (body[2] as unknown[]) : [];
  const queries: string[] = [];
  const sites: RemoteSite[] = [];
  (body[1] as unknown[]).forEach((s, i) => {
    if (typeof s !== "string" || s.trim() === "") return;
    const type = String(types[i]);
    if (SITES.has(type)) {
      if (/^https?:\/\/[^\s/?#]+/i.test(s.trim())) sites.push({ url: s.trim(), title: typeof titles[i] === "string" ? (titles[i] as string).trim() : "" });
    } else if (!NOT_QUERIES.has(type)) queries.push(s.trim());
  });
  return { queries, sites };
}

export const parseSuggestions = (body: unknown): string[] => parseRemoteSuggestions(body).queries;

export type EngineInput = { name: string; keyword: string; url: string; brandColor?: string };

export function validateEngine(input: EngineInput, engines: readonly SearchEngine[], ignoreId?: string): string | null {
  const name = input.name.trim();
  const keyword = input.keyword.trim().toLowerCase();
  const url = input.url.trim();
  if (!name) return "Enter a name.";
  if (!keyword) return "Enter a shortcut.";
  if (/\s/.test(keyword)) return "The shortcut can't contain spaces.";
  const templateError = searchTemplateError(url);
  if (templateError) return templateError;
  const colorError = validateBrandColor(input.brandColor);
  if (colorError) return colorError;
  if (engines.some((e) => e.id !== ignoreId && e.keyword.toLowerCase() === keyword)) return `“${keyword}” is already used by another search engine.`;
  return null;
}

export function makeCustomEngine(input: EngineInput, id: string): CustomSearchEngine {
  const brandColor = normalizeBrandColor(input.brandColor);
  const base: CustomSearchEngine = { id, name: input.name.trim(), keyword: input.keyword.trim().toLowerCase(), url: input.url.trim() };
  return brandColor ? { ...base, brandColor } : base;
}
