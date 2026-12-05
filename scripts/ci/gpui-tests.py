import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib
import xml.etree.ElementTree as ET

REPO = Path(__file__).resolve().parents[2]
PORTABLE = {
    "state": ("ardia-state",),
    "support": ("ardia-engine", "ardia-profile", "ardia-telemetry", "ardia-theme"),
    "ui": ("ardia-ui",),
}
VISUAL = {("ardia-ui", "scale"), ("ardia-ui", "shots"), ("gpui_platform", "attached_macos")}
MACOS_TARGETS = {("ardia-engine", "auto_pip_hold"), ("ardia-engine", "pip_zoom")}
MACOS_CASES = {
    ("ardia-state", "ardia_state"): {
        "downloads::tests::move_to_trash_only_moves_the_row_and_file_the_user_chose",
    },
    ("ardia-ui", "ardia_ui"): {
        "popovers::downloads::tests::the_download_menu_follows_its_state",
        "primitives::text_input::tests::a_secure_field_moves_by_whole_field_not_words",
        "primitives::text_input::tests::arrows_move_by_visual_line_and_keep_the_goal_x",
        "primitives::text_input::tests::caret_moves_scroll_the_field_and_clicks_land_on_rows",
        "primitives::text_input::tests::composing_in_a_secure_field_replaces_the_provisional_text",
        "primitives::text_input::tests::composition_reports_changes_and_survives_an_echo",
        "primitives::text_input::tests::consecutive_kills_join_in_the_kill_buffer",
        "primitives::text_input::tests::control_backspace_takes_off_one_accent",
        "primitives::text_input::tests::dragging_selected_text_moves_it",
        "primitives::text_input::tests::emacs_keys_kill_yank_and_transpose",
        "primitives::text_input::tests::forward_deletes_undo_one_press_at_a_time",
        "primitives::text_input::tests::home_and_end_scroll_without_moving_the_caret",
        "primitives::text_input::tests::line_deletes_with_a_selection_delete_only_the_selection",
        "primitives::text_input::tests::option_backspace_and_option_arrows_walk_url_words",
        "primitives::text_input::tests::pasting_finder_files_inserts_the_first_file_url",
        "primitives::text_input::tests::platform_word_stops_drive_word_moves_and_deletes",
        "primitives::text_input::tests::right_click_selects_the_word_and_a_guess_replaces_it",
        "primitives::text_input::tests::single_line_fields_move_to_their_ends_on_vertical_keys",
        "primitives::text_input::tests::smart_cut_undo_puts_the_caret_after_what_it_removed",
        "primitives::text_input::tests::substitutions_apply_while_typing_when_turned_on",
        "primitives::text_input::tests::text_set_while_editing_can_be_undone",
        "primitives::text_input::tests::the_command_bar_folds_pasted_lines",
        "primitives::text_input::tests::typing_over_select_all_undoes_back_to_the_replaced_text",
        "primitives::text_input::tests::typing_undoes_as_one_step_and_redo_brings_it_back",
        "primitives::text_input::tests::undo_puts_the_caret_after_the_text_it_restores",
        "primitives::text_input::tests::undoing_a_decomposing_delete_puts_the_caret_after_the_character",
        "primitives::text_input::tests::undoing_a_word_delete_puts_the_caret_after_the_word",
        "primitives::web_image::platform::tests::a_null_from_image_io_is_never_released",
        "tests::a11y_coverage::old_labels_in_peek",
        "tests::a11y_coverage::old_labels_in_shortcuts_settings",
        "tests::a11y_coverage::old_labels_in_the_sidebar",
        "tests::browser::closing_and_reopening_tabs_from_the_keyboard",
        "tests::browser::command_s_hides_the_sidebar_and_the_edge_peeks_it_back",
        "tests::browser::switching_profiles_repaints_the_backdrop_and_the_tabs",
        "tests::browser::the_rename_field_takes_option_backspace_and_line_deletes",
        "tests::load_and_drag_counts::an_address_opened_in_place_from_the_bar_is_a_bar_load_and_one_in_a_new_tab_is_not",
        "tests::menus::holding_option_in_the_profiles_menu_opens_a_profile_in_a_new_window",
        "tests::menus::the_tab_menu_matches_the_old_sections",
        "tests::native_menus::a_top_apps_tile_matches_the_old_reference_dump",
        "tests::native_menus::the_overflow_menu_matches_the_old_one",
        "tests::native_menus::the_shown_tabs_native_menu_matches_the_old_reference_dump",
        "tests::native_menus::the_tab_menu_carries_the_old_symbols_and_shortcuts",
        "tests::peek_split_find::the_mac_split_shortcut_opens_a_split_from_an_empty_tab",
        "tests::peek_split_find::the_mac_split_shortcuts_open_splits_through_the_keymap",
        "tests::settings_extras::a_ctrl_tab_taken_in_shortcuts_says_so_and_can_be_given_back",
        "tests::shortcut_rebinds::a_rebound_search_tabs_runs_on_its_new_keys_and_not_its_old_ones",
        "tests::shortcut_rebinds::cmd_d_duplicates_once_bookmark_lets_it_go",
        "tests::shortcut_rebinds::cmd_d_still_duplicates_after_reopening_from_saved_settings",
        "tests::shortcut_rebinds::copy_url_copies_the_peek_from_the_chrome",
        "tests::shortcut_rebinds::copy_url_copies_the_peek_while_its_page_has_the_keyboard",
        "tests::switcher_extras::a_picture_retired_after_the_switcher_closes_still_leaves_the_atlas",
        "tests::switcher_extras::a_replaced_or_closed_cards_picture_leaves_the_atlas",
        "tests::switcher_extras::a_switcher_that_fits_does_not_scroll",
        "tests::switcher_extras::cards_show_page_pictures_and_count_ones_that_come_late",
        "tests::switcher_extras::letting_go_of_the_keys_under_a_menu_commits_when_the_menu_closes",
        "tests::switcher_extras::only_the_shown_cards_and_a_few_beside_them_ask_for_pictures",
        "tests::switcher_extras::the_arrow_keys_move_the_focus_like_the_old_switcher",
        "tests::switcher_extras::the_close_key_closes_the_focused_row_not_the_active_tab",
        "tests::switcher_extras::the_wheel_scrolls_an_overflowing_row_and_counts_once",
        "tests::tab_switcher_keys::a_browser_shortcut_on_control_return_doesnt_beat_the_open_switcher",
        "tests::tab_switcher_keys::a_click_before_the_panel_shows_cancels_the_switch",
        "tests::tab_switcher_keys::a_mouse_switcher_shortcut_follows_the_mouse_chord_instead_of_the_keyboard_binding",
        "tests::tab_switcher_keys::a_plain_binding_gives_the_focused_page_first_refusal",
        "tests::tab_switcher_keys::a_shifted_glyph_matches_when_macos_folds_shift_into_punctuation",
        "tests::tab_switcher_keys::a_switcher_bound_to_command_still_commits_when_command_goes_up_with_option_down",
        "tests::tab_switcher_keys::a_switcher_bound_to_option_stays_up_while_option_is_held_and_commits_on_release",
        "tests::tab_switcher_keys::an_exact_chord_wins_over_the_glyph_it_types",
        "tests::tab_switcher_keys::an_option_switcher_binding_stays_open_until_option_is_released",
        "tests::tab_switcher_keys::an_uppercase_option_glyph_matches_its_normalized_binding",
        "tests::tab_switcher_keys::escape_or_a_click_outside_closes_the_switcher_without_switching",
        "tests::tab_switcher_keys::from_a_focused_field_control_return_commits_and_control_escape_gives_the_field_back",
        "tests::tab_switcher_keys::releasing_control_takes_the_pick_even_while_an_unrelated_option_key_is_held",
        "tests::tab_switcher_keys::the_arrow_keys_move_the_open_switchers_pick",
        "tests::tab_switcher_keys::with_control_held_escape_cancels_and_return_or_the_arrows_act",
        "tests::tab_switcher_page_focus::cancelling_the_switcher_gives_the_page_its_keyboard_back",
        "tests::usage_counts::a_switcher_that_fits_counts_no_overflow",
        "tests::usage_counts::an_overflowing_switcher_counts_its_open_once_and_each_pick",
        "tests::windows::a_padded_profile_name_is_trimmed_in_the_field_so_a_later_rename_shows",
        "tests::windows::closing_settings_keeps_an_unsaved_profile_name",
        "tests::windows::search_by_keys_filters_the_shortcut_list_to_that_combo",
        "tests::windows::settings_search_lists_results_in_the_sidebar_and_reveals_one",
        "tests::windows::the_app_menu_group_lists_show_all_like_the_old_pane",
        "tests::windows::the_custom_clean_up_sheet_checks_and_saves_its_time",
        "tests::windows::the_profile_name_field_shows_and_renames_the_profile",
        "tests::windows::the_profile_name_saves_when_the_field_loses_focus",
        "window::page_overlays::tests::binary_and_latin1_link_files_open_like_the_old_app",
        "window::tests::browser_windows_enable_deep_color_only_for_the_new_tab_glow",
    },
}
SUMMARY = re.compile(
    r"^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; "
    r"(\d+) measured; (\d+) filtered out;",
    re.MULTILINE,
)


