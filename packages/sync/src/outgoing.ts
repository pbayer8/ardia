import { putRecord } from "./scopeKeys.ts";
import { own, putOwn, type LogFile, type ScopeState } from "./scopeState.ts";

const settling = new WeakMap<ScopeState, (() => void)[]>();

export function settleWhenDurable(state: ScopeState, settle: () => void) {
  const queue = settling.get(state);
  if (queue) queue.push(settle);
  else settling.set(state, [settle]);
}

export function settleDurable(state: ScopeState) {
  const queue = settling.get(state);
  if (!queue) return;
  settling.delete(state);
  for (const settle of queue) settle();
}

function appendOutgoing(state: ScopeState, device: string, now: number, ops: LogFile["ops"], updateOrigins: boolean) {
  const seq = ++state.seq;
  if (updateOrigins) {
    for (const op of ops) {
      const record = own(state.records, op.k);
      if (record?.h === op.h) putRecord(state, op.k, { ...record, o: [device, seq] });
    }
  }
  (state.journal ??= []).push({ v: 1, kind: "log", device, seq, at: now, ops });
}

export function utf8Size(text: string): number {
  if (!/[^\x00-\x7f]/.test(text)) return text.length;
  let bytes = 0;
  for (const char of text) {
    const code = char.codePointAt(0)!;
    if (code <= 0x7f) bytes += 1;
    else if (code <= 0x7ff) bytes += 2;
    else bytes += char.length === 2 ? 4 : 3;
  }
  return bytes;
}

export function queueOutgoing(state: ScopeState, device: string, now: number, maxPayloadBytes: number | undefined) {
  if (!state.outbox.length) return 0;
  if (maxPayloadBytes === undefined) {
    appendOutgoing(state, device, now, state.outbox, false);
    state.outbox = [];
    return 0;
  }
  const budget = maxPayloadBytes - 1024;
  const sizes = state.outbox.map((op) => utf8Size(JSON.stringify(op)) + 1);
  let ops: LogFile["ops"] = [];
  let bytes = 0;
  let skipped = 0;
  for (const [index, op] of state.outbox.entries()) {
    const size = sizes[index]!;
    if (size > budget) {
      if (own(state.records, op.k)?.h === op.h) {
        putOwn((state.skippedOversized ??= Object.create(null)), op.k, op.h);
        skipped++;
      }
      continue;
    }
    if (bytes + size > budget) {
      appendOutgoing(state, device, now, ops, true);
      ops = [];
      bytes = 0;
    }
    ops.push(op);
    bytes += size;
  }
  if (ops.length) appendOutgoing(state, device, now, ops, true);
  state.outbox = [];
  return skipped;
}
