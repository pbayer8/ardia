import { requireOptionalNativeModule } from "expo-modules-core";
import type { Subscription } from "./pageTypes";

export type LoginsState = { supported: boolean; providerEnabled: boolean; count: number; offersToSave?: boolean; neverSaved?: number; needsScreenLock?: boolean; lockUnavailable?: boolean; leftOnPhone?: boolean; offNotSaved?: boolean; saveFailed?: boolean };

type LoginsNative = {
  state(): Promise<LoginsState>;
  openProviderSettings?(): Promise<void>;
  setEnabled?(on: boolean): Promise<LoginsState>;
  fill?(pageID: string): Promise<boolean>;
  removeFromPhone?(): Promise<LoginsState>;
  setOffersToSave?(on: boolean): Promise<LoginsState>;
  clearNeverSaved?(): Promise<LoginsState>;
  addListener(eventName: "onLoginsChange", listener: (state: LoginsState) => void): Subscription;
};

const UNSUPPORTED: LoginsState = { supported: false, providerEnabled: false, count: 0 };

const native = requireOptionalNativeModule<LoginsNative>("ArdiaLogins");

const count = (value: unknown) => (typeof value === "number" && Number.isSafeInteger(value) && value > 0 ? value : 0);

export function loginsStateOf(raw: unknown): LoginsState {
  if (!raw || typeof raw !== "object") return UNSUPPORTED;
  const { supported, providerEnabled, count: total, offersToSave, neverSaved, needsScreenLock, lockUnavailable, leftOnPhone, offNotSaved, saveFailed } = raw as Partial<Record<keyof LoginsState, unknown>>;
  if (supported !== true) return leftOnPhone === true ? { ...UNSUPPORTED, leftOnPhone: true } : UNSUPPORTED;
  const state: LoginsState = { supported: true, providerEnabled: providerEnabled === true, count: count(total) };
  return { ...state, ...(offersToSave === true ? { offersToSave: true } : {}), ...(count(neverSaved) ? { neverSaved: count(neverSaved) } : {}), ...(needsScreenLock === true ? { needsScreenLock: true } : {}), ...(lockUnavailable === true ? { lockUnavailable: true } : {}), ...(leftOnPhone === true ? { leftOnPhone: true } : {}), ...(offNotSaved === true ? { offNotSaved: true } : {}), ...(saveFailed === true ? { saveFailed: true } : {}) };
}

export const logins = {
  state: async (): Promise<LoginsState> => (native ? loginsStateOf(await native.state()) : UNSUPPORTED),
  openProviderSettings: async (): Promise<void> => {
    if (native?.openProviderSettings) await native.openProviderSettings();
  },
  setEnabled: async (on: boolean): Promise<LoginsState> => (native?.setEnabled ? loginsStateOf(await native.setEnabled(on === true)) : UNSUPPORTED),
  fill: async (pageID: string): Promise<boolean> => (native?.fill ? (await native.fill(pageID)) === true : false),
  removeFromPhone: async (): Promise<LoginsState> => (native?.removeFromPhone ? loginsStateOf(await native.removeFromPhone()) : UNSUPPORTED),
  setOffersToSave: async (on: boolean): Promise<LoginsState> => (native?.setOffersToSave ? loginsStateOf(await native.setOffersToSave(on === true)) : UNSUPPORTED),
  clearNeverSaved: async (): Promise<LoginsState> => (native?.clearNeverSaved ? loginsStateOf(await native.clearNeverSaved()) : UNSUPPORTED),
  onChange: (listener: (state: LoginsState) => void): Subscription => (native ? native.addListener("onLoginsChange", (raw) => listener(loginsStateOf(raw))) : { remove: () => undefined }),
};
