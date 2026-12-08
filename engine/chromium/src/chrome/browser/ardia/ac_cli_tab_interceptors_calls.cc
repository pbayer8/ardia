// Copyright 2026 Ardia. Apache-2.0.

#include "chrome/browser/ardia/ac_cli_tab_interceptors.h"

#include <memory>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <variant>
#include <vector>

#include "base/containers/flat_map.h"
#include "base/files/file_path.h"
#include "base/functional/bind.h"
#include "base/location.h"
#include "base/memory/ptr_util.h"
#include "base/memory/raw_ptr.h"
#include "base/memory/weak_ptr.h"
#include "base/supports_user_data.h"
#include "base/task/sequenced_task_runner.h"
#include "base/task/task_traits.h"
#include "base/task/thread_pool.h"
#include "chrome/browser/ardia/ac_cli_ops.h"
#include "chrome/browser/ardia/ac_cli_tab_interceptors_fs.h"
#include "chrome/browser/ardia/ac_cli_tab_interceptors_policy.h"
#include "chrome/browser/ardia/ac_engine.h"
#include "chrome/browser/download/chrome_download_manager_delegate.h"
#include "chrome/browser/download/download_core_service.h"
#include "chrome/browser/download/download_core_service_factory.h"
#include "chrome/browser/download/download_prefs.h"
#include "chrome/browser/download/download_target_determiner.h"
#include "chrome/browser/profiles/profile.h"
#include "chrome/browser/ui/select_file_policy/chrome_select_file_policy.h"
#include "components/download/public/common/download_danger_type.h"
#include "components/download/public/common/download_interrupt_reasons.h"
#include "components/download/public/common/download_item.h"
#include "components/download/public/common/download_item_rename_handler.h"
#include "components/download/public/common/download_path_reservation_tracker.h"
#include "components/download/public/common/download_target_info.h"
#include "components/enterprise/buildflags/buildflags.h"
#include "components/permissions/permission_prompt.h"
#include "components/permissions/permission_request.h"
#include "components/permissions/permission_util.h"
#include "components/permissions/request_type.h"
#include "content/public/browser/browser_context.h"
#include "content/public/browser/download_item_utils.h"
#include "content/public/browser/download_manager.h"
#include "content/public/browser/download_manager_delegate.h"
#include "content/public/browser/render_frame_host.h"
#include "content/public/browser/web_contents.h"
#include "ui/shell_dialogs/selected_file_info.h"
#include "url/origin.h"

#if BUILDFLAG(ENTERPRISE_CLOUD_CONTENT_ANALYSIS)
#include "chrome/browser/enterprise/connectors/analysis/content_analysis_delegate.h"
#endif

namespace ardia {
namespace {

const char* PermissionKindName(permissions::RequestType type) {
  using permissions::RequestType;
  switch (type) {
    case RequestType::kSensors:
      return "sensors";
    case RequestType::kKeyboardLock:
      return "keyboardLock";
    default:
      return nullptr;
  }
}

bool RequestsSupportTemporaryGrants(
    permissions::PermissionPrompt::Delegate* delegate) {
  if (!delegate || delegate->Requests().empty()) {
    return false;
  }
  for (const auto& request : delegate->Requests()) {
    if (!permissions::PermissionUtil::DoesSupportTemporaryGrants(
            request->GetContentSettingsType())) {
      return false;
    }
  }
  return true;
}

class AgentPermissionPrompt : public permissions::PermissionPrompt {
 public:
  AgentPermissionPrompt(Delegate* delegate, bool allow)
      : delegate_(delegate), allow_(allow) {
    base::SequencedTaskRunner::GetCurrentDefault()->PostTask(
        FROM_HERE,
        base::BindOnce(&AgentPermissionPrompt::Decide,
                       weak_factory_.GetWeakPtr()));
  }

  ~AgentPermissionPrompt() override = default;