def invoke(command):
    print("+", *(str(part) for part in command[:12]), flush=True)
    subprocess.run(command, check=True, timeout=2400)


def capture(command, show=False):
    result = subprocess.run(command, text=True, stdout=subprocess.PIPE, timeout=2400)
    if show or result.returncode:
        print(result.stdout, end="", flush=True)
    result.check_returncode()
    return result.stdout


def owner(package, target, test):
    if (package, target) == ("gpui_platform", "attached_macos"):
        return "attached"
    if (package, target) in VISUAL:
        return "visual"
    if package == "ardia-app" and target == "ardia_app":
        if test.startswith("race_lab::"):
            return f"app-race-{1 + hashlib.sha256(test.encode()).digest()[0] % 4}"
        return "app-unit"
    if (package, target) in MACOS_TARGETS or test == "@harness":
        return "macos"
    if package == "ardia-engine" and test.startswith("macos::"):
        return "macos"
    if test in MACOS_CASES.get((package, target), ()):
        return "macos"
    for lane, packages in PORTABLE.items():
        if package in packages:
            return lane
    return "macos"


def inventory(binary, ignored=False):
    args = ["--list", "--format", "terse", "--color", "never"]
    if ignored:
        args.append("--ignored")
    lines = capture([binary, *args]).splitlines()
    if any(line.endswith(": benchmark") for line in lines):
        raise ValueError(f"{binary}: benchmarks need a separate test selection")
    return {line.removesuffix(": test") for line in lines if line.endswith(": test")}


