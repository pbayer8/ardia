#include "chrome/browser/ardia/ac_engine.h"

#include <memory>
#include <optional>
#include <string>
#include <utility>
#include <vector>

#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/functional/callback_helpers.h"
#include "base/location.h"
#include "base/memory/ref_counted.h"
#include "base/memory/scoped_refptr.h"
#include "base/memory/weak_ptr.h"
#include "base/strings/utf_string_conversions.h"
#include "base/task/sequenced_task_runner.h"
#include "base/values.h"
#include "base/version.h"
#include "chrome/browser/ardia/ac_scripts_policy.h"
#include "chrome/browser/profiles/profile.h"
#include "components/crx_file/id_util.h"
#include "extensions/browser/api/declarative_net_request/install_index_helper.h"
#include "extensions/browser/extension_file_task_runner.h"
#include "extensions/browser/extension_management_client.h"
#include "extensions/browser/extension_prefs.h"
#include "extensions/browser/extension_registrar.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/browser/extensions_browser_client.h"
#include "extensions/browser/install_flag.h"
#include "extensions/browser/permissions/permissions_updater.h"
#include "extensions/browser/policy_check.h"
#include "extensions/browser/preload_check.h"
#include "extensions/browser/preload_check_group.h"
#include "extensions/browser/requirements_checker.h"
#include "extensions/browser/ruleset_parse_result.h"
#include "extensions/common/extension.h"
#include "extensions/common/extension_l10n_util.h"
#include "extensions/common/file_util.h"
#include "extensions/common/manifest.h"
#include "extensions/common/manifest_constants.h"
#include "extensions/common/manifest_handlers/shared_module_info.h"
#include "extensions/common/mojom/manifest.mojom-shared.h"

extern bool (*g_ardia_unpacked_path_allowed)(const base::FilePath& requested,
                                             const base::FilePath& resolved,
                                             std::u16string* error);

