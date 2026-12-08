import os
from pathlib import Path
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / 'src'
REPO = ROOT.parents[1]
LINUX = SOURCE / 'ardia/linux'
HOST = LINUX / 'ac_linux_app_host.cc'


def between(text, start, end):
    return text[text.index(start):text.index(end, text.index(start))]


class ComponentExtensionTests(unittest.TestCase):
    def test_the_path_policy_keeps_loads_inside_the_launchers_extensions_folder(self):
        with tempfile.TemporaryDirectory(prefix='ardia-component-extension-') as directory:
            binary = Path(directory) / 'component-extension-policy'
            subprocess.run([os.environ.get('CXX', 'c++'), '-std=c++20', '-Wall', '-Wextra', '-Werror', '-g',
                            '-fsanitize=address,undefined', '-fno-omit-frame-pointer', '-I', str(SOURCE),
                            str(ROOT / 'tests/component_extension_policy_test.cc'), '-o', str(binary)],
                           check=True, text=True, timeout=180)
            result = subprocess.run([str(binary)], text=True, timeout=60, capture_output=True,
                                    env={**os.environ, 'UBSAN_OPTIONS': 'halt_on_error=1'})
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(result.stdout, 'ok\n')

    def test_the_host_checks_the_folder_off_the_ui_thread_and_never_loads_into_a_private_profile(self):
        host = HOST.read_text()
        dispatch = between(host, 'void DispatchProfileOp(', 'void LoadIntoProfile(')
        self.assertIn('op == "loadComponentExtension"', dispatch)
        self.assertIn('base::ThreadPool::PostTaskAndReplyWithResult(', dispatch)
        self.assertIn('base::MayBlock()', dispatch)
        self.assertIn('&BundledComponentExtension', dispatch)
        bundled = between(host, 'std::optional<CheckedComponentExtension> BundledComponentExtension(', 'class LinuxAppHost;')
        for check in ('path.ReferencesParent()', 'policy::InsideFolder(folder->value(), root->value())',
                      'policy::IsManifestOf(root->value(), manifest_path->value())',
                      'ManifestWithUsableKey(*manifest_path)',
                      'CheckedComponentExtension{std::move(*root), std::move(*manifest)}'):
            self.assertIn(check, bundled)
        canonical = between(host, 'std::optional<base::FilePath> CanonicalPath(', 'std::optional<base::FilePath> BundledExtensionsFolder(')
        self.assertIn('base::MakeAbsoluteFilePath(path)', canonical)
        key = between(host, 'std::optional<base::DictValue> ManifestWithUsableKey(', 'struct CheckedComponentExtension {')
        for check in ('component_extension::kManifestLimit', 'ParsePEMKeyBytes', 'crx_file::id_util::IdIsValid'):
            self.assertIn(check, key)
        load = between(host, 'void LoadComponentExtension(', 'void CreateHiddenParent(')
        refusal = 'if (!profile || profile->IsOffTheRecord() || profile->ShutdownStarted()) {'
        added = 'loader->AddOrReplace(std::move(checked.manifest), checked.root)'
        self.assertIn(refusal, load)
        self.assertIn(added, load)
        self.assertLess(load.index(refusal), load.index('ExtensionRegistry::Get(profile)'))
        self.assertLess(load.index(refusal), load.index(added))
        for blocking in ('base::ReadFile', 'base::PathExists', 'base::DirectoryExists', 'MakeAbsoluteFilePath',
                         'CanonicalPath(', 'ManifestWithUsableKey(', 'AddOrReplace(checked.root)'):
            self.assertNotIn(blocking, load)
        self.assertLess(load.index('extensions_ready.Post('), load.index('void AddCheckedComponent('))
        add = between(host, 'void AddCheckedComponent(', 'void CreateHiddenParent(')
        self.assertIn('if (!profile || profile->ShutdownStarted()) {', add)
        validated = 'extensions::Extension::Create(\n            checked.root, extensions::mojom::ManifestLocation::kComponent,'
        self.assertIn(validated, add)
        self.assertLess(add.index(validated), add.index(added))
        confirmed = 'if (id != candidate->id() || !enabled || enabled->path() != checked.root) {'
        self.assertIn('registry->enabled_extensions().GetByID(id)', add)
        self.assertIn(confirmed, add)
        self.assertLess(add.index(added), add.index(confirmed))
        self.assertLess(add.index(confirmed), add.index('loader->Remove(id);'))
        self.assertLess(add.index('loader->Remove(id);'), add.index('reply.SendError("the extension did not load");'))
        self.assertIn('"//components/crx_file"', (LINUX / 'BUILD.gn').read_text())

    def test_the_component_loader_takes_the_manifest_the_host_checked(self):
        patch = (REPO / 'engine/patches/chromium-component-loader-parsed-manifest.patch').read_text()
        self.assertIn('+  ExtensionId AddOrReplace(base::DictValue manifest,', patch)
        self.assertIn('+  Remove(GenerateId(manifest));', patch)
        self.assertIn('+  return Add(std::move(manifest), root_directory, true);', patch)
        added = [line for line in patch.splitlines() if line.startswith('+') and not line.startswith('+++')]
        self.assertFalse([line for line in added if 'File' in line.replace('FilePath', '') or 'Read' in line])
        series = (REPO / 'engine/patches/series').read_text().splitlines()
        self.assertIn('chromium chromium-component-loader-parsed-manifest.patch linux', series)
        self.assertLess(series.index('chromium chromium-helium-ublock-off.patch'),
                        series.index('chromium chromium-component-loader-parsed-manifest.patch linux'))

    def test_a_hidden_parent_is_a_host_handle_that_tab_create_accepts_and_window_op_releases(self):
        host = HOST.read_text()
        create = between(host, 'void CreateHiddenParent(', 'void DispatchWindowOp(')
        self.assertIn('hidden_parents_.Mint()', create)
        self.assertIn('attached_windows_.Attach(*parent)', create)
        self.assertIn('FormatDecimalUint64(*parent)', create)
        self.assertIn('if (verb == "window.hidden") {', host)
        window_op = between(host, 'void DispatchWindowOp(', 'void DispatchHostCall(')
        self.assertIn('DetachWindow(window_handle)', window_op)
        self.assertLess(window_op.index('CloseHiddenParentPages(window_handle);'),
                        window_op.index('DetachWindow(window_handle);'))
        close_pages = between(host, 'void CloseHiddenParentPages(', 'void ReleaseProfile(')
        self.assertIn('linux_app::PagesOfHiddenParent(hosted_, parent)', close_pages)
        self.assertIn('ForceCloseBrowser(', close_pages)
        force = between(host, 'void ForceCloseBrowser(', 'void CloseHiddenParentPages(')
        self.assertIn('hosted_.erase(hosted);', force)
        self.assertIn('tabs_.erase(tab);', force)
        self.assertLess(force.index('set_force_skip_warning_user_on_close(\n        true);'),
                        force.index('browser->GetWindow()->Close();'))
        self.assertIn('linux_app::IsHiddenParent(window_handle)', window_op)
        tab_create = between(host, 'void CreateTab(', 'void FinishCreateTab(')
        self.assertIn('attached_windows_.Contains(parent)', tab_create)


if __name__ == '__main__':
    unittest.main()
