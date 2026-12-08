import contextlib
import importlib.util
import io
import json
import re
import sys
from pathlib import Path
import tempfile
import threading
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


class RunnerTest(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.scratch = Path(temporary.name)
        self.lock = threading.Lock()
        self.events = []
        self.active = 0
        self.most_active = 0

    def note(self, event):
        with self.lock:
            self.events.append(event)

    def harness(self, delay_event=None):
        def fake(exe, manifest_dir, **options):
            with self.lock:
                self.active += 1
                self.most_active = max(self.most_active, self.active)
                self.events.append(("start", exe.name, options.get("xvfb_display")))
            if delay_event is not None:
                delay_event.wait(5)
            with self.lock:
                self.active -= 1
                self.events.append(("end", exe.name))
            return ""
        return fake

    def executables(self, pairs):
        return {pair: (Path(pair[1]), self.scratch) for pair in pairs}

    def test_libtest_chunks_spread_neighbouring_cases_and_keep_every_name_once(self):
        names = [f"tests::sweep::case_{i:03}" for i in range(100)]
        chunks = gpui.libtest_chunks(names, 24)
        self.assertEqual(len(chunks), 5)
        self.assertEqual(sorted(n for chunk in chunks for n in chunk), sorted(names))
        self.assertTrue(all(names[i] not in chunk or names[i + 1] not in chunk
                            for chunk in chunks for i in range(len(names) - 1)))
        tight = gpui.libtest_chunks(names, 100, max_chars=300)
        self.assertTrue(all(sum(len(n) + 3 for n in chunk) <= 300 for chunk in tight))
        self.assertEqual(sorted(n for chunk in tight for n in chunk), sorted(names))
        self.assertEqual(gpui.libtest_chunks([], 24), [])

    def test_windows_jobs_split_race_lab_skip_harnesses_and_count_ignored(self):
        app, ui = Path("ardia_app.exe"), Path("ardia_ui.exe")
        harness = Path("refusal_dialog_attached.exe")
        other = Path("gpui_platform.exe")
        standard = [
            ("ardia-app", "ardia_app", ("lib",), app, self.scratch),
            ("ardia-app", "refusal_dialog_attached", ("test",), harness, self.scratch),
            ("ardia-ui", "ardia_ui", ("lib",), ui, self.scratch),
            ("gpui_platform", "gpui_platform", ("lib",), other, self.scratch),
        ]
        listings = {
            (app, False): ["race_lab::a", "race_lab::b", "store::c", "store::ignored"],
            (app, True): ["store::ignored"],
            (ui, False): ["tests::race_lab::not_the_lab"],
            (ui, True): [],
        }

        def listing(exe, manifest_dir, *, ignored=False):
            self.assertNotIn(exe, (harness, other))
            return listings[exe, ignored]

        with patch.object(gpui, "list_libtests", side_effect=listing):
            jobs, expected, ignored = gpui.windows_libtest_jobs(standard, ["ardia-app", "ardia-ui"])
        self.assertEqual(expected, {
            "ardia-app/ardia_app/race_lab::a", "ardia-app/ardia_app/race_lab::b",
            "ardia-app/ardia_app/store::c", "ardia-ui/ardia_ui/tests::race_lab::not_the_lab",
        })
        self.assertEqual(ignored, {"ardia-app/ardia_app/store::ignored"})
        races = sorted(n for job in jobs if job.race for n in job.names)
        self.assertEqual(races, ["race_lab::a", "race_lab::b"])
        self.assertTrue(all(job.exe == app for job in jobs if job.race))

    def test_libtest_jobs_hold_race_lab_to_two_and_keep_every_worker_busy(self):
        jobs = [gpui.LibtestJob("ardia-app", "ardia_app", Path("a.exe"), self.scratch, [f"race_lab::{i}"], race=True)
                for i in range(6)]
        jobs += [gpui.LibtestJob("ardia-ui", "ardia_ui", Path("u.exe"), self.scratch, [f"t{i}"]) for i in range(8)]
        racing = [0]
        most = [0]
        order = []
        gate = threading.Lock()
        two_racing = threading.Event()

        def run(job):
            with gate:
                order.append(job.race)
                racing[0] += job.race
                most[0] = max(most[0], racing[0])
                if racing[0] == 2:
                    two_racing.set()
            if job.race:
                two_racing.wait(5)
            with gate:
                racing[0] -= job.race
            return {job.identity(name) for name in job.names}

        with contextlib.redirect_stdout(io.StringIO()):
            passed = gpui.run_libtest_jobs(jobs, workers=4, race_limit=2, run_job=run)
        self.assertEqual(most[0], 2)
        self.assertEqual(len(passed), 14)
        order.clear()
        two_racing.set()
        with contextlib.redirect_stdout(io.StringIO()):
            gpui.run_libtest_jobs(list(reversed(jobs)), workers=1, race_limit=2, run_job=run)
        self.assertEqual(order, [True] * 6 + [False] * 8)

    def test_libtest_jobs_run_everything_before_reporting_every_failure(self):
        jobs = [gpui.LibtestJob("p", "t", Path("x.exe"), self.scratch, [name]) for name in ("a", "b", "c")]
        ran = []

        def run(job):
            ran.append(job.names[0])
            if job.names[0] != "b":
                raise ValueError(f"{job.names[0]} failed")
            return {job.identity("b")}

        progress = io.StringIO()
        with self.assertRaises(ValueError) as caught, contextlib.redirect_stdout(progress):
            gpui.run_libtest_jobs(jobs, workers=1, race_limit=2, run_job=run)
        self.assertEqual(progress.getvalue().count(" FAILED p/t "), 2)
        self.assertEqual(sorted(ran), ["a", "b", "c"])
        self.assertIn("a failed", str(caught.exception))
        self.assertIn("c failed", str(caught.exception))

    def test_a_libtest_chunk_must_report_every_name_it_was_given(self):
        job = gpui.LibtestJob("ardia-ui", "ardia_ui", Path("u.exe"), self.scratch, ["a::one", "a::two"])
        both = "running 2 tests\ntest a::one ... ok\ntest a::two ... ok\n\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.01s\n"
        one = "running 1 test\ntest a::one ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 10 filtered out; finished in 0.01s\n"

        def finished(stdout, code=0):
            return code, stdout

        with patch.object(gpui, "run_logged", return_value=finished(both)) as run:
            self.assertEqual(gpui.run_libtest_job(job), {"ardia-ui/ardia_ui/a::one", "ardia-ui/ardia_ui/a::two"})
        self.assertEqual(run.call_args.args[0][1:4], ["--exact", "--test-threads=1", "a::one"])
        with patch.object(gpui, "run_logged", return_value=finished(one)):
            with self.assertRaisesRegex(ValueError, "a::two"):
                gpui.run_libtest_job(job)
        with patch.object(gpui, "run_logged", return_value=finished(both, 101)):
            with self.assertRaisesRegex(ValueError, "exit 101"):
                gpui.run_libtest_job(job)

    def test_a_passing_should_panic_test_counts_as_passed(self):
        job = gpui.LibtestJob("ardia-app", "ardia_app", Path("a.exe"), self.scratch, ["calls::refused", "calls::plain"])
        stdout = (
            "running 2 tests\n"
            "test calls::refused - should panic ... ok\n"
            "test calls::plain ... ok\n\n"
            "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.01s\n"
        )
        with patch.object(gpui, "run_logged", return_value=(0, stdout)):
            self.assertEqual(
                gpui.run_libtest_job(job),
                {"ardia-app/ardia_app/calls::refused", "ardia-app/ardia_app/calls::plain"},
            )
        failed = (
            "test calls::refused - should panic ... FAILED\ntest calls::plain ... ok\n\n"
            "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.01s\n"
        )
        with patch.object(gpui, "run_logged", return_value=(101, failed)):
            with self.assertRaisesRegex(ValueError, "calls::refused"):
                gpui.run_libtest_job(job)

    def test_a_passing_chunk_counts_even_when_a_child_process_writes_into_its_result_line(self):
        job = gpui.LibtestJob(
            "ardia-app", "ardia_app", Path("a.exe"), self.scratch,
            ["sync_engine::tests::windows_sync_turn_on_refused", "tab_lifecycle::tests::switches_count"],
        )
        interleaved = (
            "running 2 tests\n"
            "test sync_engine::tests::windows_sync_turn_on_refused ... processed file: C:\\Temp\\.tmp\\Locked\n"
            "\nSuccessfully processed 1 files; Failed processing 0 files\n\n"
            "ok\n"
            "test tab_lifecycle::tests::switches_count ... ok\n\n"
            "test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 7086 filtered out; finished in 0.01s\n"
        )
        with patch.object(gpui, "run_logged", return_value=(0, interleaved)):
            self.assertEqual(len(gpui.run_libtest_job(job)), 2)
        short = interleaved.replace("2 passed", "1 passed")
        with patch.object(gpui, "run_logged", return_value=(0, short)):
            with self.assertRaisesRegex(ValueError, "1 of 2 passed"):
                gpui.run_libtest_job(job)
        with patch.object(gpui, "run_logged", return_value=(0, "running 2 tests\n")):
            with self.assertRaisesRegex(ValueError, "no single libtest summary"):
                gpui.run_libtest_job(job)
        ignored = interleaved.replace(
            "test tab_lifecycle::tests::switches_count ... ok", "test tab_lifecycle::tests::switches_count ... ignored",
        ).replace("2 passed; 0 failed; 0 ignored", "1 passed; 0 failed; 1 ignored")
        with patch.object(gpui, "run_logged", return_value=(0, ignored)):
            with self.assertRaisesRegex(ValueError, "switches_count"):
                gpui.run_libtest_job(job)
        failed = interleaved.replace("\nok\n", "\nFAILED\n").replace(
            "test result: ok. 2 passed; 0 failed", "test result: FAILED. 1 passed; 1 failed",
        )
        with patch.object(gpui, "run_logged", return_value=(101, failed)):
            with self.assertRaisesRegex(ValueError, "exit 101.*windows_sync_turn_on_refused"):
                gpui.run_libtest_job(job)
        unstarted = interleaved.replace("test tab_lifecycle::tests::switches_count ... ok\n", "")
        with patch.object(gpui, "run_logged", return_value=(0, unstarted)):
            with self.assertRaisesRegex(ValueError, "switches_count"):
                gpui.run_libtest_job(job)

    def utf8_program(self, name, body, code=0):
        program = self.scratch / name
        program.write_bytes(
            b"#!/bin/sh\nprintf '" + body.encode("utf-8").replace(b"\n", b"\\n") + b"'\nexit " + str(code).encode() + b"\n"
        )
        program.chmod(0o755)
        return program

    def test_windows_libtest_output_decodes_as_utf8_whatever_the_locale(self):
        if gpui.os.name == "nt":
            self.skipTest("needs a POSIX shell")
        real_run = gpui.subprocess.run
        seen = []

        def spy(*args, **kwargs):
            seen.append((kwargs.get("encoding"), kwargs.get("errors"), kwargs.get("text")))
            return real_run(*args, **kwargs)

        lister = self.utf8_program("lister", "caf\u00e9::\u2019quoted\u2019: test\n\n1 test, 0 benchmarks\n")
        panics = self.utf8_program(
            "panics",
            "test caf\u00e9::one ... FAILED\nthread panicked: \u201cexpected \u2713 got \u2717\u201d\n",
            code=101,
        )
        job = gpui.LibtestJob("ardia-ui", "ardia_ui", panics, self.scratch, ["caf\u00e9::one"])
        with patch.object(gpui.subprocess, "run", side_effect=spy):
            self.assertEqual(gpui.list_libtests(lister, self.scratch), ["caf\u00e9::\u2019quoted\u2019"])
            with self.assertRaises(ValueError) as caught:
                gpui.run_libtest_job(job)
        message = str(caught.exception)
        self.assertIn("exit 101", message)
        self.assertIn("\u201cexpected \u2713 got \u2717\u201d", message)
        self.assertEqual(seen[0], ("utf-8", "replace", None))

    def test_a_chunk_returns_when_it_exits_even_if_a_child_keeps_its_output_open(self):
        if gpui.os.name == "nt":
            self.skipTest("needs a POSIX shell")
        program = self.scratch / "leaves_a_child"
        program.write_text(
            "#!/bin/sh\nsleep 30 &\nprintf 'test a::one ... ok\\n\\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 0.01s\\n'\nexit 0\n"
        )
        program.chmod(0o755)
        job = gpui.LibtestJob("ardia-app", "ardia_app", program, self.scratch, ["a::one"])
        started = gpui.time.monotonic()
        self.assertEqual(gpui.run_libtest_job(job), {"ardia-app/ardia_app/a::one"})
        self.assertLess(gpui.time.monotonic() - started, 10)

    def test_windows_fails_when_no_runnable_binary_lists_a_test(self):
        standard = [
            ("ardia-app", "ardia_app", ("lib",), Path("ardia_app.exe"), self.scratch),
            ("ardia-ui", "ardia_ui", ("lib",), Path("ardia_ui.exe"), self.scratch),
        ]
        with patch.object(gpui, "list_libtests", return_value=[]):
            with self.assertRaisesRegex(ValueError, "zero tests listed across 2 test binaries"):
                gpui.windows_libtest_jobs(standard, ["ardia-app", "ardia-ui"])
        with patch.object(gpui, "list_libtests", return_value=[]):
            with self.assertRaisesRegex(ValueError, "zero tests listed across 0 test binaries of ardia-shell"):
                gpui.windows_libtest_jobs(standard, ["ardia-shell"])
        with patch.object(gpui, "list_libtests", side_effect=AssertionError("nothing to list")):
            with self.assertRaisesRegex(ValueError, "zero tests listed across 0 test binaries of ardia-app"):
                gpui.windows_libtest_jobs([], ["ardia-app"])

    def test_a_test_list_that_disagrees_with_its_libtest_summary_fails(self):
        if gpui.os.name == "nt":
            self.skipTest("needs a POSIX shell")
        listed = self.utf8_program("listed", "a::one: test\nb::two: test\n\n2 tests, 0 benchmarks\n")
        self.assertEqual(gpui.list_libtests(listed, self.scratch), ["a::one", "b::two"])
        empty = self.utf8_program("empty", "0 tests, 0 benchmarks\n")
        self.assertEqual(gpui.list_libtests(empty, self.scratch), [])
        reshaped = self.utf8_program("reshaped", "test a::one\ntest b::two\n\n2 tests, 0 benchmarks\n")
        with self.assertRaisesRegex(ValueError, "could not read the test list of reshaped"):
            gpui.list_libtests(reshaped, self.scratch)
        unsummarised = self.utf8_program("unsummarised", "a::one: test\n")
        with self.assertRaisesRegex(ValueError, "summary missing"):
            gpui.list_libtests(unsummarised, self.scratch)

    def test_windows_runs_chunked_libtests_then_its_harnesses_one_at_a_time_beside_doctests(self):
        doc_started = threading.Event()

        def doctests(pkg_flags):
            doc_started.set()
            self.note(("doctests",))
            return 7, 1

        jobs = [gpui.LibtestJob("ardia-app", "ardia_app", Path("a.exe"), self.scratch, ["a"])]
        expected = {"ardia-app/ardia_app/a"}
        with contextlib.ExitStack() as stack, contextlib.redirect_stdout(io.StringIO()):
            stack.enter_context(patch.object(
                gpui, "build_all_tests", return_value=(self.executables(gpui.WINDOWS_HARNESSES), []),
            ))
            stack.enter_context(patch.object(
                gpui, "windows_libtest_jobs", return_value=(jobs, expected, {"ardia-app/ardia_app/b"}),
            ))
            stack.enter_context(patch.object(
                gpui, "run_libtest_jobs",
                side_effect=lambda jobs, **k: (self.note(("libtests", k["race_limit"])), expected)[1],
            ))
            stack.enter_context(patch.object(gpui, "run_doctests", side_effect=doctests))
            stack.enter_context(patch.object(gpui, "run_harness_binary", side_effect=self.harness(doc_started)))
            gpui.run_windows(["ardia-app"], self.scratch / "windows.json", run_harnesses=True)
        self.assertEqual(self.events[0], ("libtests", 2))
        self.assertEqual(self.most_active, 1)
        starts = [e[1] for e in self.events if e[0] == "start"]
        self.assertEqual(starts, [target for _, target in gpui.WINDOWS_HARNESSES])
        result = json.loads((self.scratch / "windows.json").read_text())
        self.assertEqual(result["passed"], ["ardia-app/ardia_app/a"])
        self.assertEqual(result["ignored"], ["ardia-app/ardia_app/b"])
        self.assertEqual(result["doctests"], 7)
        self.assertEqual(len(result["harnesses"]), len(gpui.WINDOWS_HARNESSES))

    def test_windows_fails_when_a_listed_test_never_passes(self):
        jobs = [gpui.LibtestJob("ardia-app", "ardia_app", Path("a.exe"), self.scratch, ["a"])]
        with contextlib.ExitStack() as stack, contextlib.redirect_stdout(io.StringIO()):
            stack.enter_context(patch.object(gpui, "build_all_tests", return_value=({}, [])))
            stack.enter_context(patch.object(
                gpui, "windows_libtest_jobs", return_value=(jobs, {"ardia-app/ardia_app/a"}, set()),
            ))
            stack.enter_context(patch.object(gpui, "run_libtest_jobs", return_value=set()))
            with self.assertRaisesRegex(ValueError, "windows: missing"):
                gpui.run_windows(["ardia-app"], self.scratch / "windows.json")

    def portable_mocks(self, harnesses, doctests):
        listed = ({}, {"ardia-app/ardia_app/a"}, {"ardia-app/ardia_app/b"}, {}, [])
        return contextlib.ExitStack(), [
            patch.object(gpui, "build_all_tests", return_value=(self.executables(harnesses), [])),
            patch.object(gpui, "standard_nextest_filter", return_value="package(=ardia-app)"),
            patch.object(gpui, "list_nextest", return_value=listed),
            patch.object(gpui, "run_nextest", side_effect=lambda *a, **k: (self.note(("nextest", k)), {"ardia-app/ardia_app/a"})[1]),
            patch.object(gpui, "run_doctests", side_effect=doctests),
        ]

    def test_linux_runs_nextest_and_each_harness_on_its_own_display(self):
        stack, mocks = self.portable_mocks(gpui.LINUX_HARNESSES, lambda pkg_flags: (0, 0))
        with stack, contextlib.redirect_stdout(io.StringIO()):
            for mock in mocks:
                stack.enter_context(mock)
            stack.enter_context(patch.object(gpui, "run_harness_binary", side_effect=self.harness()))
            gpui.run_linux(["ardia-app"], self.scratch / "linux.json", run_harnesses=True)
        self.assertEqual(len([e for e in self.events if e[0] == "nextest"]), 1)
        displays = sorted(e[2] for e in self.events if e[0] == "start")
        self.assertEqual(displays, [99, 100, 101])
        result = json.loads((self.scratch / "linux.json").read_text())
        self.assertEqual(result["passed"], ["ardia-app/ardia_app/a"])

    def test_a_failed_lane_still_waits_for_the_others_and_reports_every_failure(self):
        def broken():
            raise ValueError("harness one failed")

        finished = []
        with contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(ValueError, "harness one failed"):
                gpui.run_lanes([[broken], [lambda: finished.append("two") or ""]], beside=lambda: finished.append("doc"))
        self.assertEqual(sorted(finished), ["doc", "two"])

    def test_macos_runs_each_webkit_harness_in_its_own_lane_beside_nextest(self):
        harnesses = gpui.expected_macos_harnesses(
            ["ardia-app", "ardia-engine", "ardia-ui"], run_visual=True, run_attached=True,
        )
        headless, own_lane, serial, attached = gpui.split_macos_harnesses(harnesses)
        self.assertEqual(sorted(own_lane), [("ardia-app", "webkit_native"), ("ardia-app", "webkit_tab_stores")])
        self.assertEqual(sorted(headless), [("ardia-ui", "scale"), ("ardia-ui", "shots")])
        self.assertEqual(attached, [("gpui_platform", "attached_macos")])
        self.assertEqual(sorted(headless + own_lane + serial + attached), sorted(harnesses))
        self.assertIn(("ardia-app", "hosted_input"), serial)
        self.assertIn(("ardia-app", "native_windows"), serial)

        webkit_started = threading.Event()
        scale_session = gpui.os.environ.get("ARDIA_SCALE_SESSION_DIR")
        listed = (
            {"rust-suites": {"ardia-app": {"package-name": "ardia-app", "binary-name": "ardia_app",
                                           "testcases": {"a": {"ignored": False}}}}},
            {"ardia-app/ardia_app/a"}, set(), {}, ["ardia-app"],
        )

        def nextest(*args, **kwargs):
            self.assertTrue(webkit_started.wait(5), "webkit_native never ran beside nextest")
            self.note(("nextest",))
            return {"ardia-app/ardia_app/a"}

        def harness(exe, manifest_dir, **options):
            if exe.name == "webkit_native":
                webkit_started.set()
            self.note(("harness", exe.name))
            if exe.name == "scale":
                self.note(("scale part", options.get("env_extra", {}).get("ARDIA_SCALE_PART")))
            return ""

        with contextlib.ExitStack() as stack, contextlib.redirect_stdout(io.StringIO()):
            stack.enter_context(patch.object(gpui, "build_all_tests", return_value=(self.executables(harnesses), [])))
            stack.enter_context(patch.object(gpui, "list_nextest", return_value=listed))
            stack.enter_context(patch.object(gpui, "run_nextest", side_effect=nextest))
            stack.enter_context(patch.object(gpui, "run_harness_binary", side_effect=harness))
            gpui.run_macos(
                ["ardia-app", "ardia-engine", "ardia-ui"], self.scratch / "macos.json",
                all_tests=True, run_visual=True, run_attached=True,
            )
        order = [e[1] if len(e) > 1 else e[0] for e in self.events]
        done = order.index("nextest")
        for _, name in serial:
            self.assertGreater(order.index(name), done, f"{name} ran before nextest finished")
        self.assertEqual(order[-1], "attached_macos")
        parts = sorted(e[1] for e in self.events if e[0] == "scale part")
        self.assertEqual(parts, [None] if scale_session is not None else sorted(gpui.MACOS_SCALE_PARTS))
        result = json.loads((self.scratch / "macos.json").read_text())
        self.assertEqual(set(result["passed"]), set(result["expected"]))

    def test_macos_follow_up_scheduling_and_timeout(self):
        pair = ("ardia-ui", "scale")
        for session in ("", "/tmp/scale-session"):
            with patch.dict(gpui.os.environ, {"ARDIA_SCALE_SESSION_DIR": session}):
                with patch.object(gpui, "harness_job", return_value="job") as job:
                    self.assertEqual(gpui.headless_lanes({}, [pair]), [["job"]])
                    job.assert_called_once_with({}, pair)
        if gpui.os.name != "nt":
            for failure, cancel in ((gpui.subprocess.TimeoutExpired("clippy", 2400), False), (KeyboardInterrupt(), False), (KeyboardInterrupt(), True)):
                process = unittest.mock.Mock(pid=123)
                process.wait.side_effect = [0] if cancel else [failure, 0]
                with contextlib.ExitStack() as stack, contextlib.redirect_stdout(io.StringIO()):
                    popen = stack.enter_context(patch.object(gpui.subprocess, "Popen", return_value=process))
                    kill = stack.enter_context(patch.object(gpui.os, "killpg"))
                    signals = stack.enter_context(patch.object(gpui.signal, "signal", return_value=gpui.signal.default_int_handler))
                    with self.assertRaises(type(failure)):
                        gpui.finish_clippy(gpui.start_clippy(["ardia-ui"], self.scratch), cancel=cancel)
                    self.assertTrue(popen.call_args.kwargs["start_new_session"])
                    kill.assert_called_once_with(123, gpui.signal.SIGKILL)
                    self.assertEqual(process.wait.call_count, 1 if cancel else 2)
                    self.assertEqual(signals.call_args_list, [
                        unittest.mock.call(gpui.signal.SIGINT, gpui.signal.SIG_IGN),
                        unittest.mock.call(gpui.signal.SIGINT, gpui.signal.default_int_handler),
                    ])
        serial = ("ardia-app", "native_windows")
        for fails in (False, True):
            events = []

            def lanes(lanes, beside):
                result = beside()
                events.append("lanes finished")
                if fails:
                    raise ValueError("lane failed")
                return result

            with contextlib.ExitStack() as stack, contextlib.redirect_stdout(io.StringIO()):
                stack.enter_context(patch.object(gpui, "expected_macos_harnesses", return_value=[serial]))
                stack.enter_context(patch.object(gpui, "build_all_tests", return_value=({serial: ("exe", "manifest")}, [])))
                stack.enter_context(patch.object(gpui, "list_nextest", return_value=({"rust-suites": {}}, set(), set(), {}, [])))
                stack.enter_context(patch.object(gpui, "discover_macos_selectors", return_value={}))
                stack.enter_context(patch.object(gpui, "run_lanes", side_effect=lanes))
                stack.enter_context(patch.object(gpui, "run_harness_binary", side_effect=lambda *a: events.append("serial")))
                if fails:
                    with self.assertRaisesRegex(ValueError, "lane failed"):
                        gpui.run_macos(["ardia-app"], self.scratch / "failed.json")
                else:
                    gpui.run_macos(["ardia-app"], self.scratch / "success.json")
            self.assertEqual(events, ["lanes finished"] if fails else ["lanes finished", "serial"])

    def test_macos_scale_parts_match_the_parts_the_harness_knows(self):
        source = (gpui.REPO / "crates" / "ardia-ui" / "tests" / "scale.rs").read_text(encoding="utf-8")
        declared = re.search(r"const SCALE_PARTS: &\[&str\] = &\[([^\]]*)\];", source)
        self.assertIsNotNone(declared)
        self.assertEqual(tuple(re.findall(r'"([^"]+)"', declared.group(1))), gpui.MACOS_SCALE_PARTS)

    def test_macos_clippy_runs_beside_the_test_build_and_finishes_before_any_test(self):
        listed = ({"rust-suites": {}}, set(), set(), {}, [])
        with contextlib.ExitStack() as stack, contextlib.redirect_stdout(io.StringIO()):
            stack.enter_context(patch.object(gpui, "start_clippy", side_effect=lambda pkgs, target: self.note(("clippy start", tuple(pkgs), target)) or "lint"))
            stack.enter_context(patch.object(gpui, "finish_clippy", side_effect=lambda lint: self.note(("clippy end", lint))))
            stack.enter_context(patch.object(gpui, "build_all_tests", side_effect=lambda *a, **k: (self.note(("build",)), ({}, []))[1]))
            stack.enter_context(patch.object(gpui, "list_nextest", side_effect=lambda *a, **k: (self.note(("list",)), listed)[1]))
            gpui.run_macos(["ardia-app-host"], self.scratch / "macos.json", clippy_target_dir=self.scratch / "clippy")
        self.assertEqual(
            [e[0] for e in self.events],
            ["clippy start", "build", "clippy end", "list"],
        )
        self.assertEqual(self.events[0][1:], (("ardia-app-host",), self.scratch / "clippy"))

    def test_macos_clippy_failure_fails_the_run_after_the_build(self):
        listed = ({"rust-suites": {}}, set(), set(), {}, [])
        with contextlib.ExitStack() as stack, contextlib.redirect_stdout(io.StringIO()):
            stack.enter_context(patch.object(gpui, "start_clippy", return_value="lint"))
            stack.enter_context(patch.object(gpui, "finish_clippy", side_effect=ValueError("clippy failed (exit 101)")))
            stack.enter_context(patch.object(gpui, "build_all_tests", return_value=({}, [])))
            listing = stack.enter_context(patch.object(gpui, "list_nextest", return_value=listed))
            with self.assertRaisesRegex(ValueError, "clippy failed"):
                gpui.run_macos(["ardia-app-host"], self.scratch / "macos.json", clippy_target_dir=self.scratch / "clippy")
        listing.assert_not_called()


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


class CacheTimeAgreementTest(unittest.TestCase):
    def setUp(self):
        spec = importlib.util.spec_from_file_location("gpui_cache_times", Path(__file__).with_name("gpui-cache-times.py"))
        self.cache = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(self.cache)

    def test_a_source_keeps_a_cached_time_only_when_every_target_dir_built_the_same_blob(self):
        pr_target = {"a.rs": ["pr blob", 300], "b.rs": ["same", 500], "c.rs": ["same", 100]}
        main_clippy = {"a.rs": ["main blob", 900], "b.rs": ["same", 200], "d.rs": ["only here", 50]}
        self.assertEqual(self.cache.agreed_times([pr_target, main_clippy]), {"b.rs": ["same", 500]})
        self.assertEqual(self.cache.agreed_times([pr_target]), pr_target)
        self.assertEqual(self.cache.agreed_times([]), {})

    def test_a_crate_one_scoped_build_skipped_is_rebuilt_not_reused(self):
        stale_clippy_artifact = 400
        pr_target = {"crates/ui/src/lib.rs": ["blob", 300]}
        clippy_target = {"crates/ui/src/lib.rs": ["blob", 450]}
        stamped = self.cache.agreed_times([pr_target, clippy_target])["crates/ui/src/lib.rs"][1]
        cargo_reuses = stamped <= stale_clippy_artifact
        self.assertFalse(cargo_reuses, "the clippy target kept an artifact older than the source it recorded, so Cargo must rebuild it")
        for receipt in (pr_target, clippy_target):
            self.assertGreaterEqual(stamped, receipt["crates/ui/src/lib.rs"][1], "no target dir sees a source older than its own receipt says")

    def test_a_scoped_receipt_leaves_out_packages_the_build_skipped(self):
        root = Path("/repo")
        metadata = {"packages": [
            {"name": "app", "manifest_path": "/repo/crates/app/Cargo.toml", "dependencies": [{"name": "ui", "path": "/repo/crates/ui"}, {"name": "serde"}]},
            {"name": "ui", "manifest_path": "/repo/crates/ui/Cargo.toml", "dependencies": [{"name": "gpui", "path": "/repo/third_party/gpui"}]},
            {"name": "gpui", "manifest_path": "/repo/third_party/gpui/Cargo.toml", "dependencies": []},
            {"name": "shell", "manifest_path": "/repo/crates/shell/Cargo.toml", "dependencies": []},
        ]}
        self.assertEqual(self.cache.built_closure(metadata, ["app"]), {"app", "ui", "gpui"})
        skipped = self.cache.skipped_package_dirs(metadata, root, ["app"])
        self.assertEqual(skipped, ["crates/shell"])
        self.assertFalse(self.cache.recordable("crates/shell/src/lib.rs", skipped))
        self.assertTrue(self.cache.recordable("crates/shell-extra/src/lib.rs", skipped), "a sibling folder sharing a prefix isn't skipped")
        self.assertTrue(self.cache.recordable("crates/app/src/lib.rs", skipped))
        self.assertTrue(self.cache.recordable("Cargo.lock", skipped), "workspace files outside any package keep their time")
        with self.assertRaisesRegex(ValueError, "no workspace package named nope"):
            self.cache.built_closure(metadata, ["nope"])

    def test_real_cargo_rebuilds_a_crate_a_scoped_build_skipped_after_a_late_cache_restore(self):
        import os
        import shutil
        import subprocess
        if not (os.environ.get("CI") or os.environ.get("GPUI_CACHE_TIMES_CARGO")):
            self.skipTest("builds a scratch Cargo workspace; runs on CI or with GPUI_CACHE_TIMES_CARGO=1")
        cargo = shutil.which("cargo")
        self.assertIsNotNone(cargo, "cargo is needed to prove the skipped-crate case")
        script = Path(__file__).with_name("gpui-cache-times.py").resolve()
        with tempfile.TemporaryDirectory() as directory:
            repo = Path(directory) / "repo"
            target = Path(directory) / "target"
            env = {**os.environ, "CARGO_TARGET_DIR": str(target), "CARGO_INCREMENTAL": "0", "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t"}

            def run(*args):
                return subprocess.run(args, cwd=repo, env=env, check=True, capture_output=True, text=True)

            def write(path, text):
                (repo / path).parent.mkdir(parents=True, exist_ok=True)
                (repo / path).write_text(text)

            write("Cargo.toml", '[workspace]\nresolver = "2"\nmembers = ["built", "skipped"]\n')
            for name in ("built", "skipped"):
                write(f"{name}/Cargo.toml", f'[package]\nname = "{name}"\nversion = "0.1.0"\nedition = "2021"\n')
            write("built/src/lib.rs", "pub fn f() -> u32 { 1 }\n")
            write("skipped/src/lib.rs", "pub const VALUE: u32 = 1;\n")
            write(".gitignore", "Cargo.lock\n")
            run("git", "init", "-q")
            run("git", "add", "-A")
            run("git", "commit", "-qm", "one")
            run(cargo, "build", "-q", "--offline")
            write("skipped/src/lib.rs", "pub const VALUE: u32 = 2;\n")
            run("git", "commit", "-qam", "two")
            run(cargo, "build", "-q", "--offline", "-p", "built")
            sha = run("git", "rev-parse", "HEAD").stdout.strip()
            tracked = run("git", "ls-files").stdout.split()
            base = 1_700_000_000

            def stamp_sources(seconds):
                for path in tracked:
                    os.utime(repo / path, (seconds, seconds))

            def stamp_target(seconds):
                for folder, _, files in os.walk(target):
                    for name in files:
                        os.utime(Path(folder) / name, (seconds, seconds))

            def rebuilds_skipped(scope):
                receipt = Path(directory) / f"receipt-{len(scope)}.json"
                stamp_sources(base)
                stamp_target(base + 100)
                run("python3", "-I", str(script), "record", sha, str(receipt), "--crates", scope)
                stamp_sources(base + 200)
                run("python3", "-I", str(script), "restore", sha, str(receipt))
                output = run(cargo, "build", "-v", "--offline", "-p", "skipped").stderr
                return "Compiling skipped" in output or "Dirty skipped" in output

            self.assertFalse(rebuilds_skipped(""), "unscoped, the receipt backdates skipped's new source below its stale artifact and Cargo reuses it")
            self.assertTrue(rebuilds_skipped("built"), "scoped to what the build compiled, skipped's source keeps its checkout time and Cargo rebuilds it")

    def test_a_missing_receipt_restores_nothing(self):
        with tempfile.TemporaryDirectory() as directory:
            present = Path(directory) / "present.json"
            present.write_text('{"a.rs": ["blob", 1]}')
            missing = Path(directory) / "missing.json"
            with patch.object(self.cache, "restore_times") as restore, \
                 patch.object(sys, "argv", ["gpui-cache-times.py", "restore", "commit", str(present), str(missing)]), \
                 contextlib.redirect_stdout(io.StringIO()) as out:
                self.cache.main()
            restore.assert_not_called()
            self.assertIn("Restored no timestamps", out.getvalue())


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

    def test_vendored_workspace_tests_are_planned_per_platform(self):
        names = ("gpui", "gpui_platform", "gpui_linux", "gpui_windows", "gpui_macos", "gpui_apple")
        packages = [
            {"id": name, "name": name, "dependencies": [],
             "manifest_path": str(self.planner.ROOT / "third_party" / "gpui" / name / "Cargo.toml")}
            for name in names
        ]
        metadata = {"packages": packages, "workspace_members": list(names)}
        with patch.object(self.planner.subprocess, "check_output", return_value=json.dumps(metadata)):
            discovered = self.planner.cargo_packages()
        self.assertEqual({package["name"] for package in discovered.values()}, set(names))
        for scope in (
            self.planner.plan(discovered, [], full=True),
            self.planner.plan(discovered, ["third_party/gpui/gpui/src/app.rs"]),
        ):
            for platform, backend in (("linux", "gpui_linux"), ("windows", "gpui_windows"), ("macos", "gpui_macos")):
                expected = {"gpui", "gpui_platform", backend}
                if platform == "macos":
                    expected.add("gpui_apple")
                self.assertEqual(set(scope[f"{platform}_crates_csv"].split(",")), expected)
        self.assertEqual(gpui.manifest_custom_harnesses("gpui_platform"), {
            "attached_linux", "attached_windows", "attached_macos",
        })
        self.assertEqual(gpui.expected_macos_harnesses(["gpui", "gpui_platform"]), [])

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
