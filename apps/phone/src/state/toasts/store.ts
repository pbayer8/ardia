import { create } from "zustand";
import type { PageBarShown } from "./placement";

export type { PageBarShown };

export type ToastIcon = "checkmark" | "warning" | "blocking" | "link" | "laptop" | "star" | "sent" | "calculation" | "iphone" | "swipe";

export type ToastAction = { label: string; run: () => void };

export type ToastTile = { kind: "icon"; icon: ToastIcon };

export type ToastCard = {
  key?: string;
  title: string;
  detail?: string | null;
  tile?: ToastTile;
  icon?: ToastIcon;
  action?: ToastAction | null;
  durationMs?: number;
  titleLines?: number;
  stage?: string;
  spoken?: string;
};

export type Toast = {
  id: number;
  key: string;
  title: string;
  message: string;
  detail: string | null;
  icon: ToastIcon;
  tile: ToastTile;
  action: ToastAction | null;
  durationMs: number;
  titleLines: number;
  stage: string;
  spoken: string;
};

export const useToastRoom = create<{ room: number }>()(() => ({ room: 0 }));

export const noteToastRoom = (room: number) => {
  if (useToastRoom.getState().room !== room) useToastRoom.setState({ room });
};

export const TOAST_DURATION_MS = 2400;
export const TOAST_LONG_DURATION_MS = 3200;
export const TOAST_ACTION_DURATION_MS = 5000;
export const TOAST_TITLE_LINES = 3;

export const useToasts = create<{ toast: Toast | null; barTopY: number | null; pageBar: PageBarShown; pageBarDark: boolean | null }>()(() => ({ toast: null, barTopY: null, pageBar: "full", pageBarDark: null }));

export const notePageBarDark = (pageBarDark: boolean | null) => {
  if (useToasts.getState().pageBarDark !== pageBarDark) useToasts.setState({ pageBarDark });
};

export const noteDeckBarTop = (barTopY: number | null) => {
  if (useToasts.getState().barTopY !== barTopY) useToasts.setState({ barTopY });
};

export const notePageBar = (pageBar: PageBarShown) => {
  if (useToasts.getState().pageBar !== pageBar) useToasts.setState({ pageBar });
};

let measureDeckBar: (() => void) | null = null;

export function watchDeckBar(measure: (() => void) | null) {
  measureDeckBar = measure;
  if (!measure) noteDeckBarTop(null);
}

let next = 0;
let expiredId: number | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;

export const TOAST_RELEASE_MS = 1200;

let held = false;

function scheduleDismissal(id: number, durationMs: number) {
  if (timer) clearTimeout(timer);
  timer = null;
  if (held) return;
  timer = setTimeout(() => {
    if (useToasts.getState().toast?.id === id) {
      expiredId = id;
      useToasts.setState({ toast: null });
    }
  }, durationMs);
}

const spokenText = (title: string, detail: string | null) => (detail ? `${title}, ${detail}` : title);

export function toastDuration(requested: number | undefined, action: ToastAction | null): number {
  const asked = requested ?? (action ? TOAST_ACTION_DURATION_MS : TOAST_DURATION_MS);
  return action ? Math.max(asked, TOAST_ACTION_DURATION_MS) : asked;
}

export function toastFromCard(card: ToastCard, id: number): Toast {
  const action = card.action ?? null;
  const tile: ToastTile = card.tile ?? { kind: "icon", icon: card.icon ?? "checkmark" };
  const icon = card.icon ?? tile.icon;
  const detail = card.detail ?? null;
  const titleLines = card.titleLines ?? TOAST_TITLE_LINES;
  return {
    id,
    key: card.key ?? card.title,
    title: card.title,
    message: card.title,
    detail,
    icon,
    tile,
    action,
    durationMs: toastDuration(card.durationMs, action),
    titleLines,
    stage: card.stage ?? "",
    spoken: card.spoken ?? spokenText(card.title, detail),
  };
}

export function showToast(card: ToastCard): number;
export function showToast(message: string, icon: ToastIcon, durationMs?: number, action?: ToastAction | null): number;
export function showToast(messageOrCard: string | ToastCard, icon: ToastIcon = "checkmark", durationMs?: number, action: ToastAction | null = null): number {
  const card: ToastCard = typeof messageOrCard === "string" ? { title: messageOrCard, icon, tile: { kind: "icon", icon }, durationMs, action } : messageOrCard;
  expiredId = null;
  const showing = useToasts.getState().toast;
  const key = card.key ?? card.title;
  if (showing && showing.key === key) {
    const updated = toastFromCard(card, showing.id);
    useToasts.setState({ toast: updated });
    scheduleDismissal(showing.id, updated.durationMs);
    return showing.id;
  }
  next += 1;
  const id = next;
  measureDeckBar?.();
  const made = toastFromCard(card, id);
  useToasts.setState({ toast: made });
  scheduleDismissal(id, made.durationMs);
  return id;
}

export function updateToast(id: number, card: ToastCard): boolean {
  const showing = useToasts.getState().toast;
  if (showing) {
    if (showing.id !== id) return false;
    const updated = toastFromCard(card, showing.id);
    useToasts.setState({ toast: updated });
    scheduleDismissal(showing.id, updated.durationMs);
    return true;
  }
  if (expiredId !== id) return false;
  expiredId = null;
  measureDeckBar?.();
  const updated = toastFromCard(card, id);
  useToasts.setState({ toast: updated });
  scheduleDismissal(id, updated.durationMs);
  return true;
}

export function holdToast(holding: boolean) {
  const showing = useToasts.getState().toast;
  if (!showing) return;
  held = holding;
  if (holding) {
    if (timer) clearTimeout(timer);
    timer = null;
  } else scheduleDismissal(showing.id, TOAST_RELEASE_MS);
}

export function tapToast() {
  const toast = useToasts.getState().toast;
  expiredId = null;
  useToasts.setState({ toast: null });
  toast?.action?.run();
}

export const dismissToast = () => {
  held = false;
  expiredId = null;
  if (timer) clearTimeout(timer);
  timer = null;
  useToasts.setState({ toast: null });
};
