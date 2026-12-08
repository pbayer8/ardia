// Copyright 2026 Ardia. Apache-2.0.

#ifndef CHROME_BROWSER_ARDIA_AC_CLI_TAB_INTERCEPTORS_H_
#define CHROME_BROWSER_ARDIA_AC_CLI_TAB_INTERCEPTORS_H_

#include <cstdint>
#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <vector>

#include "base/types/expected.h"
#include "base/values.h"
#include "components/permissions/permission_prompt.h"

namespace content {
class BrowserContext;
class RenderFrameHost;
class WebContents;
}

namespace ardia {

void InstallCliTabInterceptors();

void EnsureOwnedTabInterceptors(content::WebContents* contents);

class ScopedAgentPermissionIgnore {
 public:
  explicit ScopedAgentPermissionIgnore(content::WebContents* contents);
  ~ScopedAgentPermissionIgnore();
  ScopedAgentPermissionIgnore(const ScopedAgentPermissionIgnore&) = delete;
  ScopedAgentPermissionIgnore& operator=(const ScopedAgentPermissionIgnore&) =
      delete;

 private:
  content::WebContents* previous_;
};

std::optional<bool> EvaluateAgentPermissionDecision(
    content::WebContents* contents,
    const std::vector<std::string_view>& kinds);

std::unique_ptr<permissions::PermissionPrompt> MaybeCreateAgentPermissionPrompt(
    content::WebContents* contents,
    permissions::PermissionPrompt::Delegate* delegate);

bool PrepareTabInterceptorsPatch(content::WebContents* contents,
                                 const base::DictValue& args,
                                 std::vector<std::string>* files_to_check,
                                 std::string* dir_to_check,
                                 uint64_t* request_seq,
                                 std::string* error);

bool IsCurrentTabInterceptorSeq(content::WebContents* contents,
                                uint64_t request_seq);

base::expected<base::DictValue, std::string> CommitTabInterceptors(
    content::WebContents* contents,
    const base::DictValue& args,
    uint64_t expected_seq);

struct ArmedFileChooserBinding;
struct DownloadTargetResolution;

void EnsureAgentDownloadDelegate(content::BrowserContext* browser_context);

DownloadTargetResolution ResolveTabDownloadTarget(
    content::WebContents* contents);

bool CanOpenSelectFileForContents(content::WebContents* contents);

ArmedFileChooserBinding CaptureFileChooserBinding(
    content::WebContents* contents,
    uint64_t nav_epoch);

bool FileChooserFrameAllowed(content::WebContents* contents,
                             content::RenderFrameHost* frame,
                             const ArmedFileChooserBinding& armed,
                             uint64_t nav_epoch);

bool EnterpriseFileAttachedScanActive(content::WebContents* contents);

std::vector<std::string> ResolveChooserPathsOnPool(
    std::vector<std::string> paths);

base::expected<base::DictValue, std::string> GetTabInterceptors(
    content::WebContents* contents);

base::expected<base::DictValue, std::string> AnswerTabDialog(
    content::WebContents* contents,
    int64_t id,
    bool accept,
    const std::string& prompt_text);

}

#endif