namespace ardia {
namespace {

using extensions::Extension;
using extensions::ExtensionRegistry;

const Extension* Find(Profile* profile, const std::string& id) {
  return ExtensionRegistry::Get(profile)->GetExtensionById(
      id, ExtensionRegistry::EVERYTHING);
}

std::string ReloadIdProblem(const base::FilePath& load_path,
                            const std::string& expected_id) {
  std::string error;
  std::optional<base::DictValue> manifest =
      extensions::file_util::LoadManifest(load_path, &error);
  if (!manifest) {
    return error.empty() ? std::string("The extension's manifest can't be read")
                         : error;
  }
  std::string loads_as;
  if (const base::Value* key =
          manifest->Find(extensions::manifest_keys::kPublicKey)) {
    std::string key_bytes;
    if (!key->is_string() ||
        !Extension::ParsePEMKeyBytes(key->GetString(), &key_bytes)) {
      return "The extension's manifest key isn't valid";
    }
    loads_as = crx_file::id_util::GenerateId(key_bytes);
  } else {
    const base::FilePath absolute = base::MakeAbsoluteFilePath(load_path);
    loads_as = crx_file::id_util::GenerateIdForPath(
        absolute.empty() ? load_path : absolute);
  }
  if (loads_as != expected_id) {
    return "The extension would reload under another id";
  }
  return std::string();
}

constexpr char kMovedFolder[] =
    "The extension no longer loads from the expected folder";

struct ParsedReload {
  scoped_refptr<Extension> extension;
  base::DictValue ruleset_install_prefs;
  base::FilePath expected_path;
  std::string error;
};

ParsedReload ParseForReload(const base::FilePath& load_path,
                            const base::FilePath& requested_path,
                            const std::string& expected_id,
                            int flags) {
  ParsedReload parsed;
  const base::FilePath resolved = base::MakeAbsoluteFilePath(load_path);
  if (resolved.empty() || resolved != load_path) {
    parsed.error = "The extension would reload from another folder";
    return parsed;
  }
  if (!requested_path.empty()) {
    parsed.expected_path = base::MakeAbsoluteFilePath(requested_path);
    if (parsed.expected_path.empty() || parsed.expected_path != load_path) {
      parsed.error = kMovedFolder;
      return parsed;
    }
  }
  if (std::u16string refusal;
      g_ardia_unpacked_path_allowed &&
      !g_ardia_unpacked_path_allowed(load_path, resolved, &refusal)) {
    parsed.error = base::UTF16ToUTF8(refusal);
    return parsed;
  }
  parsed.error = ReloadIdProblem(load_path, expected_id);
  if (!parsed.error.empty()) {
    return parsed;
  }
  extensions::file_util::MaybeCleanupMetadataFolder(load_path);
  std::u16string error;
  if (!extensions::file_util::CheckForIllegalFilenames(load_path, &error)) {
    parsed.error = base::UTF16ToUTF8(error);
    return parsed;
  }
  scoped_refptr<Extension> extension = extensions::file_util::LoadExtension(
      load_path, extensions::mojom::ManifestLocation::kUnpacked, flags, &error);
  if (!extension) {
    parsed.error = error.empty() ? std::string("The extension didn't reload")
                                 : base::UTF16ToUTF8(error);
    return parsed;
  }
  if (extension->id() != expected_id) {
    parsed.error = "The extension would reload under another id";
    return parsed;
  }
  if (extension->path() != load_path) {
    parsed.error = "The extension would reload from another folder";
    return parsed;
  }
  if (!extension_l10n_util::ValidateExtensionLocales(
          load_path, *extension->manifest()->value(), &error)) {
    parsed.error = base::UTF16ToUTF8(error);
    return parsed;
  }
  extensions::RulesetParseResult rules = extensions::declarative_net_request::
      InstallIndexHelper::IndexAndPersistRulesOnInstall(*extension);
  if (rules.error) {
    parsed.error = *rules.error;
    return parsed;
  }
  if (!rules.warnings.empty()) {
    extension->AddInstallWarnings(std::move(rules.warnings));
  }
  parsed.ruleset_install_prefs = std::move(rules.ruleset_install_prefs);
  parsed.extension = std::move(extension);
  return parsed;
}

std::string ImportProblem(Profile* profile, const Extension* extension) {
  using extensions::SharedModuleInfo;
  if (!SharedModuleInfo::ImportsModules(extension)) {
    return std::string();
  }
  ExtensionRegistry* registry = ExtensionRegistry::Get(profile);
  const std::vector<SharedModuleInfo::ImportInfo>& imports =
      SharedModuleInfo::GetImports(extension);
  for (const SharedModuleInfo::ImportInfo& import : imports) {
    const base::Version version_required(import.minimum_version);
    const Extension* imported_module = registry->GetExtensionById(
        import.extension_id, ExtensionRegistry::EVERYTHING);
    if (!imported_module) {
      return "'import' extension is not installed.";
    }
    if (!SharedModuleInfo::IsSharedModule(imported_module)) {
      return "'import' is not a shared module.";
    }
    if (version_required.IsValid() &&
        imported_module->version().CompareTo(version_required) < 0) {
      return "'import' version requested is newer than what is installed.";
    }
  }
  return std::string();
}

int ReloadFlags(Profile* profile, const std::string& id) {
  bool allow_file_access = extensions::Manifest::ShouldAlwaysAllowFileAccess(
      extensions::mojom::ManifestLocation::kUnpacked);
  const extensions::ExtensionPrefs* prefs =
      extensions::ExtensionPrefs::Get(profile);
  if (prefs->HasAllowFileAccessSetting(id)) {
    allow_file_access = prefs->AllowFileAccess(id);
  }
  int flags = Extension::FOLLOW_SYMLINKS_ANYWHERE;
  if (allow_file_access) {
    flags |= Extension::ALLOW_FILE_ACCESS;
  }
  return flags;
}

class ReloadInstall : public base::RefCounted<ReloadInstall> {
 public:
  ReloadInstall(base::WeakPtr<Profile> profile,
                scoped_refptr<const Extension> previous,
                ParsedReload parsed,
                base::ScopedClosureRunner scripts_install,
                Reply reply)
      : profile_(std::move(profile)),
        previous_(std::move(previous)),
        parsed_(std::move(parsed.extension)),
        ruleset_install_prefs_(std::move(parsed.ruleset_install_prefs)),
        expected_path_(std::move(parsed.expected_path)),
        scripts_install_(std::move(scripts_install)),
        reply_(std::move(reply)) {}

  ReloadInstall(const ReloadInstall&) = delete;
  ReloadInstall& operator=(const ReloadInstall&) = delete;

  void Start() {
    if (!profile_) {
      return Finish("The profile closed");
    }
    if (const std::string problem = ImportProblem(profile_.get(), parsed_.get());
        !problem.empty()) {
      return Finish(problem);
    }
    policy_check_ =
        std::make_unique<extensions::PolicyCheck>(profile_.get(), parsed_);
    requirements_check_ =
        std::make_unique<extensions::RequirementsChecker>(parsed_);
    check_group_ = std::make_unique<extensions::PreloadCheckGroup>();
    check_group_->set_stop_on_first_error(true);
    check_group_->AddCheck(policy_check_.get());
    check_group_->AddCheck(requirements_check_.get());
    check_group_->Start(
        base::BindOnce(&ReloadInstall::Checked, base::WrapRefCounted(this)));
  }

 private:
  friend class base::RefCounted<ReloadInstall>;
  ~ReloadInstall() = default;

