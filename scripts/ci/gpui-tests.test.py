import contextlib
import importlib.util
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("gpui_tests", Path(__file__).with_name("gpui-tests.py"))
gpui = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gpui)


class CoverageTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.reports = Path(temporary.name)

    def write(self, name, expected, passed, ignored=(), doctests=0):
        path = self.reports / f"{name}.json"
        path.write_text(json.dumps({
            "expected": sorted(expected),
            "passed": sorted(passed),
            "ignored": sorted(ignored),
            "doctests": doctests,
            "ignored_doctests": 0,
        }))
        return path

    def test_linux_plus_macos_covers_full_macos_inventory(self):
        portable = "ardia-state/ardia_state/store::save"
        mac_only = "ardia-engine/auto_pip_hold/native_hold"
        harness = "ardia-ui/shots/@harness"
        macos = self.write("macos", [portable, mac_only, harness], [mac_only, harness])
        linux = self.write("linux", [portable], [portable], doctests=2)
        with contextlib.redirect_stdout(io.StringIO()) as output:
            gpui.verify(macos, linux)
        self.assertIn("Coverage: 3/3 passed", output.getvalue())
        self.assertIn("offloaded to Linux: 1/3", output.getvalue())

    def test_uncovered_macos_test_fails_verification(self):
        portable = "ardia-state/ardia_state/store::save"
        missed = "ardia-app/ardia_app/webkit::hidden_case"
        macos = self.write("macos", [portable, missed], [])
        linux = self.write("linux", [portable], [portable])
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(ValueError, "uncovered test.*webkit::hidden_case"):
                gpui.verify(macos, linux)

    def test_macos_only_run_verifies_without_linux(self):
        test_a = "ardia-app/ardia_app/webkit::case"
        macos = self.write("macos", [test_a], [test_a])
        with contextlib.redirect_stdout(io.StringIO()) as output:
            gpui.verify(macos, None)
        self.assertIn("Coverage: 1/1 passed", output.getvalue())

    def test_missing_explicit_linux_report_fails(self):
        test_a = "ardia-app/ardia_app/webkit::case"
        macos = self.write("macos", [test_a], [test_a])
        with self.assertRaises(FileNotFoundError):
            gpui.verify(macos, self.reports / "missing.json")


