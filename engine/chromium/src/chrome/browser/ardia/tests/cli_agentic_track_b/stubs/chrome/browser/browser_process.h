#pragma once
#include "components/prefs/pref_service.h"

class BrowserProcess {
 public:
  PrefService prefs;
  PrefService* local_state() { return &prefs; }
};

inline BrowserProcess& StubBrowserProcess() {
  static BrowserProcess proc;
  return proc;
}

inline BrowserProcess* g_browser_process = &StubBrowserProcess();
