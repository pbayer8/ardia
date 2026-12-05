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
        self.lanes = ["macos", "visual", "attached", *gpui.PORTABLE]
        self.state = "ardia-state/store/save"
        self.macos = "ardia-engine/auto_pip_hold/native_hold"
        self.harness = "ardia-ui/shots/@harness"
        self.visuals = [f"{package}/{target}/@harness" for package, target in gpui.VISUAL]
        self.ignored = "ardia-state/store/manual_probe"
        self.write("macos", [self.state, self.macos, self.harness], [self.macos], [self.ignored], 1)
        attached = [name for name in self.visuals if name.startswith("gpui_platform/")]
        self.write("attached", attached, attached)
        self.write("visual", [name for name in self.visuals if name not in attached],
                   [name for name in self.visuals if name not in attached])
        for lane in gpui.PORTABLE:
            self.write(lane, [], [])
        self.write("state", [self.state], [self.state], [self.ignored])

    def write(self, lane, expected, passed, ignored=(), doctests=0):
        report = dict(expected=expected, passed=passed, ignored=ignored,
                      doctests=doctests, ignored_doctests=0)
        (self.reports / f"{lane}.json").write_text(json.dumps(report))

    def test_counts_each_test_harness_and_doctest_once(self):
        with contextlib.redirect_stdout(io.StringIO()) as output:
            gpui.verify(self.reports, self.lanes)
        self.assertIn("Coverage: 6/6 passed, 1 ignored", output.getvalue())

    def test_inode_reuse_check_stays_on_macos(self):
        self.assertEqual(
            gpui.owner("ardia-state", "ardia_state",
                       "downloads::tests::move_to_trash_only_moves_the_row_and_file_the_user_chose"),
            "macos",
        )

    def test_macos_engine_module_cases_are_preserved(self):
        macos = "macos::hosted::tests::hooks_install_only_on_the_main_thread"
        portable = "loader::tests::desktop_candidates_sit_next_to_the_executable"
        self.assertEqual(gpui.owner("ardia-engine", "ardia_engine", macos), "macos")
        self.assertEqual(gpui.owner("ardia-engine", "ardia_engine", portable), "support")
        self.assertEqual(gpui.owner("ardia-engine", "pip_zoom", "pip_magnification_keeps_one_session_and_respects_the_video_bounds"), "macos")

    def test_macos_keyboard_cases_are_preserved(self):
        macos = "tests::menus::holding_option_in_the_profiles_menu_opens_a_profile_in_a_new_window"
        portable = "tests::menus::an_open_reload_menu_follows_the_content_blocker"
        self.assertEqual(gpui.owner("ardia-ui", "ardia_ui", macos), "macos")
        self.assertEqual(gpui.owner("ardia-ui", "ardia_ui", portable), "ui")

    def test_image_io_case_is_preserved_on_macos(self):
        test = "primitives::web_image::platform::tests::a_null_from_image_io_is_never_released"
        self.assertEqual(gpui.owner("ardia-ui", "ardia_ui", test), "macos")

    def test_linux_must_run_tests_skipped_on_macos(self):
        self.write("state", [], [])
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(ValueError, "missing: .*ardia-state/store/save"):
                gpui.verify(self.reports, self.lanes)

    def test_visual_harness_must_run(self):
        self.write("visual", [], [])
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(ValueError, "missing: .*ardia-ui/shots/@harness"):
                gpui.verify(self.reports, self.lanes)

    def test_same_case_twice_is_rejected(self):
        self.write("support", [self.state], [self.state])
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(ValueError, "duplicate results: .*ardia-state/store/save"):
                gpui.verify(self.reports, self.lanes)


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
            receipt = {str(source): ["blob", restored], str(target): ["old blob", restored], str(link): ["blob", restored]}
            with patch.object(cache, "tracked_entries", return_value=entries), patch.object(cache.os, "supports_follow_symlinks", set()):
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

    def test_reverse_dependencies(self):
        self.assertEqual(self.plan("crates/ardia-ui/src/lib.rs")["crates"], ["ardia-app", "ardia-ui"])
        self.assertEqual(len(self.plan("crates/ardia-state/src/lib.rs")["crates"]), 3)

    def test_a_new_crate_must_have_a_test_lane(self):
        self.packages["crates/ardia-new"] = {"name": "ardia-new", "dependencies": []}
        with self.assertRaisesRegex(ValueError, "missing crates: ardia-new"):
            self.plan("crates/ardia-new/src/lib.rs")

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


class MacosCasesTest(unittest.TestCase):
    def test_the_macos_only_shortcut_rebind_tests_run_in_the_macos_lane(self):
        for name in (
            "a_rebound_search_tabs_runs_on_its_new_keys_and_not_its_old_ones",
            "cmd_d_duplicates_once_bookmark_lets_it_go",
            "cmd_d_still_duplicates_after_reopening_from_saved_settings",
            "copy_url_copies_the_peek_from_the_chrome",
            "copy_url_copies_the_peek_while_its_page_has_the_keyboard",
        ):
            with self.subTest(name):
                test = f"tests::shortcut_rebinds::{name}"
                self.assertEqual(gpui.owner("ardia-ui", "ardia_ui", test), "macos")

    def test_a_portable_ui_test_stays_in_the_ui_lane(self):
        test = "tests::strip_reveal::opening_a_wide_group_reveals_the_selected_member_not_the_group_start"
        self.assertEqual(gpui.owner("ardia-ui", "ardia_ui", test), "ui")


if __name__ == "__main__":
    unittest.main()
