export type ActionCandidate = { id: string; title: string; keywords?: readonly string[] };

export type ActionMatch<T extends ActionCandidate> = {
  action: T;
  score: number;
  exact: boolean;
};

const words = (text: string) => text.toLowerCase().split(/[^a-z0-9]+/).filter(Boolean);

const isAlnum = (c: number) => (c >= 97 && c <= 122) || (c >= 48 && c <= 57);

function wordStarts(t: string, out: number[]): number {
  let n = 0;
  let prev = false;
  for (let p = 0; p < t.length; p++) {
    const on = isAlnum(t.charCodeAt(p));
    if (on && !prev) out[n++] = p;
    prev = on;
  }
  return n;
}

function isSubsequenceOfAlnum(token: string, t: string): boolean {
  let k = 0;
  for (let p = 0; p < t.length && k < token.length; p++) {
    const c = t.charCodeAt(p);
    if (c === token.charCodeAt(k) && isAlnum(c)) k++;
  }
  return k === token.length;
}

type Plan = { q: string; tokens: readonly string[] };

function makePlan(q: string): Plan {
  return { q, tokens: words(q) };
}

let memoRaw: string | undefined;
let memoPlan: Plan | undefined;

function planFor(query: string): Plan {
  if (query !== memoRaw || !memoPlan) {
    memoRaw = query;
    memoPlan = makePlan(query.trim().toLowerCase());
  }
  return memoPlan;
}

let scratch: number[] = [];

function scoreLowered(plan: Plan, t: string, starts: readonly number[], wc: number): number {
  if (t === plan.q) return 1000;
  let score = t.startsWith(plan.q) ? 200 : 0;
  const tokens = plan.tokens;
  for (let k = 0; k < tokens.length; k++) {
    const token = tokens[k]!;
    let i = 0;
    while (i < wc && !t.startsWith(token, starts[i]!)) i++;
    if (i < wc) {
      score += 60 + token.length * 4 - i * 2;
    } else if (token.length >= 3 && t.includes(token)) {
      score += 25 + token.length;
    } else if (token.length >= 2 && isSubsequenceOfAlnum(token, t)) {
      score += 8;
    } else {
      return 0;
    }
  }
  return score - wc;
}

export function fuzzyScore(query: string, text: string): number {
  const plan = planFor(query);
  if (!plan.q) return 0;
  const t = text.toLowerCase();
  if (t === plan.q) return 1000;
  const wc = wordStarts(t, scratch);
  return scoreLowered(plan, t, scratch, wc);
}

type Name = { lower: string; starts: number[]; wc: number };

function nameOf(text: string): Name {
  const lower = text.toLowerCase();
  const starts: number[] = [];
  const wc = wordStarts(lower, starts);
  return { lower, starts, wc };
}

type Prepared = { action: ActionCandidate; title: string; keywords: readonly string[] | undefined; kw: readonly string[]; names: Name[] };
const prepared = new WeakMap<readonly ActionCandidate[], Prepared[]>();

function sameKeywords(p: Prepared, keywords: readonly string[] | undefined): boolean {
  if (p.keywords !== keywords) return false;
  if (!keywords) return true;
  if (keywords.length !== p.kw.length) return false;
  for (let k = 0; k < keywords.length; k++) if (keywords[k] !== p.kw[k]) return false;
  return true;
}

function preparedNames(actions: readonly ActionCandidate[]): Prepared[] {
  let list = prepared.get(actions);
  if (!list) prepared.set(actions, (list = []));
  for (let a = 0; a < actions.length; a++) {
    const action = actions[a]!;
    let p = list[a];
    if (!p || p.action !== action || p.title !== action.title || !sameKeywords(p, action.keywords)) {
      const kw = action.keywords ?? [];
      p = list[a] = {
        action,
        title: action.title,
        keywords: action.keywords,
        kw: [...kw],
        names: [action.title, ...kw].map(nameOf),
      };
    }
  }
  list.length = actions.length;
  return list;
}

export function matchActions<T extends ActionCandidate>(query: string, actions: readonly T[], limit = 3): ActionMatch<T>[] {
  const q = query.trim().toLowerCase().replace(/\s+/g, " ");
  if (q.length < 2) return [];
  const plan = makePlan(q);
  const names = preparedNames(actions);
  const cap = Math.trunc(limit);
  const top: ActionMatch<T>[] = [];
  const all: ActionMatch<T>[] = [];
  for (let a = 0; a < actions.length; a++) {
    const list = names[a]!.names;
    let score = -Infinity;
    let exact = false;
    for (let i = 0; i < list.length; i++) {
      const n = list[i]!;
      if (n.lower === q) exact = true;
      const s = scoreLowered(plan, n.lower, n.starts, n.wc) - (i > 0 ? 5 : 0);
      if (s > score) score = s;
    }
    if (score <= 0) continue;
    const hit: ActionMatch<T> = { action: actions[a]!, score, exact };
    if (!(cap >= 1)) {
      all.push(hit);
      continue;
    }
    let at = top.length;
    while (at > 0 && top[at - 1]!.score < score) at--;
    if (at >= cap) continue;
    top.splice(at, 0, hit);
    if (top.length > cap) top.length = cap;
  }
  if (!(cap >= 1)) return all.sort((x, y) => y.score - x.score).slice(0, limit);
  return top;
}