def run_target(binary):
    package = os.environ["CARGO_PKG_NAME"]
    target = Path(binary).name.rsplit("-", 1)[0]
    lane = os.environ["GPUI_TEST_LANE"]
    with open("Cargo.toml", "rb") as manifest:
        custom = {
            test["name"] for test in tomllib.load(manifest).get("test", [])
            if test.get("harness") is False
        }
    key = f"{package}/{target}"
    if target in custom:
        cases, ignored = {"@harness"}, set()
    else:
        cases, ignored = inventory(binary), inventory(binary, ignored=True)
    if lane.startswith("app-integration-"):
        selected = cases
    else:
        selected = {
            case for case in cases if owner(package, target, case) == lane
            or (owner(package, target, case) == "macos" and lane in {"ui-native", "support-native"})
        }
    completed = selected - ignored
    if selected:
        if target in custom:
            invoke([binary])
        else:
            args = ["--format", "pretty", "--color", "never"]
            skipped = cases - selected
            if len(selected) < len(skipped):
                args += ["--exact", *sorted(selected)]
            elif skipped:
                args += ["--exact", *(arg for case in sorted(skipped) for arg in ("--skip", case))]
            log = capture([binary, *args], show=True)
            expected = (len(completed), 0, len(selected & ignored), 0, len(skipped))
            actual = [tuple(map(int, match)) for match in SUMMARY.findall(log)]
            if actual != [expected]:
                raise ValueError(f"{key}: expected libtest summary {expected}, got {actual}")
    record = {
        "expected": [f"{key}/{case}" for case in sorted(cases - ignored)],
        "ignored": [f"{key}/{case}" for case in sorted(ignored)],
        "passed": [f"{key}/{case}" for case in sorted(completed)],
    }
    path = Path(os.environ["GPUI_TEST_REPORTS"]) / f"{lane}-{package}-{target}.json"
    with path.open("x") as output:
        json.dump(record, output)


