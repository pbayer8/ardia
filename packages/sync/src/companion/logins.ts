import { visible } from "../scope.ts";
import type { ScopeState } from "../scopeState.ts";

export type ViewLogin = { origin: string; username: string; sealed: string };
export type ViewLoginOwner = { owner: string; logins: ViewLogin[] };
export type ViewLogins = { owners: ViewLoginOwner[]; truncated: boolean };

export const LONGEST_SEALED = 8192;
export const LONGEST_USERNAME = 512;
export const LONGEST_PROFILE_ESCAPED_BYTES = 384;
export const LONGEST_OWNER_ESCAPED_BYTES = 128;
export const MOST_LOGINS = 5000;
export const MOST_LOGIN_BYTES = 4 * 1024 * 1024;
export const ROW_OVERHEAD = 640;
export const INDEX_HEADER_BYTES = 1024;
export const MOST_INDEX_BYTES = MOST_LOGIN_BYTES + MOST_LOGINS * ROW_OVERHEAD + INDEX_HEADER_BYTES;

const BASE64 = /^[A-Za-z0-9+/]+={0,2}$/;

export function escapedBytes(text: string): number {
  let bytes = 0;
  for (let i = 0; i < text.length; i++) {
    const unit = text.charCodeAt(i);
    if (unit === 0x22 || unit === 0x5c || unit === 0x2f) bytes += 2;
    else if (unit < 0x20 || unit === 0x2028 || unit === 0x2029) bytes += 6;
    else if (unit < 0x80) bytes += 1;
    else if (unit < 0x800) bytes += 2;
    else if (unit >= 0xd800 && unit <= 0xdbff && i + 1 < text.length && (text.charCodeAt(i + 1) & 0xfc00) === 0xdc00) {
      bytes += 4;
      i += 1;
    } else if (unit >= 0xd800 && unit <= 0xdfff) bytes += 6;
    else bytes += 3;
  }
  return bytes;
}

export const isSeal = (s: string) => s.length >= 4 && s.length <= LONGEST_SEALED && s.length % 4 === 0 && BASE64.test(s);

const HOST_LABEL = /^[a-z0-9_](?:[a-z0-9_-]{0,61}[a-z0-9_])?$/;
const DOTTED_QUAD = /^(?:0|[1-9]\d{0,2})(?:\.(?:0|[1-9]\d{0,2})){3}$/;
const HTTPS_ORIGIN = /^https:\/\/([^/:@\s]{1,253})(?::([1-9]\d{0,4}))?$/;

export function fillableOrigin(origin: string): boolean {
  const match = HTTPS_ORIGIN.exec(origin);
  if (!match) return false;
  const [, host, port] = match as unknown as [string, string, string | undefined];
  if (port !== undefined && (Number(port) > 65535 || port === "443")) return false;
  const labels = (host.endsWith(".") ? host.slice(0, -1) : host).split(".");
  if (!labels.every((label) => HOST_LABEL.test(label))) return false;
  if (/^\d+$/.test(labels[labels.length - 1]!) || /^0x[0-9a-f]*$/.test(labels[labels.length - 1]!)) return DOTTED_QUAD.test(host) && labels.every((label) => Number(label) <= 255);
  return true;
}

const byKey = (a: ViewLogin, z: ViewLogin) => (a.origin < z.origin ? -1 : a.origin > z.origin ? 1 : a.username < z.username ? -1 : a.username > z.username ? 1 : 0);

function ownerLogins(scope: ScopeState | undefined): ViewLogin[] {
  const sealed: ViewLogin[] = [];
  for (const [k, v] of scope ? visible(scope, "pws:") : []) {
    const { o, u, s } = (v && typeof v === "object" ? v : {}) as { o?: unknown; u?: unknown; s?: unknown };
    if (typeof o !== "string" || typeof u !== "string" || typeof s !== "string" || !isSeal(s)) continue;
    if (k !== `pws:${o}\n${u}` || !fillableOrigin(o) || escapedBytes(u) > LONGEST_USERNAME) continue;
    sealed.push({ origin: o, username: u, sealed: s });
  }
  return sealed.sort(byKey);
}

export const MOST_PENDING_LOGINS = 64;
export const LOGIN_SAVE_LIFETIME_MS = 10 * 60_000;

export function viewLogins(owners: string[], scopes: Record<string, ScopeState>): ViewLogins {
  let count = 0;
  let bytes = 0;
  let truncated = false;
  const listed = [...new Set(owners)].sort().map((owner) => {
    const logins: ViewLogin[] = [];
    if (escapedBytes(owner) > LONGEST_OWNER_ESCAPED_BYTES) return { owner, logins };
    for (const login of ownerLogins(scopes[`p:${owner}`])) {
      const charge = escapedBytes(login.origin) + escapedBytes(login.username) + escapedBytes(login.sealed);
      if (count >= MOST_LOGINS || bytes + charge > MOST_LOGIN_BYTES) {
        truncated = true;
        continue;
      }
      count += 1;
      bytes += charge;
      logins.push(login);
    }
    return { owner, logins };
  });
  return { owners: listed, truncated };
}