class DiscoveryTest(unittest.TestCase):
    def test_discovers_macos_modules_and_direct_tests(self):
        ui_selectors = gpui.discover_macos_selectors("ardia-ui")
        self.assertTrue(gpui.is_macos_selected(
            ui_selectors, "ardia_ui", "tests::shortcut_rebinds::cmd_d_duplicates_once_bookmark_lets_it_go",
        ))
        self.assertTrue(gpui.is_macos_selected(
            ui_selectors, "ardia_ui", "primitives::web_image::platform::tests::a_null_from_image_io_is_never_released",
        ))
        self.assertTrue(gpui.is_macos_selected(
            ui_selectors, "ardia_ui", "tests::a11y_coverage::old_labels_in_peek",
        ))
        self.assertFalse(gpui.is_macos_selected(
            ui_selectors, "ardia_ui", "tests::strip_reveal::opening_a_wide_group_reveals_the_selected_member_not_the_group_start",
        ))

    def test_discovers_engine_and_app_macos_targets(self):
        engine_selectors = gpui.discover_macos_selectors("ardia-engine")
        self.assertTrue(gpui.is_macos_selected(
            engine_selectors, "ardia_engine", "macos::hosted::tests::hooks_install_only_on_the_main_thread",
        ))
        self.assertFalse(gpui.is_macos_selected(
            engine_selectors, "ardia_engine", "loader::tests::desktop_candidates_sit_next_to_the_executable",
        ))
        self.assertTrue(gpui.is_macos_selected(
            engine_selectors, "pip_zoom", "pip_magnification_keeps_one_session_and_respects_the_video_bounds",
        ))
        app_selectors = gpui.discover_macos_selectors("ardia-app")
        self.assertTrue(gpui.is_macos_selected(
            app_selectors, "macos_integration", "private_pasteboard::concealed_type",
        ))
        self.assertTrue(gpui.is_macos_selected(
            app_selectors, "integration", "control_areas::a_webkit_upload_arm_answers_only_its_own_tabs_file_chooser",
        ))
        self.assertTrue(gpui.is_macos_selected(
            app_selectors, "ardia_app",
            "import_run::cases::arc_on_duckduckgo_makes_it_the_search_engine_unless_one_was_chosen",
        ))
        self.assertFalse(gpui.is_macos_selected(
            app_selectors, "ardia_app", "race_lab::wakes::wakes_once",
        ))

    def test_expected_macos_harnesses_cover_every_workspace_custom_harness(self):
        crates = sorted(path.name for path in (gpui.REPO / "crates").iterdir() if (path / "Cargo.toml").exists())
        harnesses = gpui.expected_macos_harnesses(crates, run_visual=True, run_attached=True)
        self.assertIn(("ardia-engine", "appkit_main_thread"), harnesses)
        self.assertIn(("ardia-engine", "framework_load"), harnesses)
        self.assertIn(("ardia-app", "webkit_native"), harnesses)
        self.assertIn(("ardia-ui", "shots"), harnesses)
        self.assertIn(("gpui_platform", "attached_macos"), harnesses)
        self.assertNotIn(("ardia-app", "refusal_dialog_attached"), harnesses)
        self.assertNotIn(("ardia-app-host", "fake_engine"), harnesses)

    def test_unclassified_custom_harness_with_toml_comments_and_single_quotes_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            crate = root / "crates" / "ardia-demo"
            crate.mkdir(parents=True)
            (crate / "Cargo.toml").write_text(
                "[package]\nname = 'ardia-demo'\n"
                "description = \"\"\"\n[[test]]\nname = \"ghost\"\nharness = false\n\"\"\"\"\n"
                "note = \"[[test]]\u2028name = 'ghost2'\u2028harness = false\"\n\n"
                "[package.metadata]\n"
                "\"quote\\U00000022mark\" = \"literal\\\\U00000022\"\n\n"
                "[[test]] # native harness\n"
                "name = \"\"\"\n"
                "syn\\\n"
                "    thetic\"\"\"\n"
                "harness = false # custom main\n\n"
                "[[ test ]]\n"
                "name = \"spaced\"\n"
                "harness = false\n\n"
                "[[\"test\"]]\n"
                "name = 'quoted'\n"
                "harness = false\n\n"
                "[['test']]\n"
                "\"name\" = \"quoted_key\"\n"
                "\"harness\" = false\n\n"
                "[[\"t\\u0065st\"]]\n"
                "\"na\\u006de\" = \"esc\\u0061ped\"\n"
                "\"harne\\u0073s\" = false\n",
                encoding="utf-8",
            )
            for use_fallback in (False, True):
                ctx = patch.object(gpui, "tomllib", None) if use_fallback else contextlib.nullcontext()
                with ctx, patch.object(gpui, "TOML_CMD", None):
                    self.assertEqual(
                        gpui.manifest_custom_harnesses("ardia-demo", root=root),
                        {"synthetic", "spaced", "quoted", "quoted_key", "escaped"},
                    )
                    with self.assertRaisesRegex(
                        ValueError, "unclassified harness=false.*escaped.*quoted.*quoted_key.*spaced.*synthetic",
                    ):
                        gpui.expected_macos_harnesses(["ardia-demo"], root=root)

    def test_tomllib_fallback_finds_python3_on_minimal_path(self):
        real_cmd = gpui.resolve_tomllib_cmd()
        with tempfile.TemporaryDirectory() as directory:
            shim = Path(directory) / "python3"
            if len(real_cmd) >= 4 and real_cmd[1] == "-I":
                shim.symlink_to(real_cmd[0])
            else:
                shim.write_text(
                    "#!/bin/sh\nexec "
                    + " ".join(json.dumps(part) for part in real_cmd[:-3])
                    + ' "$@"\n',
                    encoding="utf-8",
                )
                shim.chmod(0o755)
            with patch.object(gpui, "tomllib", None), \
                 patch.object(gpui, "TOML_CMD", None), \
                 patch.object(gpui.sys, "executable", ""), \
                 patch.dict(gpui.os.environ, {"PATH": directory}, clear=False):
                entries = gpui.parse_toml_test_entries('[[test]]\nname = "only_python3"\nharness = false\n')
                self.assertEqual(gpui.TOML_CMD[0], str(shim))
            self.assertEqual(entries, [{"name": "only_python3", "harness": False}])

    def test_tomllib_fallback_skips_stale_shebang_candidate(self):
        real_cmd = gpui.resolve_tomllib_cmd()
        with tempfile.TemporaryDirectory() as directory:
            broken = Path(directory) / "python3"
            broken.write_text("#!/nonexistent/python-removed\n", encoding="utf-8")
            broken.chmod(0o755)
            working = Path(directory) / "python3.12"
            if len(real_cmd) >= 4 and real_cmd[1] == "-I":
                working.symlink_to(real_cmd[0])
            else:
                working.write_text(
                    "#!/bin/sh\nexec "
                    + " ".join(json.dumps(part) for part in real_cmd[:-3])
                    + ' "$@"\n',
                    encoding="utf-8",
                )
                working.chmod(0o755)
            with patch.object(gpui, "tomllib", None), \
                 patch.object(gpui, "TOML_CMD", None), \
                 patch.object(gpui.sys, "executable", ""), \
                 patch.dict(gpui.os.environ, {"PATH": directory}, clear=False):
                entries = gpui.parse_toml_test_entries('[[test]]\nname = "after_stale"\nharness = false\n')
                self.assertEqual(gpui.TOML_CMD[0], str(working))
            self.assertEqual(entries, [{"name": "after_stale", "harness": False}])

    def test_nextest_config_serializes_bundle_script_on_macos(self):
        plain = gpui.nextest_config(Path("/tmp/junit.xml"))
        self.assertNotIn("serial-bundle-script", plain)
        mac = gpui.nextest_config(Path("/tmp/junit.xml"), serial_bundle_script=True)
        self.assertIn("max-threads = 1", mac)
        self.assertIn('filter = "test(bundle_script::)"', mac)
        self.assertIn('test-group = "serial-bundle-script"', mac)

    def test_unified_package_flags_include_harness_packages_and_features(self):
        linux_flags = gpui.package_flags(["ardia-app", "ardia-state"], gpui.LINUX_HARNESSES)
        self.assertIn("gpui_platform", linux_flags)
        self.assertIn("ardia-app-host", linux_flags)
        self.assertIn("ardia-state/test-hooks", linux_flags)
        self.assertIn("ardia-app/attached-harness", linux_flags)
        self.assertIn("gpui_platform/x11", linux_flags)
        win_flags = gpui.package_flags(["ardia-app"], gpui.WINDOWS_HARNESSES)
        self.assertIn("gpui_platform", win_flags)
        self.assertIn("ardia-app/attached-harness", win_flags)
        self.assertNotIn("gpui_platform/x11", win_flags)
        self.assertNotIn("ardia-state/test-hooks", win_flags)

    def test_list_nextest_filters_extra_packages_and_custom_harnesses(self):
        fake = {
            "rust-suites": {
                "ardia-app": {
                    "package-name": "ardia-app",
                    "binary-name": "ardia_app",
                    "testcases": {"a": {"ignored": False}},
                },
                "gpui_platform": {
                    "package-name": "gpui_platform",
                    "binary-name": "gpui_platform",
                    "testcases": {"b": {"ignored": False}},
                },
                "ardia-app::refusal_dialog_attached": {
                    "package-name": "ardia-app",
                    "binary-name": "refusal_dialog_attached",
                    "testcases": {"c": {"ignored": False}},
                },
            },
        }
        with patch.object(gpui, "capture", return_value=json.dumps(fake)):
            data, expected, ignored, _, allowed = gpui.list_nextest(
                ["--locked"],
                allowed_packages={"ardia-app"},
                custom_harnesses=[("ardia-app", "refusal_dialog_attached")],
            )
        self.assertEqual(expected, {"ardia-app/ardia_app/a"})
        self.assertEqual(ignored, set())
        self.assertEqual(allowed, ["ardia-app"])
        self.assertEqual(gpui.binary_filter_expr(data, allowed), "binary_id(=ardia-app)")
        flt = gpui.standard_nextest_filter(["ardia-app", "ardia-engine"])
        self.assertIn("package(=ardia-app)", flt)
        self.assertIn("package(=ardia-engine)", flt)
        self.assertIn(") - (", flt)
        self.assertIn("binary_id(=ardia-engine::framework_load)", flt)
        self.assertIn("binary_id(=ardia-app::refusal_dialog_attached)", flt)

    def test_cargo_profile_flags_optimize_ui_and_gpui_when_test_opt_is_zero(self):
        with patch.dict(gpui.os.environ, {"CARGO_PROFILE_TEST_OPT_LEVEL": "0"}, clear=False):
            flags = gpui.cargo_profile_flags()
        self.assertEqual(
            flags,
            [
                "--config", "profile.test.package.gpui.opt-level=1",
                "--config", "profile.test.package.ardia-ui.opt-level=1",
            ],
        )
        with patch.dict(gpui.os.environ, {"CARGO_PROFILE_TEST_OPT_LEVEL": "1"}, clear=False):
            self.assertEqual(gpui.cargo_profile_flags(), [])

    def test_discovers_nested_inline_mod_and_braces_in_strings(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            src = root / "crates" / "ardia-demo" / "src"
            src.mkdir(parents=True)
            (src / "foo.rs").write_text(
                '#[cfg(target_os = "macos")]\n'
                'mod top {\n'
                '    #[test]\n'
                '    fn control() {}\n'
                '}\n\n'
                'mod tests {\n'
                '    #[cfg(target_os = "macos")]\n'
                '    mod native {\n'
                '        #[test]\n'
                '        fn smoke() {}\n'
                '    }\n\n'
                '    #[test]\n'
                '    fn after_brace_literal() {\n'
                '        let fixture = "}";\n'
                '        let _ = fixture;\n'
                '        assert!(cfg!(target_os = "macos"));\n'
                '    }\n'
                '}\n',
                encoding="utf-8",
            )
            selectors = gpui.discover_macos_selectors("ardia-demo", root=root)
            self.assertTrue(gpui.is_macos_selected(selectors, "ardia_demo", "foo::top::control"))
            self.assertTrue(gpui.is_macos_selected(selectors, "ardia_demo", "foo::tests::native::smoke"))
            self.assertTrue(gpui.is_macos_selected(selectors, "ardia_demo", "foo::tests::after_brace_literal"))
            self.assertFalse(gpui.is_macos_selected(selectors, "ardia_demo", "foo::tests::portable_case"))


class CacheTimeTest(unittest.TestCase):
    def test_regular_files_restore_on_hosts_without_symlink_timestamp_support(self):
        spec = importlib.util.spec_from_file_location("gpui_cache_times", Path(__file__).with_name("gpui-cache-times.py"))
        cache = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cache)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source, target, link = (root / name for name in ("source", "target", "link"))
            source.touch()
            target.touch()
            link.symlink_to(target)
            original_target_time = target.stat().st_mtime_ns
            restored = 2_000_000_000
            entries = [(str(path), "blob") for path in (source, target, link)]
            receipt = {
                str(source): ["blob", restored],
                str(target): ["old blob", restored],
                str(link): ["blob", restored],
            }
            with patch.object(cache, "tracked_entries", return_value=entries), \
                 patch.object(cache.os, "supports_follow_symlinks", set()):
                self.assertEqual(cache.restore_times("commit", receipt), 1)
            self.assertEqual(source.stat().st_mtime_ns, restored)
            self.assertEqual(target.stat().st_mtime_ns, original_target_time)


