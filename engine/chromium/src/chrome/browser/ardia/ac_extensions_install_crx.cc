#include "chrome/browser/ardia/ac_engine.h"

#include <memory>
#include <optional>
#include <utility>

#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/memory/scoped_refptr.h"
#include "base/strings/utf_string_conversions.h"
#include "chrome/browser/extensions/extension_install_prompt.h"
#include "chrome/browser/extensions/extension_management.h"
#include "chrome/browser/extensions/extension_tab_util.h"
#include "chrome/browser/profiles/profile.h"
#include "content/public/browser/web_contents.h"
#include "extensions/browser/crx_installer.h"
#include "extensions/browser/install/crx_install_error.h"
#include "extensions/browser/install_prompt_data.h"

using ardia::Reply;

AC_PROFILE_CALL(ac_extensions_install_crx) {
  const base::FilePath path = ardia::PathFromUTF8(call.String("path"));
  if (!path.IsAbsolute()) {
    return call.TakeReply().Error("an absolute path required");
  }
  Profile* profile = call.profile();
  if (extensions::ExtensionManagementFactory::GetForBrowserContext(profile)
          ->BlocklistedByDefault()) {
    return call.TakeReply().Error(
        "Extension installation is blocked by policy.");
  }
  content::WebContents* tab = nullptr;
  if (call.args().Find("tabId")) {
    const auto tab_id = call.args().FindInt("tabId");
    if (!tab_id || *tab_id <= 0 ||
        !extensions::ExtensionTabUtil::GetTabById(*tab_id, profile, false, &tab) ||
        !tab || tab->IsBeingDestroyed() || tab->GetBrowserContext() != profile) {
      return call.TakeReply().Error("The page that received the drop closed.");
    }
  }
  auto data = std::make_unique<extensions::InstallPromptData>(
      extensions::InstallPromptData::UNSET_PROMPT_TYPE);
  auto prompt = tab ? std::make_unique<ExtensionInstallPrompt>(tab, std::move(data))
                    : std::make_unique<ExtensionInstallPrompt>(
                          profile, gfx::NativeWindow(), std::move(data));
  scoped_refptr<extensions::CrxInstaller> installer =
      extensions::CrxInstaller::Create(profile, std::move(prompt));
  if (tab) {
    installer->set_error_on_unsupported_requirements(true);
    installer->set_install_immediately(true);
  }
  installer->set_off_store_install_allow_reason(
      extensions::CrxInstaller::OffStoreInstallAllowedFromSettingsPage);
  installer->AddInstallerCallback(base::BindOnce(
      [](Reply reply, scoped_refptr<extensions::CrxInstaller> installer,
         bool page_drop, const std::optional<extensions::CrxInstallError>& error) {
        if (error) {
          using Detail = extensions::CrxInstallErrorDetail;
          if (page_drop &&
              error->type() == extensions::CrxInstallErrorType::OTHER &&
              (error->detail() == Detail::USER_CANCELED ||
               error->detail() == Detail::USER_ABORTED)) {
            return reply.Send(base::DictValue().Set("canceled", true));
          }
          return reply.Error(base::UTF16ToUTF8(error->message()));
        }
        reply.Send(base::DictValue().Set(
            "id", installer->extension() ? installer->extension()->id()
                                         : installer->expected_id()));
      },
      call.TakeReply(), installer, tab != nullptr));
  installer->InstallCrx(path);
}
