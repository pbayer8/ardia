import { create } from "zustand";
import { logins, type LoginsState } from "../../platform/logins";
import { settled } from "../pages/store";
import { latestWins, passwordsAfterRefresh, passwordsLeftAfterStop, passwordsOffered, passwordsStillOnPhone } from "../../lib/passwords";
import { useSyncEnabled } from "../sync/hooks";

export const usePasswords = create<{ state: LoginsState | null; leftByStop: boolean }>()(() => ({ state: null, leftByStop: false }));

const writes = latestWins<LoginsState>((state) => usePasswords.setState((s) => passwordsAfterRefresh(s, state)));

export const passwordsState = () => usePasswords.getState().state;

export const usePasswordsStillOnPhone = () => usePasswords((s) => passwordsStillOnPhone(s.state, s.leftByStop));

export async function noteStopSyncing(removed: unknown) {
  usePasswords.setState({ leftByStop: passwordsLeftAfterStop(removed) });
  await refreshPasswords();
}

export async function removePasswordsFromPhone(): Promise<LoginsState | null> {
  const state = await settled(() => logins.removeFromPhone(), null);
  if (state) writes.pushed(state);
  return state;
}

export function usePasswordsOffered() {
  const state = usePasswords((s) => s.state);
  return passwordsOffered(state, useSyncEnabled());
}

export async function refreshPasswords(): Promise<LoginsState | null> {
  return writes.read(() => settled(() => logins.state(), null));
}

let watching: { remove(): void } | null = null;

export function watchPasswords() {
  if (watching) return;
  watching = logins.onChange((state) => writes.pushed(state));
  void refreshPasswords();
}

export async function setPasswordsFill(on: boolean): Promise<LoginsState | null> {
  const state = await settled(() => logins.setEnabled(on), null);
  if (state) writes.pushed(state);
  return state;
}

export async function openAutoFillSettings() {
  try {
    await logins.openProviderSettings();
  } catch {}
}

export async function setPasswordsOfferToSave(on: boolean): Promise<LoginsState | null> {
  const state = await settled(() => logins.setOffersToSave(on), null);
  if (state) writes.pushed(state);
  return state;
}

export async function clearNeverSavedSites(): Promise<LoginsState | null> {
  const state = await settled(() => logins.clearNeverSaved(), null);
  if (state) writes.pushed(state);
  return state;
}