class ScopeTest(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location("gpui_plan", Path(__file__).with_name("gpui-plan.py"))
        self.planner = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.planner)
        self.packages = {
            "crates/ardia-app": {"name": "ardia-app", "dependencies": [self.dependency("ardia-ui")]},
            "crates/ardia-ui": {"name": "ardia-ui", "dependencies": [self.dependency("ardia-state")]},
            "crates/ardia-state": {"name": "ardia-state", "dependencies": []},
        }

    def dependency(self, name):
        return {"path": str(self.planner.ROOT / "crates" / name)}

    def plan(self, *paths, full=False):
        return self.planner.plan(self.packages, paths, full)

    def test_app_only_and_macos_only(self):
        scope = self.plan("crates/ardia-app/src/webkit/pane.rs")
        self.assertEqual(scope["crates"], ["ardia-app"])
        self.assertFalse(scope["full"])
        self.assertFalse(scope["desktop"])
        self.assertFalse(scope["bundle"])
        self.assertFalse(scope["macos_visual"])
        self.assertFalse(scope["macos_attached"])

    def test_reverse_dependencies(self):
        self.assertEqual(self.plan("crates/ardia-ui/src/lib.rs")["crates"], ["ardia-app", "ardia-ui"])
        self.assertTrue(self.plan("crates/ardia-ui/src/lib.rs")["macos_visual"])
        self.assertEqual(len(self.plan("crates/ardia-state/src/lib.rs")["crates"]), 3)

    def test_plugin_host_changes_build_the_macos_helper_without_the_bundle(self):
        paths = ("packages/plugin-broker/crates/host/src/host.rs",)
        scope = self.plan(*paths)
        self.assertTrue(scope["plugin_host"])
        self.assertFalse(scope["bundle"])
        self.assertFalse(self.plan(*paths, "Cargo.lock")["plugin_host"])
        self.assertFalse(self.plan("crates/ardia-app/src/main.rs")["plugin_host"])

    def test_packaging_and_full_matrix(self):
        scope = self.plan("crates/ardia-app/resources/logo.icns")
        self.assertTrue(scope["bundle"])
        self.assertTrue(scope["desktop"])
        for scope in (self.plan("Cargo.lock"), self.plan(full=True)):
            self.assertEqual(len(scope["crates"]), 3)
            self.assertTrue(scope["full"])
            self.assertTrue(scope["bundle"])
            self.assertTrue(scope["desktop"])
            self.assertTrue(scope["macos_attached"])


if __name__ == "__main__":
    unittest.main()
