#include <optional>

#include "ardia/core/ac_host_visibility.h"
#include "content/public/browser/web_contents.h"
#include "content/public/browser/web_contents_user_data.h"

namespace ardiacore {

namespace {

class HostShown : public content::WebContentsUserData<HostShown> {
 public:
  bool shown = false;

 private:
  explicit HostShown(content::WebContents* contents)
      : content::WebContentsUserData<HostShown>(*contents) {}
  friend class content::WebContentsUserData<HostShown>;
  WEB_CONTENTS_USER_DATA_KEY_DECL();
};

WEB_CONTENTS_USER_DATA_KEY_IMPL(HostShown);

}

void NoteTabShownByHost(content::WebContents* contents, bool shown) {
  if (!contents) {
    return;
  }
  HostShown::CreateForWebContents(contents);
  HostShown::FromWebContents(contents)->shown = shown;
}

std::optional<bool> ShownByHost(content::WebContents* contents) {
  HostShown* state = contents ? HostShown::FromWebContents(contents) : nullptr;
  return state ? std::optional<bool>(state->shown) : std::nullopt;
}

}
