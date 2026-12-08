import type { BrowserTab } from "../tabs/tabModels";

export const RESIGN_SAVE_DEADLINE_MS = 1500;

export type ResignTab = Pick<BrowserTab, "id">;

export type ResignSaveDeps = {
  immediate: boolean;
  livePageIds: () => Promise<string[]>;
  tabs: () => { open: ResignTab[]; privates: ResignTab[]; selectedId: string | null };
  saveTab: (id: string, immediate: boolean) => Promise<void>;
  flushWrites: () => void;
  now?: () => number;
  scheduleDeadline?: (ms: number, fire: () => void) => () => void;
};

export function orderTabsForSave(data: { open: ResignTab[]; privates: ResignTab[]; selectedId: string | null }, live: ReadonlySet<string>): ResignTab[] {
  const all = [...data.open, ...data.privates];
  return [...all.filter((tab) => tab.id === data.selectedId), ...all.filter((tab) => tab.id !== data.selectedId)].filter((tab) => live.has(tab.id));
}

export async function runPageStateSaves(deps: ResignSaveDeps): Promise<void> {
  const now = deps.now ?? Date.now;
  const scheduleDeadline =
    deps.scheduleDeadline ??
    ((ms: number, fire: () => void) => {
      const timer = setTimeout(fire, ms);
      return () => clearTimeout(timer);
    });
  const deadlineAt = deps.immediate ? now() + RESIGN_SAVE_DEADLINE_MS : 0;
  let cancelDeadline: () => void = () => {};
  const deadline = deps.immediate
    ? new Promise<void>((resolve) => {
        cancelDeadline = scheduleDeadline(RESIGN_SAVE_DEADLINE_MS, () => {
          resolve();
        });
      })
    : null;
  const run = async () => {
    let live: Set<string>;
    try {
      live = new Set(await deps.livePageIds());
    } catch {
      return;
    }
    const ordered = orderTabsForSave(deps.tabs(), live);
    if (!deps.immediate) {
      for (const tab of ordered) {
        try {
          await deps.saveTab(tab.id, false);
        } catch {
        }
      }
      return;
    }
    if (now() >= deadlineAt) return;
    const tasks: Promise<void>[] = ordered.map((tab) =>
      (async () => {
        try {
          await deps.saveTab(tab.id, true);
          deps.flushWrites();
        } catch {
        }
      })(),
    );
    await Promise.allSettled(tasks);
  };
  if (!deps.immediate) {
    await run();
    return;
  }
  try {
    await Promise.race([run().catch(() => undefined), deadline!]);
  } finally {
    cancelDeadline();
    deps.flushWrites();
  }
}
