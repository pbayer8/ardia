#include "ardia/win/profile_ops.h"

#include <windows.h>

#include <optional>
#include <string>
#include <utility>

#include "ardia/win/profile_op_policy.h"
#include "ardia/win/profiles.h"
#include "base/base_paths.h"
#include "base/files/file_path.h"
#include "base/files/file_util.h"
#include "base/functional/bind.h"
#include "base/json/json_reader.h"
#include "base/path_service.h"
#include "base/task/thread_pool.h"
#include "base/strings/utf_string_conversions.h"
#include "base/win/scoped_handle.h"
#include "chrome/browser/extensions/component_loader.h"
#include "chrome/browser/profiles/profile.h"
#include "components/crx_file/id_util.h"
#include "extensions/browser/extension_registry.h"
#include "extensions/common/extension.h"
#include "extensions/common/mojom/manifest.mojom-shared.h"

namespace ardia_win {

namespace {

std::string Text(const base::DictValue& args, std::string_view key) {
  const std::string* value = args.FindString(key);
  return value ? *value : std::string();
}

std::optional<std::wstring> FinalPath(const base::FilePath& path) {
  base::win::ScopedHandle handle(::CreateFileW(
      path.value().c_str(), FILE_READ_ATTRIBUTES,
      FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
      OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, nullptr));
  if (!handle.is_valid()) {
    return std::nullopt;
  }
  std::wstring buffer(MAX_PATH, L'\0');
  for (int attempt = 0; attempt < 2; ++attempt) {
    const DWORD length = ::GetFinalPathNameByHandleW(
        handle.get(), buffer.data(), static_cast<DWORD>(buffer.size()),
        FILE_NAME_NORMALIZED | VOLUME_NAME_DOS);
    if (length == 0) {
      return std::nullopt;
    }
    if (length < buffer.size()) {
      buffer.resize(length);
      return profile_op::WithoutLongPrefix(buffer);
    }
    buffer.assign(length + 1, L'\0');
  }
  return std::nullopt;
}

std::optional<std::wstring> BundledExtensionsFolder() {
  base::FilePath launcher;
  if (!base::PathService::Get(base::FILE_EXE, &launcher)) {
    return std::nullopt;
  }
  return FinalPath(
      launcher.DirName().Append(L"Resources").Append(L"Extensions"));
}

bool HasUsableKey(const base::FilePath& manifest) {
  std::string text;
  if (!base::ReadFileToStringWithMaxSize(manifest, &text,
                                         profile_op::kManifestLimit)) {
    return false;
  }
  std::optional<base::DictValue> parsed = base::JSONReader::ReadDict(
      text, base::JSON_PARSE_CHROMIUM_EXTENSIONS);
  if (!parsed) {
    return false;
  }
  const std::string* key = parsed->FindString("key");
  std::string raw_key;
  if (!key || key->empty() ||
      !extensions::Extension::ParsePEMKeyBytes(*key, &raw_key) ||
      raw_key.empty()) {
    return false;
  }
  return crx_file::id_util::IdIsValid(
      crx_file::id_util::GenerateId(raw_key));
}

std::optional<base::FilePath> BundledExtension(std::string requested) {
  const base::FilePath path(base::UTF8ToWide(requested));
  if (!path.IsAbsolute() || path.ReferencesParent()) {
    return std::nullopt;
  }
  const std::optional<std::wstring> folder = BundledExtensionsFolder();
  const std::optional<std::wstring> root = FinalPath(path);
  if (!folder || !root || !profile_op::InsideFolder(*folder, *root) ||
      !base::DirectoryExists(base::FilePath(*root))) {
    return std::nullopt;
  }
  const base::FilePath manifest =
      base::FilePath(*root).Append(profile_op::kManifestName);
  const std::optional<std::wstring> final_manifest = FinalPath(manifest);
  if (!final_manifest || !profile_op::IsManifestOf(*root, *final_manifest) ||
      !HasUsableKey(base::FilePath(*final_manifest))) {
    return std::nullopt;
  }
  return base::FilePath(*root);
}

void LoadComponentExtension(base::FilePath root,
                            Reply reply,
                            Profile* profile) {
  if (!profile || profile->IsOffTheRecord()) {
    std::move(reply).Run(Error("the profile did not load"));
    return;
  }
  for (const auto& extension :
       extensions::ExtensionRegistry::Get(profile)->enabled_extensions()) {
    if (extension->location() ==
            extensions::mojom::ManifestLocation::kComponent &&
        base::FilePath::CompareEqualIgnoreCase(extension->path().value(),
                                               root.value())) {
      std::move(reply).Run(base::DictValue().Set("id", extension->id()));
      return;
    }
  }
  extensions::ComponentLoader* loader =
      extensions::ComponentLoader::Get(profile);
  const std::string id = loader ? loader->AddOrReplace(root) : std::string();
  if (id.empty()) {
    std::move(reply).Run(Error("the extension did not load"));
    return;
  }
  std::move(reply).Run(base::DictValue().Set("id", id));
}

void LoadIntoProfile(std::string profile,
                     Reply reply,
                     std::optional<base::FilePath> root) {
  if (!root) {
    std::move(reply).Run(Error("not a bundled extension"));
    return;
  }
  WithProfile(profile, base::BindOnce(&LoadComponentExtension,
                                      std::move(*root), std::move(reply)));
}

}

void RunProfileOp(base::DictValue args, Reply reply) {
  const std::string op = Text(args, "op");
  if (op != "loadComponentExtension") {
    std::move(reply).Run(Error("unsupported"));
    return;
  }
  base::ThreadPool::PostTaskAndReplyWithResult(
      FROM_HERE, {base::MayBlock(), base::TaskPriority::USER_VISIBLE},
      base::BindOnce(&BundledExtension, Text(args, "path")),
      base::BindOnce(&LoadIntoProfile, Text(args, "profile"),
                     std::move(reply)));
}

}
