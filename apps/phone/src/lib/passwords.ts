export type PasswordsState = { supported: boolean; providerEnabled: boolean; count: number; offersToSave?: boolean; neverSaved?: number; needsScreenLock?: boolean; lockUnavailable?: boolean; leftOnPhone?: boolean; offNotSaved?: boolean; saveFailed?: boolean };

export const PASSWORDS_MIRRORED_BUCKETS = ["0", "1-10", "11-100", "101-1000", "1000+"] as const;

export type PasswordsMirroredBucket = (typeof PASSWORDS_MIRRORED_BUCKETS)[number];

export function passwordsMirroredBucket(count: number): PasswordsMirroredBucket {
  if (!Number.isFinite(count) || count < 1) return "0";
  if (count <= 10) return "1-10";
  if (count <= 100) return "11-100";
  if (count <= 1000) return "101-1000";
  return "1000+";
}

export const passwordsOffered = (state: PasswordsState | null, syncEnabled: boolean) => syncEnabled && state?.supported === true;

export const passwordsLeftAfterStop = (removed: unknown) => removed === false;

export const passwordsLeftByStopAfter = (leftByStop: boolean, state: PasswordsState | null) => leftByStop && (state === null || state.leftOnPhone === true);

export const passwordsAfterRefresh = <State extends PasswordsState>(previous: { state: State | null; leftByStop: boolean }, read: State | null) =>
  read ? { state: read, leftByStop: passwordsLeftByStopAfter(previous.leftByStop, read) } : previous;

export const passwordsStillOnPhone = (state: PasswordsState | null, leftByStop = false) => leftByStop || state?.leftOnPhone === true;

export type PasswordsLeftCopy = { title: string; footer: string; action: string };

export function passwordsLeftCopy(platform: "android" | "ios"): PasswordsLeftCopy {
  return platform === "ios"
    ? { title: "Passwords Are Still on This iPhone", footer: "Ardia couldn’t remove your Mac’s passwords from this iPhone. Try again to remove them.", action: "Remove Passwords" }
    : { title: "Passwords Are Still on This Phone", footer: "Ardia couldn’t remove your desktop’s passwords from this phone. Removing them also turns off filling passwords from your desktop.", action: "Remove Passwords" };
}

export type PasswordsCopy = { title: string; autofill: string; on: string; off: string; footerOff: string; footerOn: string; offerToSave: string; offerToSaveFooter: string; clearNeverSaved: string };

export function passwordsCopy(platform: "android" | "ios"): PasswordsCopy {
  const common = { title: "Passwords", autofill: "AutoFill Passwords", on: "On", off: "Off", offerToSave: "Offer to Save Passwords", clearNeverSaved: "Clear Never-Saved Sites" };
  return platform === "ios"
    ? { ...common, offerToSaveFooter: "After you sign in to a site in Ardia, it offers to save or update the password, and it syncs to your Mac. Never in private tabs.", autofill: "Fill Passwords from Your Mac", footerOff: "Fills passwords saved on your Mac into Ardia’s tabs after Face ID or your passcode. Tap the password suggestion above the keyboard or choose Fill Password in the page menu.", footerOn: "Passwords from every profile you sync fill only in Ardia’s tabs, private ones too, after Face ID or your passcode. Tap the password suggestion above the keyboard or choose Fill Password in the page menu." }
    : {
        ...common,
        autofill: "Fill Passwords from Your Desktop",
        offerToSaveFooter: "After you sign in to a site in Ardia, it offers to save or update the password, and it syncs to your desktop. Never in private tabs.",
        footerOff: "Fills passwords saved on your desktop into Ardia’s tabs, after your fingerprint, face or screen lock. Other apps and browsers keep their own AutoFill.",
        footerOn: "Passwords from every synced profile on your desktop fill in Ardia’s tabs, private ones too, after your fingerprint, face or screen lock. Ardia never offers them to other apps.",
      };
}

export function passwordsReadyLine(state: PasswordsState, platform: "android" | "ios" = "ios"): string {
  if (platform === "android") {
    if (state.leftOnPhone) return "Passwords are still on this phone. Remove them below.";
    if (state.saveFailed) return "Ardia couldn’t save this setting, so filling is still off. Try again.";
    if (state.offNotSaved) return "Ardia couldn’t save this setting. Passwords stay off, and Ardia keeps trying to save it.";
    if (state.needsScreenLock) return "Set a screen lock on this phone to fill passwords.";
    if (state.lockUnavailable) return "Your fingerprint and screen lock can’t be checked right now. Try again later.";
    if (!state.providerEnabled) return "Fills only in Ardia’s own tabs.";
    if (state.count === 0) return "No passwords from your desktop yet.";
    return state.count === 1 ? "1 password from your desktop is ready." : `${state.count.toLocaleString("en-US")} passwords from your desktop are ready.`;
  }
  if (state.leftOnPhone) return "Passwords are still on this iPhone. Remove them in Sync settings.";
  if (state.saveFailed) return "Ardia couldn’t save this setting, so filling is still off. Try again.";
  if (state.offNotSaved) return "Ardia couldn’t save this setting. Passwords stay off, and Ardia keeps trying to save it.";
  if (state.needsScreenLock) return "Set a passcode on this iPhone to fill passwords.";
  if (state.lockUnavailable) return "Face ID and your passcode can’t be checked right now. Try again later.";
  if (!state.providerEnabled) return "Fills only in Ardia’s own tabs.";
  if (state.count === 0) return "No passwords from your Mac yet.";
  return state.count === 1 ? "1 password from your Mac is ready." : `${state.count.toLocaleString("en-US")} passwords from your Mac are ready.`;
}

export const passwordsTelemetry = (state: PasswordsState | null, syncEnabled: boolean) =>
  syncEnabled && state?.supported ? { passwords_mirrored_bucket: passwordsMirroredBucket(state.providerEnabled ? state.count : 0), autofill_provider_enabled: state.providerEnabled } : {};

export function latestWins<T>(set: (value: T) => void) {
  let version = 0;
  return {
    pushed(value: T) {
      version += 1;
      set(value);
    },
    async read(load: () => Promise<T | null>): Promise<T | null> {
      const started = version;
      const value = await load();
      if (value !== null && version === started) {
        version += 1;
        set(value);
      }
      return value;
    },
  };
}

export function whenSettled<T>(read: () => T, settled: (value: T) => boolean, subscribe: (listener: () => void) => () => void, within: number): Promise<T> {
  return new Promise((resolve) => {
    if (settled(read())) return resolve(read());
    let done = false;
    let stop = () => {};
    const finish = () => {
      if (done) return;
      done = true;
      stop();
      clearTimeout(timer);
      resolve(read());
    };
    const timer = setTimeout(finish, within);
    stop = subscribe(() => {
      if (settled(read())) finish();
    });
  });
}

export const neverSavedLine = (count: number | undefined) => (!count ? "" : count === 1 ? "1 site is never offered." : `${count.toLocaleString("en-US")} sites are never offered.`);
