import pathlib
import re
import unittest


ROOT = pathlib.Path(__file__).resolve().parent.parent
SOURCE = (ROOT / "ac_extensions_reload.cc").read_text()


def body(signature):
    start = SOURCE.index(signature)
    opened = SOURCE.index("{", start)
    depth = 0
    for index in range(opened, len(SOURCE)):
        depth += {"{": 1, "}": -1}.get(SOURCE[index], 0)
        if depth == 0:
            return SOURCE[opened : index + 1]
    raise AssertionError(f"{signature} never closes")


class ExtensionsReloadTests(unittest.TestCase):
    def test_the_reload_parses_on_the_extension_file_runner_before_anything_registers(self):
        call = body("AC_PROFILE_CALL(ac_extensions_reload)")
        self.assertNotIn("UnpackedInstaller", SOURCE)
        self.assertIn("extensions::GetExtensionFileTaskRunner()->PostTaskAndReplyWithResult", call)
        self.assertIn("scoped_refptr<const extensions::Extension> previous(extension)", call)
        self.assertLess(call.index("&ardia::ParseForReload"), call.index("&ardia::ReloadParsed"))

    def test_the_id_check_matches_how_chromium_derives_unpacked_ids(self):
        check = body("std::string ReloadIdProblem(")
        self.assertIn("extensions::file_util::LoadManifest", check)
        self.assertIn("manifest_keys::kPublicKey", check)
        self.assertIn("Extension::ParsePEMKeyBytes", check)
        self.assertIn("crx_file::id_util::GenerateId(", check)
        self.assertLess(
            check.index("base::MakeAbsoluteFilePath"),
            check.index("crx_file::id_util::GenerateIdForPath"),
        )

    def test_the_parsed_extension_is_checked_before_chromium_sees_it(self):
        parse = body("ParsedReload ParseForReload(")
        hook = parse.index("g_ardia_unpacked_path_allowed(load_path, resolved")
        self.assertLess(parse.index("resolved != load_path"), hook)
        self.assertLess(hook, parse.index("ReloadIdProblem(load_path, expected_id)"))
        loaded = parse.index("file_util::LoadExtension(")
        self.assertLess(parse.index("CheckForIllegalFilenames"), loaded)
        self.assertLess(loaded, parse.index("extension->id() != expected_id"))
        self.assertLess(loaded, parse.index("extension->path() != load_path"))
        self.assertLess(
            parse.index("extension->id() != expected_id"),
            parse.index("IndexAndPersistRulesOnInstall"),
        )
        self.assertIn("ValidateExtensionLocales", parse)

    def test_registration_needs_the_unchanged_prior_object_and_proves_the_replacement(self):
        parsed = body("void ReloadParsed(")
        self.assertIn("Find(profile.get(), previous->id()) != previous.get()", parsed)
        self.assertIn("BlocklistedByDefault()", parsed)
        self.assertLess(parsed.index("BeginScriptsInstall"), parsed.index("->Start()"))
        checked = body("void Checked(")
        registered = checked.index("OnExtensionInstalled(parsed_.get()")
        self.assertLess(checked.index("!errors.empty()"), registered)
        self.assertLess(
            checked.index("registry->GetInstalledExtension(id) != previous_.get()"),
            registered,
        )
        self.assertLess(checked.index("GrantActivePermissions"), registered)
        proof = checked[registered:]
        self.assertIn("installed != parsed_.get()", proof)
        self.assertIn("installed == previous_.get()", proof)
        self.assertRegex(proof, re.compile(r"installed->id\(\) != previous_->id\(\)"))
        self.assertRegex(proof, re.compile(r"installed->path\(\) != previous_->path\(\)"))
        start = body("void Start(")
        self.assertIn("extensions::PolicyCheck", start)
        self.assertIn("extensions::RequirementsChecker", start)
        self.assertIn("set_stop_on_first_error(true)", start)
        finish = body("void Finish(")
        self.assertLess(finish.index("scripts_install_.RunAndReset()"), finish.index("reply_.Send"))

    def test_shared_module_imports_are_checked_like_unpacked_installer_before_registration(self):
        imports = body("std::string ImportProblem(")
        self.assertIn("SharedModuleInfo::ImportsModules(extension)", imports)
        self.assertIn("SharedModuleInfo::GetImports(extension)", imports)
        self.assertIn("ExtensionRegistry::EVERYTHING", imports)
        missing = imports.index("if (!imported_module)")
        shared = imports.index("!SharedModuleInfo::IsSharedModule(imported_module)")
        version = imports.index("imported_module->version().CompareTo(version_required) < 0")
        self.assertLess(missing, shared)
        self.assertLess(shared, version)
        self.assertIn("version_required.IsValid()", imports)
        self.assertIn("'import' extension is not installed.", imports)
        self.assertIn("'import' is not a shared module.", imports)
        self.assertIn("'import' version requested is newer than what is installed.", imports)
        start = body("void Start(")
        self.assertLess(start.index("ImportProblem(profile_.get(), parsed_.get())"), start.index("check_group_->Start("))
        checked = body("void Checked(")
        self.assertLess(
            checked.index("ImportProblem(profile_.get(), parsed_.get())"),
            checked.index("OnExtensionInstalled(parsed_.get()"),
        )

    def test_an_expected_folder_is_checked_before_the_reload_starts_and_before_registration(self):
        call = body("AC_PROFILE_CALL(ac_extensions_reload)")
        self.assertIn('call.String("path")', call)
        refused = call.index("Error(ardia::kMovedFolder)")
        self.assertLess(call.index("requested_path.IsAbsolute()"), refused)
        self.assertLess(refused, call.index("ReloadExtensionWithQuietFailure"))
        self.assertLess(refused, call.index("PostTaskAndReplyWithResult"))
        self.assertIn("requested_path, id", call)
        parse = body("ParsedReload ParseForReload(")
        canonical = parse.index("base::MakeAbsoluteFilePath(requested_path)")
        self.assertLess(canonical, parse.index("parsed.expected_path != load_path"))
        self.assertLess(parse.index("parsed.expected_path != load_path"), parse.index("ReloadIdProblem("))
        self.assertLess(parse.index("parsed.expected_path != load_path"), parse.index("file_util::LoadExtension("))
        parsed = body("void ReloadParsed(")
        self.assertLess(parsed.index("previous->path() != parsed.expected_path"), parsed.index("->Start()"))
        checked = body("void Checked(")
        guard = checked.index("previous_->path() != expected_path_")
        self.assertLess(guard, checked.index("OnExtensionInstalled(parsed_.get()"))
        self.assertLess(checked.index("parsed_->path() != expected_path_"), checked.index("OnExtensionInstalled(parsed_.get()"))


if __name__ == "__main__":
    unittest.main()
