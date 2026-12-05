import { useCallback, useLayoutEffect, useState } from "react";

export type MenuToneCoverage = (token: number, covered: boolean) => void;

let nextCoverage = 0;

export function usePageMenuTone() {
  const [covered, setCovered] = useState<number | null>(null);
  const changed = useCallback<MenuToneCoverage>((token, covers) => setCovered((now) => covers ? token : now === token ? null : now), []);
  return { paused: covered !== null, changed };
}

export function useMenuToneCoverage(open: boolean, changed?: MenuToneCoverage) {
  const [transition, setTransition] = useState(() => ({ open, token: ++nextCoverage }));
  if (transition.open !== open) setTransition({ open, token: open ? ++nextCoverage : transition.token });
  useLayoutEffect(() => {
    if (open) changed?.(transition.token, true);
  }, [open, transition.token, changed]);
  useLayoutEffect(() => () => changed?.(transition.token, false), [transition.token, changed]);
  return useCallback(() => changed?.(transition.token, false), [transition.token, changed]);
}
