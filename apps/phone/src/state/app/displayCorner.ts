import { displayCornerRadius } from "../../platform/system";
import { resolveScreenCornerRadius } from "../../lib/displayCorner";

let read: number | null | undefined;

export function screenCornerRadius(fallback: number): number {
  if (read === undefined) read = displayCornerRadius();
  return resolveScreenCornerRadius(read, fallback);
}
