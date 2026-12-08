export type StageCloseSteps = { closeStage: () => void; putKeyboardAway: () => void };

export function closeStageBeforeKeyboard({ closeStage, putKeyboardAway }: StageCloseSteps): void {
  closeStage();
  putKeyboardAway();
}
