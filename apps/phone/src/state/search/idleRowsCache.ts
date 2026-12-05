import type { HistoryLog } from "../history/historyLog.ts";
import { searchQuery } from "../page/pageMenu.ts";
import { withCurrentEngine, type TrayRow } from "./omnibox.ts";
import { withPasteRow, type PasteOffer } from "./pasteRow.ts";

export const IDLE_SCOPES_KEPT = 8;

type IdleRows = { revision: string; engine: number; rows: TrayRow[] };

export type IdleRowsDeps = {
  history: () => Pick<HistoryLog, "subscribe">;
  scope: () => string;
  syncRevision: () => number;
  engineRevision: () => number;
  subscribeSync: (onChange: () => void) => () => void;
  subscribeTabs: (onChange: () => void) => () => void;
  subscribeEngine: (onChange: () => void) => () => void;
  buildRows: () => TrayRow[];
};

const touchesSearches = (urls: readonly string[] | null) => urls === null || urls.some((url) => searchQuery(url) !== null);

export function createIdleRowsCache(deps: IdleRowsDeps) {
  const madeByScope = new Map<string, IdleRows>();
  let searchesRevision = 0;
  let followsSearches = false;

  const historySearchesRevision = (): number => {
    if (!followsSearches) {
      followsSearches = true;
      deps.history().subscribe((urls) => {
        if (touchesSearches(urls)) searchesRevision += 1;
      });
    }
    return searchesRevision;
  };

  const revision = () => `${historySearchesRevision()}:${deps.syncRevision()}:${deps.engineRevision()}`;
  const isCurrent = () => madeByScope.get(deps.scope())?.revision === revision();
  const hasScope = () => madeByScope.has(deps.scope());

  const rows = (): TrayRow[] => {
    const scope = deps.scope();
    const current = revision();
    const made = madeByScope.get(scope);
    if (made && made.revision === current) return made.rows;
    const built = deps.buildRows();
    madeByScope.delete(scope);
    madeByScope.set(scope, { revision: revision(), engine: deps.engineRevision(), rows: built });
    if (madeByScope.size > IDLE_SCOPES_KEPT) madeByScope.delete(madeByScope.keys().next().value!);
    return built;
  };

  const cachedRows = (): TrayRow[] => {
    const made = madeByScope.get(deps.scope());
    if (!made) return [];
    return made.engine === deps.engineRevision() ? made.rows : withCurrentEngine(made.rows);
  };

  const preparedRows = (paste: PasteOffer | null): TrayRow[] => withPasteRow(rows(), "", paste);

  const preparedKey = (paste: PasteOffer | null) => `${deps.scope()}|${revision()}|${paste === null ? "" : "paste"}`;

  const subscribe = (onChange: () => void): () => void => {
    historySearchesRevision();
    const afterHistory = (urls: readonly string[] | null) => {
      if (touchesSearches(urls)) onChange();
    };
    const stops = [
      deps.history().subscribe(afterHistory),
      deps.subscribeSync(onChange),
      deps.subscribeTabs(onChange),
      deps.subscribeEngine(onChange),
    ];
    return () => {
      for (const stop of stops) stop();
    };
  };

  return { rows, cachedRows, hasScope, isCurrent, preparedRows, preparedKey, subscribe, searchesRevision: historySearchesRevision };
}
