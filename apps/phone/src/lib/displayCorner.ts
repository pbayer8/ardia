export function resolveScreenCornerRadius(measured: number | null, fallback: number): number {
  return measured !== null && Number.isFinite(measured) && measured > 0 ? measured : fallback;
}