def package_flags(packages):
    flags = [arg for package in packages for arg in ("-p", package)]
    for package in packages:
        if package in {"ardia-state", "ardia-theme"}:
            flags += ["--features", f"{package}/test-hooks"]
    return flags


def integration_targets(package, *, custom=True):
    manifest = REPO / "crates" / package / "Cargo.toml"
    with manifest.open("rb") as stream:
        config = tomllib.load(stream)
    metadata = json.loads(capture(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1",
                                   "--manifest-path", str(manifest)]))
    targets = {
        target["name"]
        for item in metadata["packages"] if item["name"] == package
        for target in item["targets"] if "test" in target["kind"] and target["test"]
    }
    if not custom:
        targets -= {target["name"] for target in config.get("test", []) if target.get("harness") is False}
    return sorted(targets)


def test_flags(targets):
    return [flag for target in targets for flag in ("--test", target)]


def macos_targets(lane):
    if lane == "attached":
        return ["--test", "attached_macos"]
    if lane == "visual":
        return ["--test", "scale", "--test", "shots"]
    if lane == "ui-native":
        return ["--lib", "--bins", *test_flags(
            name for name in integration_targets("ardia-ui") if ("ardia-ui", name) not in VISUAL
        )]
    if lane.startswith("app-integration-"):
        index = int(lane[-1]) - 1
        targets = integration_targets("ardia-app")[index::3]
        return (["--bins"] if index == 0 else []) + test_flags(targets)
    if lane == "support-native":
        return ["--lib", "--bins", "--tests"]
    return ["--lib"]


def report(expected=(), ignored=(), passed=(), doctests=0, ignored_doctests=0):
    return dict(expected=sorted(expected), ignored=sorted(ignored), passed=sorted(passed),
                doctests=doctests, ignored_doctests=ignored_doctests)


def macos_run(lane, packages, scratch):
    if lane == "docs":
        log = capture(["cargo", "test", "--locked", "--no-fail-fast", *package_flags(packages), "--doc"], show=True)
        results = [tuple(map(int, match)) for match in SUMMARY.findall(log)]
        return report(doctests=sum(result[0] for result in results),
                      ignored_doctests=sum(result[2] for result in results))
    host = re.search(r"^host: (.+)$", capture(["rustc", "-vV"]), re.MULTILINE).group(1)
    if not host.endswith("-apple-darwin"):
        raise ValueError(f"{lane} requires macOS, got {host}")
    runner = json.dumps([sys.executable, str(Path(__file__).resolve()), "target"])
    command = ["cargo", "test", "--locked", "--no-fail-fast", *package_flags(packages),
               *macos_targets(lane), "--config", f"target.{host}.runner={runner}"]
    env = {**os.environ, "GPUI_TEST_LANE": lane, "GPUI_TEST_REPORTS": str(scratch)}
    if lane == "app-unit":
        compiled = capture([*command, "--no-run", "--message-format=json-render-diagnostics"])
        builds = [
            message for message in map(json.loads, compiled.splitlines())
            if message["reason"] == "build-script-executed"
            and ("/ardia-app#" in message["package_id"] or "#ardia-app@" in message["package_id"])
        ]
        if not builds or any("translate_shim" not in build["cfgs"] for build in builds):
            raise ValueError("ardia-app must build and link the translation shim on macOS")
    subprocess.run(command, check=True, timeout=2400, env=env)
    results = [json.loads(path.read_text()) for path in scratch.glob("*.json")]
    if not results:
        raise ValueError(f"{lane}: no test binaries reported")
    return report(**{
        field: {name for result in results for name in result[field]}
        for field in ("expected", "ignored", "passed")
    })