  void Checked(const extensions::PreloadCheck::Errors& errors) {
    if (!profile_) {
      return Finish("The profile closed");
    }
    if (!errors.empty()) {
      const bool by_policy =
          errors.contains(extensions::PreloadCheck::Error::kDisallowedByPolicy);
      const std::u16string message =
          by_policy ? policy_check_->GetErrorMessage()
                    : requirements_check_->GetErrorMessage();
      return Finish(message.empty() ? std::string("The extension can't load")
                                    : base::UTF16ToUTF8(message));
    }
    ExtensionRegistry* registry = ExtensionRegistry::Get(profile_.get());
    const std::string id = parsed_->id();
    if (registry->GetInstalledExtension(id) != previous_.get()) {
      return Finish("The extension changed while it was checked");
    }
    if (!expected_path_.empty() && (previous_->path() != expected_path_ ||
                                    parsed_->path() != expected_path_)) {
      return Finish(kMovedFolder);
    }
    if (const std::string problem = ImportProblem(profile_.get(), parsed_.get());
        !problem.empty()) {
      return Finish(problem);
    }
    extensions::PermissionsUpdater permissions(profile_.get());
    permissions.InitializePermissions(parsed_.get());
    permissions.GrantActivePermissions(parsed_.get());
    extensions::ExtensionRegistrar::Get(profile_.get())
        ->OnExtensionInstalled(parsed_.get(), syncer::StringOrdinal(),
                               extensions::kInstallFlagInstallImmediately,
                               std::move(ruleset_install_prefs_));
    const Extension* installed = registry->GetInstalledExtension(id);
    if (!installed || installed != parsed_.get() ||
        installed == previous_.get() || installed->id() != previous_->id() ||
        installed->path() != previous_->path()) {
      return Finish("The reloaded extension isn't installed");
    }
    Finish(std::string());
  }

  void Finish(const std::string& problem) {
    scripts_install_.RunAndReset();
    if (!problem.empty()) {
      return reply_.Error(problem);
    }
    reply_.Send(base::DictValue().Set("id", parsed_->id()));
  }

  base::WeakPtr<Profile> profile_;
  scoped_refptr<const Extension> previous_;
  scoped_refptr<Extension> parsed_;
  base::DictValue ruleset_install_prefs_;
  base::FilePath expected_path_;
  base::ScopedClosureRunner scripts_install_;
  Reply reply_;
  std::unique_ptr<extensions::PolicyCheck> policy_check_;
  std::unique_ptr<extensions::RequirementsChecker> requirements_check_;
  std::unique_ptr<extensions::PreloadCheckGroup> check_group_;
};

void ReloadParsed(base::WeakPtr<Profile> profile,
                  scoped_refptr<const Extension> previous,
                  Reply reply,
                  ParsedReload parsed) {
  if (!parsed.error.empty()) {
    return reply.Error(parsed.error);
  }
  if (!profile) {
    return reply.Error("The profile closed");
  }
  if (Find(profile.get(), previous->id()) != previous.get()) {
    return reply.Error("The extension changed while it was checked");
  }
  if (!parsed.expected_path.empty() &&
      previous->path() != parsed.expected_path) {
    return reply.Error(kMovedFolder);
  }
  if (extensions::ExtensionsBrowserClient::Get()
          ->GetExtensionManagementClient(profile.get())
          ->BlocklistedByDefault()) {
    return reply.Error("Unpacked extensions are blocked by policy");
  }
  base::ScopedClosureRunner scripts_install;
  if (NamesScriptsFolder(previous->path())) {
    scripts_install = BeginScriptsInstall();
  }
  base::MakeRefCounted<ReloadInstall>(std::move(profile), std::move(previous),
                                      std::move(parsed),
                                      std::move(scripts_install),
                                      std::move(reply))
      ->Start();
}

}
}

using ardia::Reply;

AC_PROFILE_CALL(ac_extensions_reload) {
  Profile* profile = call.profile();
  const std::string id = call.String("id");
  const base::FilePath requested_path =
      ardia::PathFromUTF8(call.String("path"));
  const extensions::Extension* extension = ardia::Find(profile, id);
  if (!extension) {
    return call.TakeReply().Error("No such extension");
  }
  const bool unpacked =
      extensions::Manifest::IsUnpackedLocation(extension->location());
  if (!requested_path.empty() && (!unpacked || !requested_path.IsAbsolute())) {
    return call.TakeReply().Error(ardia::kMovedFolder);
  }
  if (!unpacked) {
    extensions::ExtensionRegistrar::Get(profile)
        ->ReloadExtensionWithQuietFailure(id);
    return call.TakeReply().Ok();
  }
  scoped_refptr<const extensions::Extension> previous(extension);
  extensions::GetExtensionFileTaskRunner()->PostTaskAndReplyWithResult(
      FROM_HERE,
      base::BindOnce(&ardia::ParseForReload, extension->path(),
                     requested_path, id, ardia::ReloadFlags(profile, id)),
      base::BindOnce(&ardia::ReloadParsed, profile->GetWeakPtr(),
                     std::move(previous), call.TakeReply()));
}
