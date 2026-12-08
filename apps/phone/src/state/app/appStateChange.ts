export type AppStateSteps = {
  sessionReturned: () => void;
  becameActive: () => void;
  resignActive: () => void;
  reportShownPage: () => void;
  rememberLaunchLook: () => void;
  wentToBackground: () => void;
};

export function appStateChanged(next: string, steps: AppStateSteps, ready = true) {
  if (next === "active") steps.sessionReturned();
  if (!ready) return;
  if (next === "active") {
    steps.becameActive();
    steps.reportShownPage();
    return;
  }
  steps.resignActive();
  steps.reportShownPage();
  steps.rememberLaunchLook();
  if (next === "background") steps.wentToBackground();
}