  bool UpdateAnchor() override { return true; }
  TabSwitchingBehavior GetTabSwitchingBehavior() override { return TabSwitchingBehavior::kKeepPromptAlive; }
  permissions::PermissionPromptDisposition GetPromptDisposition() const override {
    return permissions::PermissionPromptDisposition::CUSTOM_MODAL_DIALOG;
  }
  bool IsAskPrompt() const override { return true; }
  std::optional<gfx::Rect> GetViewBoundsInScreen() const override { return std::nullopt; }
  std::vector<permissions::ElementAnchoredBubbleVariant> GetPromptVariants() const override { return {}; }
  std::optional<permissions::feature_params::PermissionElementPromptPosition> GetPromptPosition() const override {
    return std::nullopt;
  }

 private:
  void Decide() {
    if (!delegate_ || delegate_->GetCurrentPrompt() != this) {
      return;
    }
    const PromptOptions options(std::monostate{});
    if (allow_ && RequestsSupportTemporaryGrants(delegate_)) {
      delegate_->AcceptThisTime(options);
    } else {
      ScopedAgentPermissionIgnore suppress(
          delegate_->GetAssociatedWebContents());
      delegate_->Ignore(options);
    }
  }

  raw_ptr<Delegate> delegate_;
  bool allow_;
  base::WeakPtrFactory<AgentPermissionPrompt> weak_factory_{this};
};

content::WebContents* ValidTabForInterceptor(const base::DictValue& args,
                                             std::string* error) {
  std::optional<int> tab = args.FindInt("tab");
  content::WebContents* contents = tab ? TabWithId(*tab) : nullptr;
  if (!contents || contents->IsBeingDestroyed()) {
    *error = "no such tab";
    return nullptr;
  }
  if (std::optional<std::string> refused = CliTabRefusal(contents)) {
    *error = std::move(*refused);
    return nullptr;
  }
  return contents;
}

std::string ValidateInterceptorPathsOnPool(
    std::vector<std::string> files,
    std::string directory) {
  std::string error;
  for (const std::string& p : files) {
    if (!ValidateInterceptorRegularFile(p, &error)) {
      return error;
    }
  }
  if (!directory.empty() && !ValidateInterceptorDirectory(directory, &error)) {
    return error;
  }
  return std::string();
}

const char kAgentDownloadDelegateKey[] = "ardia_agent_download_delegate";

class AgentDownloadManagerDelegate : public base::SupportsUserData::Data,
                                     public content::DownloadManagerDelegate,
                                     public DownloadTargetDeterminerDelegate {
 public:
  static void Install(content::BrowserContext* context) {
    if (!context || context->GetUserData(kAgentDownloadDelegateKey)) return;
    content::DownloadManager* manager = context->GetDownloadManager();
    if (!manager) return;
    context->SetUserData(
        kAgentDownloadDelegateKey,
        base::WrapUnique(new AgentDownloadManagerDelegate(manager)));
  }

  ~AgentDownloadManagerDelegate() override = default;

  void Shutdown() override {
    redirect_dirs_.clear();
    if (original_delegate_) original_delegate_.ExtractAsDangling()->Shutdown();
    download_manager_ = nullptr;
  }
  void OnDownloadCanceledAtShutdown(download::DownloadItem* d) override {
    if (original_delegate_) original_delegate_->OnDownloadCanceledAtShutdown(d);
  }
  void GetNextId(content::DownloadIdCallback cb) override {
    if (original_delegate_) original_delegate_->GetNextId(std::move(cb));
    else content::DownloadManagerDelegate::GetNextId(std::move(cb));
  }
  bool DetermineDownloadTarget(download::DownloadItem* item,
                               download::DownloadTargetCallback* cb) override {
    content::WebContents* contents =
        item ? content::DownloadItemUtils::GetWebContents(item) : nullptr;
    const DownloadTargetResolution decision = ResolveTabDownloadTarget(contents);
    if (decision.action == DownloadTargetAction::kDefault) {
      return original_delegate_ &&
             original_delegate_->DetermineDownloadTarget(item, cb);
    }
    if (decision.action == DownloadTargetAction::kCancel) {
      download::DownloadTargetInfo info;
      info.interrupt_reason = download::DOWNLOAD_INTERRUPT_REASON_USER_CANCELED;
      std::move(*cb).Run(std::move(info));
      return true;
    }
    if (!item || item->IsTransient() || !item->GetForcedFilePath().empty()) {
      return original_delegate_ &&
             original_delegate_->DetermineDownloadTarget(item, cb);
    }
    ChromeDownloadManagerDelegate* chrome = ChromeDelegate();
    if (!chrome || !chrome->download_prefs()) {
      download::DownloadTargetInfo info;
      info.interrupt_reason = download::DOWNLOAD_INTERRUPT_REASON_FILE_ACCESS_DENIED;
      std::move(*cb).Run(std::move(info));
      return true;
    }
    redirect_dirs_[item->GetId()] =
        PathFromUTF8(decision.directory).StripTrailingSeparators();
    DownloadTargetDeterminer::Start(
        item, base::FilePath(), download::DownloadPathReservationTracker::UNIQUIFY,
        chrome->download_prefs(), this,
        base::BindOnce(&AgentDownloadManagerDelegate::OnTargetDetermined,
                       weak_factory_.GetWeakPtr(), item->GetId(), std::move(*cb)));
    return true;
  }
  bool ShouldAutomaticallyOpenFile(const GURL& u, const base::FilePath& p) override {
    return original_delegate_ && original_delegate_->ShouldAutomaticallyOpenFile(u, p);
  }
  bool ShouldAutomaticallyOpenFileByPolicy(const GURL& u, const base::FilePath& p) override {
    return original_delegate_ && original_delegate_->ShouldAutomaticallyOpenFileByPolicy(u, p);
  }
  bool ShouldCompleteDownload(download::DownloadItem* item, base::OnceClosure cb) override {
    return !original_delegate_ || original_delegate_->ShouldCompleteDownload(item, std::move(cb));
  }
  bool ShouldOpenDownload(download::DownloadItem* item,
                          content::DownloadOpenDelayedCallback cb) override {
    content::WebContents* contents =
        item ? content::DownloadItemUtils::GetWebContents(item) : nullptr;
    const bool safe =
        item && !item->IsDangerous() && !item->IsInsecure() &&
        item->GetDangerType() == download::DOWNLOAD_DANGER_TYPE_NOT_DANGEROUS;
    if (ShouldBypassRedirectOpenDownload(ResolveTabDownloadTarget(contents).action, safe)) {
      return true;
    }
    return !original_delegate_ || original_delegate_->ShouldOpenDownload(item, std::move(cb));
  }
  bool ShouldObfuscateDownload(download::DownloadItem* item) override {
    return original_delegate_ && original_delegate_->ShouldObfuscateDownload(item);
  }
  bool InterceptDownloadIfApplicable(
      const GURL& url, const std::string& ua, const std::string& disp,
      const std::string& mime, const std::string& origin, int64_t len,
      bool transient, bool content_init, content::WebContents* wc) override {
    return original_delegate_ && original_delegate_->InterceptDownloadIfApplicable(
        url, ua, disp, mime, origin, len, transient, content_init, wc);
  }
  void GetSaveDir(content::BrowserContext* ctx, base::FilePath* web_dir, base::FilePath* dl_dir) override {
    if (original_delegate_) original_delegate_->GetSaveDir(ctx, web_dir, dl_dir);
  }
  void ChooseSavePath(content::WebContents* wc, const base::FilePath& path,
                      const base::FilePath::StringType& ext, bool complete,
                      content::SavePackagePathPickedCallback cb) override {
    if (original_delegate_) original_delegate_->ChooseSavePath(wc, path, ext, complete, std::move(cb));
  }
  void SanitizeSavePackageResourceName(base::FilePath* name, const GURL& url) override {
    if (original_delegate_) original_delegate_->SanitizeSavePackageResourceName(name, url);
  }
  void SanitizeDownloadParameters(download::DownloadUrlParameters* p) override {
    if (original_delegate_) original_delegate_->SanitizeDownloadParameters(p);
  }
  void OpenDownload(download::DownloadItem* d) override {
    if (original_delegate_) original_delegate_->OpenDownload(d);
  }
  void ShowDownloadInShell(download::DownloadItem* d) override {
    if (original_delegate_) original_delegate_->ShowDownloadInShell(d);
  }
  std::string ApplicationClientIdForFileScanning() override {
    return original_delegate_ ? original_delegate_->ApplicationClientIdForFileScanning() : std::string();
  }
  void CheckDownloadAllowed(
      const content::WebContents::Getter& getter, const GURL& url,
      const std::string& method, std::optional<url::Origin> initiator,
      bool cross_origin, bool content_init, const std::string& mime,
      std::optional<ui::PageTransition> transition,
      content::CheckDownloadAllowedCallback cb) override {
    if (original_delegate_)
      original_delegate_->CheckDownloadAllowed(getter, url, method, std::move(initiator), cross_origin, content_init, mime, transition, std::move(cb));
    else
      content::DownloadManagerDelegate::CheckDownloadAllowed(getter, url, method, std::move(initiator), cross_origin, content_init, mime, transition, std::move(cb));
  }
  download::QuarantineConnectionCallback GetQuarantineConnectionCallback() override {
    return original_delegate_ ? original_delegate_->GetQuarantineConnectionCallback()
                              : content::DownloadManagerDelegate::GetQuarantineConnectionCallback();
  }
  std::unique_ptr<download::DownloadItemRenameHandler> GetRenameHandlerForDownload(download::DownloadItem* item) override {
    return original_delegate_ ? original_delegate_->GetRenameHandlerForDownload(item) : nullptr;
  }
  download::DownloadItem* GetDownloadByGuid(const std::string& guid) override {
    return download_manager_ ? download_manager_->GetDownloadByGuid(guid) : nullptr;
  }
  void CheckSavePackageAllowed(
      download::DownloadItem* item, base::flat_map<base::FilePath, base::FilePath> files,
      content::SavePackageAllowedCallback cb) override {
    if (original_delegate_)
      original_delegate_->CheckSavePackageAllowed(item, std::move(files), std::move(cb));
    else
      content::DownloadManagerDelegate::CheckSavePackageAllowed(item, std::move(files), std::move(cb));
  }
  void AttachExtraInfo(download::DownloadItem* item) override {
    if (original_delegate_) original_delegate_->AttachExtraInfo(item);
  }
  bool SupportsHistoryLoading() override {
    return original_delegate_ && original_delegate_->SupportsHistoryLoading();
  }

  void GetInsecureDownloadStatus(download::DownloadItem* download, const base::FilePath& virtual_path,
                                 GetInsecureDownloadStatusCallback cb) override {
    if (DownloadTargetDeterminerDelegate* d = ChromeDelegate())
      d->GetInsecureDownloadStatus(download, virtual_path, std::move(cb));
    else
      std::move(cb).Run(download::DownloadItem::InsecureDownloadStatus::UNKNOWN);
  }
  void NotifyExtensions(download::DownloadItem*, const base::FilePath&, NotifyExtensionsCallback cb) override {
    std::move(cb).Run(base::FilePath(), download::DownloadPathReservationTracker::UNIQUIFY);
  }
  void ReserveVirtualPath(
      download::DownloadItem* download, const base::FilePath& virtual_path, bool,
      download::DownloadPathReservationTracker::FilenameConflictAction,
      const base::FilePath&, ReservedPathCallback cb) override {
    auto it = download ? redirect_dirs_.find(download->GetId()) : redirect_dirs_.end();
    if (it == redirect_dirs_.end() || it->second.empty()) {
      std::move(cb).Run(download::PathValidationResult::PATH_NOT_WRITABLE, base::FilePath());
      return;
    }
    download::DownloadPathReservationTracker::GetReservedPath(
        download, it->second.Append(virtual_path.BaseName()), base::FilePath(), base::FilePath(),
        false, download::DownloadPathReservationTracker::UNIQUIFY, std::move(cb), it->second);
  }
  void RequestConfirmation(download::DownloadItem* download, const base::FilePath& virtual_path,
                           DownloadConfirmationReason reason, ConfirmationCallback cb) override {
    auto it = download ? redirect_dirs_.find(download->GetId()) : redirect_dirs_.end();
    const bool is_pref = reason == DownloadConfirmationReason::PREFERENCE ||
                         reason == DownloadConfirmationReason::SAVE_AS;
    const bool in_dir = it != redirect_dirs_.end() && !it->second.empty() && !virtual_path.empty() &&
                        virtual_path.DirName().StripTrailingSeparators() == it->second;
    if (ShouldSuppressRedirectConfirmation(is_pref, in_dir)) {
      std::move(cb).Run(DownloadConfirmationResult::CONTINUE_WITHOUT_CONFIRMATION,
                        ui::SelectedFileInfo(virtual_path));
      return;
    }
    std::move(cb).Run(DownloadConfirmationResult::CANCELED, ui::SelectedFileInfo());
  }
  void DetermineLocalPath(download::DownloadItem* download, const base::FilePath& virtual_path,
                          download::LocalPathCallback cb) override {
    if (DownloadTargetDeterminerDelegate* d = ChromeDelegate())
      d->DetermineLocalPath(download, virtual_path, std::move(cb));
    else
      std::move(cb).Run(virtual_path, virtual_path.BaseName());
  }
  void CheckDownloadUrl(download::DownloadItem* download, const base::FilePath& virtual_path,
                        CheckDownloadUrlCallback cb) override {
    if (DownloadTargetDeterminerDelegate* d = ChromeDelegate())
      d->CheckDownloadUrl(download, virtual_path, std::move(cb));
    else
      std::move(cb).Run(download::DOWNLOAD_DANGER_TYPE_NOT_DANGEROUS);
  }
  void GetFileMimeType(const base::FilePath& path, GetFileMimeTypeCallback cb) override {
    if (DownloadTargetDeterminerDelegate* d = ChromeDelegate())
      d->GetFileMimeType(path, std::move(cb));
    else
      std::move(cb).Run(std::string());
  }

 private:
  explicit AgentDownloadManagerDelegate(content::DownloadManager* manager)
      : download_manager_(manager),
        original_delegate_(manager->GetDelegate()) {
    download_manager_->SetDelegate(this);
  }

  ChromeDownloadManagerDelegate* ChromeDelegate() const {
    if (!original_delegate_ || !download_manager_) return nullptr;
    Profile* profile =
        Profile::FromBrowserContext(download_manager_->GetBrowserContext());
    DownloadCoreService* core =
        profile ? DownloadCoreServiceFactory::GetForBrowserContext(profile)
                : nullptr;
    return core ? core->GetDownloadManagerDelegate() : nullptr;
  }

  void OnTargetDetermined(uint32_t download_id,
                          download::DownloadTargetCallback callback,
                          download::DownloadTargetInfo info,
                          safe_browsing::DownloadFileType::DangerLevel) {
    redirect_dirs_.erase(download_id);
    download::DownloadItem* item =
        download_manager_ ? download_manager_->GetDownload(download_id) : nullptr;
    if (ChromeDownloadManagerDelegate* chrome = ChromeDelegate();
        chrome && item && chrome->ShouldBlockFile(item, info.danger_type)) {
      info.interrupt_reason =
          download::DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED;
      info.danger_type = download::DOWNLOAD_DANGER_TYPE_NOT_DANGEROUS;
    }
    std::move(callback).Run(std::move(info));
  }

  raw_ptr<content::DownloadManager> download_manager_;
  raw_ptr<content::DownloadManagerDelegate> original_delegate_;
  base::flat_map<uint32_t, base::FilePath> redirect_dirs_;
  base::WeakPtrFactory<AgentDownloadManagerDelegate> weak_factory_{this};
};

}

void EnsureAgentDownloadDelegate(content::BrowserContext* browser_context) {
  AgentDownloadManagerDelegate::Install(browser_context);
}

std::unique_ptr<permissions::PermissionPrompt> MaybeCreateAgentPermissionPrompt(
    content::WebContents* contents,
    permissions::PermissionPrompt::Delegate* delegate) {
  if (!contents || contents->IsBeingDestroyed() ||
      CliTabRefusal(contents).has_value()) {
    return nullptr;
  }
  content::RenderFrameHost* main = contents->GetPrimaryMainFrame();
  if (!main || CliFrameRefused(main)) {
    return nullptr;
  }
  std::vector<std::string_view> kinds;
  if (delegate) {
    kinds.reserve(delegate->Requests().size());
    for (const auto& request : delegate->Requests()) {
      const char* kind = PermissionKindName(request->request_type());
      kinds.push_back(kind ? std::string_view(kind) : std::string_view());
    }
  }
  std::optional<bool> allow = EvaluateAgentPermissionDecision(contents, kinds);
  if (!allow.has_value()) {
    return nullptr;
  }
  if (*allow && delegate) {
    for (const auto& request : delegate->Requests()) {
      content::RenderFrameHost* rfh =
          content::RenderFrameHost::FromID(request->get_requesting_frame_id());
      if (rfh && CliFrameRefused(rfh)) {
        allow = false;
        break;
      }
    }
  }
  return std::make_unique<AgentPermissionPrompt>(delegate, *allow);
}

bool CanOpenSelectFileForContents(content::WebContents* contents) {
  return contents && ChromeSelectFilePolicy(contents).CanOpenSelectFileDialog();
}

ArmedFileChooserBinding CaptureFileChooserBinding(
    content::WebContents* contents,
    uint64_t nav_epoch) {
  ArmedFileChooserBinding binding;
  content::RenderFrameHost* main =
      contents ? contents->GetPrimaryMainFrame() : nullptr;
  if (!main) return binding;
  const url::Origin& main_origin = main->GetLastCommittedOrigin();
  binding.valid = true;
  binding.opaque = main_origin.opaque();
  if (!binding.opaque) binding.origin = main_origin.Serialize();
  binding.nav_epoch = nav_epoch;
  return binding;
}

bool FileChooserFrameAllowed(content::WebContents* contents,
                             content::RenderFrameHost* frame,
                             const ArmedFileChooserBinding& armed,
                             uint64_t nav_epoch) {
  if (!contents || !frame) return false;
  content::RenderFrameHost* main = contents->GetPrimaryMainFrame();
  if (!main) return false;
  const url::Origin& frame_origin = frame->GetLastCommittedOrigin();
  const url::Origin& main_origin = main->GetLastCommittedOrigin();
  if (!FileChooserOriginAllowed(frame == main, frame_origin.opaque(),
                                main_origin.opaque(),
                                frame_origin.IsSameOriginWith(main_origin))) {
    return false;
  }
  const std::string main_serialized =
      main_origin.opaque() ? std::string() : main_origin.Serialize();
  return armed.Matches(main_origin.opaque(), main_serialized, nav_epoch);
}

bool EnterpriseFileAttachedScanActive(content::WebContents* contents) {
#if BUILDFLAG(ENTERPRISE_CLOUD_CONTENT_ANALYSIS)
  if (!contents) return false;
  Profile* profile = Profile::FromBrowserContext(contents->GetBrowserContext());
  if (!profile) return false;
  enterprise_connectors::ContentAnalysisDelegate::Data data;
  return enterprise_connectors::ContentAnalysisDelegate::IsEnabled(
      profile, contents->GetLastCommittedURL(), &data,
      enterprise_connectors::AnalysisConnector::FILE_ATTACHED);
#else
  (void)contents;
  return false;
#endif
}

std::vector<std::string> ResolveChooserPathsOnPool(
    std::vector<std::string> paths) {
  std::vector<std::string> out;
  out.reserve(paths.size());
  for (const std::string& raw : paths) {
    std::string canonical;
    if (!ResolveValidatedInterceptorRegularFile(raw, &canonical, nullptr)) {
      return {};
    }
    out.push_back(std::move(canonical));
  }
  return out;
}

}

