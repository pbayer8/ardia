export const DECK_ENTER = { scale: 0.92, shift: 28 } as const;

export type DeckEnterGate = { pulling: boolean; warm: boolean; liveTurn: number; reveal: number };

export function deckEnterReveal({ pulling, warm, reveal }: DeckEnterGate): number {
  "worklet";
  if (pulling || warm) return 1;
  return Math.min(Math.max(reveal, 0), 1);
}

export type DeckEnterPose = { translateY: number; scale: number };

export function deckEnterPose(reveal: number): DeckEnterPose | null {
  "worklet";
  if (reveal >= 1) return null;
  return { translateY: (1 - reveal) * DECK_ENTER.shift, scale: DECK_ENTER.scale + (1 - DECK_ENTER.scale) * reveal };
}
