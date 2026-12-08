import { LINE_BYTE_LIMIT } from "./socketLimits";

export const MAX_BATCH = 64;
export const MAX_PARALLEL_BATCH = 8;
export const BATCH_ENVELOPE_BYTES = 4 * 1024;
export const DROPPED_ENTRY_BYTES = 384;
export const BATCH_REPLY_BYTES = LINE_BYTE_LIMIT - BATCH_ENVELOPE_BYTES - MAX_BATCH * DROPPED_ENTRY_BYTES;
export const OVER_BUDGET =
  "This command ran, but its result didn't fit in the batch's 1 MiB reply, so it was left out; the batch sent no command after this one, though commands already running in parallel still finished. Send it on its own or ask for less.";
export const TOO_LARGE_IN_BATCH =
  "This command ran, but its result was over the most a socket line carries, so it was left out; the batch sent no command after this one, though commands already running in parallel still finished. Ask for less.";

export type BatchEntry = { result: Record<string, unknown>; offscreen?: boolean } | { error: { message: string; code?: string } };

export type BatchReply = { results: BatchEntry[]; completed: number; stopped: boolean; overBudget: boolean };

type BatchRun<C> = {
  parallel: boolean;
  stopOnError: boolean;
  stillServing: () => void;
  runOne: (command: C) => Promise<BatchEntry>;
};

const utf8 = new TextEncoder();

export class BatchBudget {
  private left = BATCH_REPLY_BYTES;
  exhausted = false;

  admit(entry: BatchEntry): BatchEntry {
    if ("error" in entry && entry.error.code === "over_budget") this.exhausted = true;
    const size = utf8.encode(JSON.stringify(entry)).length + 1;
    if (size <= this.left) {
      this.left -= size;
      return entry;
    }
    this.exhausted = true;
    return { error: { code: "over_budget", message: OVER_BUDGET } };
  }
}

async function inParallel<C>(commands: readonly C[], run: BatchRun<C>, budget: BatchBudget) {
  run.stillServing();
  const outcomes: BatchEntry[] = [];
  let dispatched = 0;
  let halted = false;
  const next = () => {
    if (halted || budget.exhausted || dispatched >= commands.length) return -1;
    try {
      run.stillServing();
    } catch {
      halted = true;
      return -1;
    }
    return dispatched++;
  };
  const worker = async () => {
    for (let index = next(); index >= 0; index = next()) outcomes[index] = budget.admit(await run.runOne(commands[index]!));
  };
  await Promise.all(Array.from({ length: Math.min(MAX_PARALLEL_BATCH, commands.length) }, worker));
  return outcomes.slice(0, dispatched);
}

async function inOrder<C>(commands: readonly C[], run: BatchRun<C>, budget: BatchBudget) {
  const results: BatchEntry[] = [];
  for (const command of commands) {
    run.stillServing();
    const outcome = await run.runOne(command);
    results.push(budget.admit(outcome));
    if (budget.exhausted || ("error" in outcome && run.stopOnError)) break;
  }
  return results;
}

export async function runBatch<C>(commands: readonly C[], run: BatchRun<C>): Promise<BatchReply> {
  const budget = new BatchBudget();
  const results = run.parallel ? await inParallel(commands, run, budget) : await inOrder(commands, run, budget);
  return {
    results,
    completed: results.filter((entry) => "result" in entry).length,
    stopped: results.length < commands.length,
    overBudget: budget.exhausted,
  };
}