AC_ARGS_CALL(ac_cli_set_interceptors) {
  ardia::Reply out = call.TakeReply();
  std::string error;
  content::WebContents* contents = ardia::ValidTabForInterceptor(call.args(), &error);
  if (!contents) return out.Error(error);
  std::vector<std::string> files_to_check;
  std::string dir_to_check;
  uint64_t request_seq = 0;
  if (!ardia::PrepareTabInterceptorsPatch(contents, call.args(), &files_to_check,
                                          &dir_to_check, &request_seq, &error)) {
    return out.Error(error);
  }
  if (files_to_check.empty() && dir_to_check.empty()) {
    auto result = ardia::CommitTabInterceptors(contents, call.args(), request_seq);
    return result.has_value() ? out.Send(std::move(*result)) : out.Error(result.error());
  }
  base::ThreadPool::PostTaskAndReplyWithResult(
      FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
      base::BindOnce(&ardia::ValidateInterceptorPathsOnPool,
                     std::move(files_to_check), std::move(dir_to_check)),
      base::BindOnce(
          [](base::WeakPtr<content::WebContents> weak_contents, base::DictValue args,
             uint64_t request_seq, ardia::Reply reply, std::string disk_error) {
            if (!weak_contents || weak_contents->IsBeingDestroyed())
              return reply.Error("no such tab");
            if (auto refused = ardia::CliTabRefusal(weak_contents.get()))
              return reply.Error(*refused);
            if (!ardia::IsCurrentTabInterceptorSeq(weak_contents.get(), request_seq))
              return reply.Error("superseded by newer interceptor update");
            if (!disk_error.empty()) return reply.Error(disk_error);
            auto result = ardia::CommitTabInterceptors(weak_contents.get(), args, request_seq);
            result.has_value() ? reply.Send(std::move(*result)) : reply.Error(result.error());
          },
          contents->GetWeakPtr(), call.args().Clone(), request_seq, std::move(out)));
}

AC_ARGS_CALL(ac_cli_get_interceptors) {
  ardia::Reply out = call.TakeReply();
  std::string error;
  content::WebContents* contents = ardia::ValidTabForInterceptor(call.args(), &error);
  if (!contents) return out.Error(error);
  auto result = ardia::GetTabInterceptors(contents);
  result.has_value() ? out.Send(std::move(*result)) : out.Error(result.error());
}

AC_ARGS_CALL(ac_cli_answer_dialog) {
  ardia::Reply out = call.TakeReply();
  std::string error;
  content::WebContents* contents = ardia::ValidTabForInterceptor(call.args(), &error);
  if (!contents) return out.Error(error);
  std::optional<int> id = call.args().FindInt("id");
  if (!id || *id <= 0) return out.Error("id must be a positive integer");
  auto result = ardia::AnswerTabDialog(contents, *id, call.Bool("accept", false),
                                       call.String("promptText"));
  result.has_value() ? out.Send(std::move(*result)) : out.Error(result.error());
}
