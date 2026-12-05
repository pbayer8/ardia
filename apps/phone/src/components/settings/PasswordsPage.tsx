import { useEffect, useState } from "react";
import { AppState, Platform } from "react-native";
import { neverSavedLine, passwordsCopy, passwordsLeftCopy, passwordsReadyLine } from "../../lib/passwords";
import { popSettings } from "../../state/settings/nav";
import { clearNeverSavedSites, refreshPasswords, removePasswordsFromPhone, setPasswordsFill, setPasswordsOfferToSave, usePasswords } from "../../state/settings/passwords";
import { ButtonRow, Group, SettingsPage, ToggleRow } from "./SettingsKit";

export function PasswordsPage() {
  const state = usePasswords((s) => s.state);
  const platform = Platform.OS === "ios" ? "ios" : "android";
  const copy = passwordsCopy(platform);
  const left = passwordsLeftCopy(platform);
  const [removing, setRemoving] = useState(false);
  const removePasswords = async () => {
    setRemoving(true);
    await removePasswordsFromPhone();
    setRemoving(false);
  };
  useEffect(() => {
    void refreshPasswords();
    const returns = AppState.addEventListener("change", (next) => {
      if (next === "active") void refreshPasswords();
    });
    return () => returns.remove();
  }, []);
  return (
    <SettingsPage title={copy.title} onBack={popSettings}>
      {state?.supported ? (
        <Group footer={state.providerEnabled ? copy.footerOn : copy.footerOff}>
          <ToggleRow title={copy.autofill} value={state.providerEnabled} detail={passwordsReadyLine(state, platform)} onChange={(on) => void setPasswordsFill(on)} />
        </Group>
      ) : null}
      {state?.supported && state.providerEnabled ? (
        <Group footer={[copy.offerToSaveFooter, neverSavedLine(state.neverSaved)].filter(Boolean).join(" ")}>
          <ToggleRow title={copy.offerToSave} value={state.offersToSave === true} onChange={(on) => void setPasswordsOfferToSave(on)} />
          {state.neverSaved ? <ButtonRow title={copy.clearNeverSaved} onPress={() => void clearNeverSavedSites()} /> : null}
        </Group>
      ) : null}
      {platform === "android" && state?.leftOnPhone ? (
        <Group header={left.title} footer={left.footer}>
          <ButtonRow title={left.action} destructive enabled={!removing} busy={removing} onPress={() => void removePasswords()} />
        </Group>
      ) : null}
    </SettingsPage>
  );
}
