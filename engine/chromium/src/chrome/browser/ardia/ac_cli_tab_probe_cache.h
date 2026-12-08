// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_TAB_PROBE_CACHE_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_TAB_PROBE_CACHE_H_

#include <map>
#include <memory>
#include <set>
#include <string>

#include "base/memory/ref_counted.h"
#include "base/values.h"
#include "chrome/browser/ardia/ac_cli_cdp.h"

namespace content {
class WebContents;
}

namespace ardia {

inline constexpr size_t kMaxProbeChildSessions = 32;

class TabProbeSetup : public base::RefCounted<TabProbeSetup> {
 public:
  TabProbeSetup();
  TabProbeSetup(const TabProbeSetup&) = delete;
  TabProbeSetup& operator=(const TabProbeSetup&) = delete;

  std::set<std::string> pending;
  std::set<std::string> failed;

 private:
  friend class base::RefCounted<TabProbeSetup>;
  ~TabProbeSetup();
};

struct TabProbeTargets {
  TabProbeTargets();
  TabProbeTargets(TabProbeTargets&&);
  TabProbeTargets& operator=(TabProbeTargets&&);
  ~TabProbeTargets();

  std::map<std::string, std::string> children;
  std::map<std::string, std::string> parents;
  bool incomplete = false;
  scoped_refptr<TabProbeSetup> setup;
};

bool TabProbeSetupPending(const TabProbeTargets& targets);
bool TabProbeSetupFailed(const TabProbeTargets& targets);

struct LeasedProbe {
  std::unique_ptr<CdpSession> probe;
  TabProbeTargets targets;
};

base::ListValue IframeOnlyTargetFilter();
base::DictValue TabProbeAutoAttachParams();

bool HandleTabTargetEvent(CdpSession* probe,
                          TabProbeTargets& targets,
                          const std::string& event_session_id,
                          const std::string& method,
                          const base::DictValue& params,
                          bool cut);

LeasedProbe TakePooledTabProbe(content::WebContents* contents);

void PutPooledTabProbe(content::WebContents* contents,
                       std::unique_ptr<CdpSession> probe,
                       TabProbeTargets targets);

}

#endif