def portable_run(lane, packages, scratch):
    flags = ["--locked", *package_flags(packages), "--lib", "--bins"]
    flags += test_flags(sorted({name for package in packages for name in integration_targets(package, custom=False)}))
    tests = json.loads(capture(["cargo", "nextest", "list", *flags, "--message-format", "json"]))
    expected, ignored, selected, filters, identities = set(), set(), set(), [], {}
    for binary_id, suite in tests["rust-suites"].items():
        package, target = suite["package-name"], suite["binary-name"]
        for test, details in suite["testcases"].items():
            name = f"{package}/{target}/{test}"
            identities[binary_id, test] = name
            if details["ignored"]:
                ignored.add(name)
            else:
                expected.add(name)
                if owner(package, target, test) == lane:
                    selected.add(name)
                else:
                    filters.append(f"(binary_id(={binary_id}) & test(={test}))")
    junit = scratch / "junit.xml"
    config = scratch / "nextest.toml"
    config.write_text(f"[profile.ci.junit]\npath = {json.dumps(str(junit))}\n")
    command = ["cargo", "nextest", "run", *flags, "--config-file", str(config),
               "--profile", "ci", "--no-fail-fast", "--status-level", "fail", "--no-tests", "fail"]
    if filters:
        command += ["-E", "!(" + " | ".join(filters) + ")"]
    invoke(command)
    passed = {
        identities[case.attrib["classname"], case.attrib["name"]]
        for case in ET.parse(junit).iter("testcase")
        if case.find("failure") is None and case.find("error") is None and case.find("skipped") is None
    }
    if passed != selected:
        raise ValueError(f"{lane}: missing {sorted(selected - passed)}, unexpected {sorted(passed - selected)}")
    return report(expected, ignored, passed)


def run_workflow(lane, packages, output):
    with tempfile.TemporaryDirectory(prefix="gpui-tests-") as directory:
        run = portable_run if lane in PORTABLE else macos_run
        result = run(lane, packages, Path(directory))
    print(f"==> {lane}: {len(result['passed'])} passed, {len(result['ignored'])} listed as ignored, "
          f"{result['doctests']} doctests passed, {result['ignored_doctests']} doctests ignored", flush=True)
    output.write_text(json.dumps(result, indent=2) + "\n")


def verify(directory, lanes):
    reports = {lane: json.loads((directory / f"{lane}.json").read_text()) for lane in lanes}
    portable = set(lanes) & PORTABLE.keys()
    native = {test for lane in reports.keys() - portable for test in reports[lane]["expected"]}
    native |= {f"{package}/{target}/@harness" for package, target in VISUAL
               if ("attached" if package == "gpui_platform" else "visual") in reports}
    required = native | {test for lane in portable for test in reports[lane]["expected"]}
    passed = set()
    for lane, report in reports.items():
        results = set(report["passed"])
        overlap = results & passed
        if overlap:
            raise ValueError(f"{lane}: duplicate results: {sorted(overlap)}")
        passed |= results
        harnesses = sum(test.endswith("/@harness") for test in results)
        print(f"{lane}: {len(results) - harnesses} libtests, {report['doctests']} doctests, "
              f"{harnesses} standalone harnesses")
    if required != passed:
        raise ValueError(f"missing: {sorted(required - passed)}; unexpected: {sorted(passed - required)}")
    doctests = sum(report["doctests"] for report in reports.values())
    ignored = {test for report in reports.values() for test in report["ignored"]} - passed
    ignored_doctests = sum(report["ignored_doctests"] for report in reports.values())
    print(f"Coverage: {len(passed) + doctests}/{len(required) + doctests} passed, "
          f"{len(ignored) + ignored_doctests} ignored by the tests")
    offloaded = len(
        native & {test for lane in portable for test in reports[lane]["passed"]}
    )
    print(f"macOS inventory: {len(native) + doctests}; run on Linux: {offloaded}")


def main():
    parser = argparse.ArgumentParser()
    subparsers = parser.add_subparsers(dest="command", required=True)
    target = subparsers.add_parser("target")
    target.add_argument("binary")
    run = subparsers.add_parser("run")
    run.add_argument("lane")
    run.add_argument("report", type=Path)
    run.add_argument("--crates", required=True)
    coverage = subparsers.add_parser("verify")
    coverage.add_argument("directory", type=Path)
    coverage.add_argument("--lanes", required=True)
    args = parser.parse_args()
    if args.command == "target":
        run_target(args.binary)
    elif args.command == "run":
        os.chdir(REPO)
        run_workflow(args.lane, args.crates.split(","), args.report.resolve())
    else:
        verify(args.directory, json.loads(args.lanes))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"GPUI tests: {error}")
