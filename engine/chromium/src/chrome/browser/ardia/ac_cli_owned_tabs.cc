// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_owned_tabs.h"

#include <map>
#include <memory>
#include <string>
#include <utility>

#include "ardia/core/ac_content_hooks.h"
#include "base/functional/bind.h"
#include "base/location.h"
#include "base/no_destructor.h"
#include "base/task/sequenced_task_runner.h"
#include "build/build_config.h"
#include "chrome/browser/ardia/ac_cli_tab_interceptors.h"
#include "content/public/browser/devtools_agent_host.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_observer.h"

#if !BUILDFLAG(IS_WIN)
#include "ardia/core/ac_host_visibility.h"
#include "chrome/browser/ardia/ac_engine.h"
#endif

namespace ardia {
namespace {

class OwnedTab : public content::WebContentsObserver {
 public:
  OwnedTab(std::string target_id, content::WebContents* contents)
      : content::WebContentsObserver(contents),
        target_id_(std::move(target_id)) {}

  void WebContentsDestroyed() override {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE, base::BindOnce(&ForgetCliOwnedTarget, target_id_));
  }

 private:
  const std::string target_id_;
};

std::map<std::string, std::unique_ptr<OwnedTab>>& OwnedTabs() {
  static base::NoDestructor<std::map<std::string, std::unique_ptr<OwnedTab>>>
      tabs;
  return *tabs;
}

}

void NoteCliOwnedTarget(const std::string& target_id) {
  content::DevToolsAgentHost* host =
      content::ArdiaDevToolsAgentHostForId(target_id);
  content::WebContents* contents = host ? host->GetWebContents() : nullptr;
  if (!contents || OwnedTabs().contains(target_id)) {
    return;
  }
  OwnedTabs()[target_id] = std::make_unique<OwnedTab>(target_id, contents);
  EnsureOwnedTabInterceptors(contents);
}

void ForgetCliOwnedTarget(const std::string& target_id) {
  OwnedTabs().erase(target_id);
}

bool IsCliOwnedTab(content::WebContents* contents) {
  if (!contents) {
    return false;
  }
  for (const auto& [target_id, tab] : OwnedTabs()) {
    if (tab->web_contents() == contents) {
      return true;
    }
  }
  return false;
}

}

#if !BUILDFLAG(IS_WIN)
AC_ARGS_CALL(ac_cli_owns_tab) {
  ardia::Reply out = call.TakeReply();
  std::optional<int> tab = call.args().FindInt("tab");
  content::WebContents* contents = tab ? ardia::TabWithId(*tab) : nullptr;
  out.Send(base::DictValue()
               .Set("owned", ardia::IsCliOwnedTab(contents))
               .Set("shown",
                    contents && ardiacore::TabWasInShownSlot(contents)));
}
#endif
