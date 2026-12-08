import pathlib
import shutil
import subprocess
import tempfile
import unittest


TESTS = pathlib.Path(__file__).resolve().parent
ROOT = TESTS.parent
STUBS = TESTS / "cli_media_lean"
ARDIACORE = ROOT.parents[4] / "ardiacore" / "src"
PRESENTATION_PATCH = ROOT.parents[4] / "patches" / "chromium-widget-presentation-callback.patch"
POPUP_PATCH = ROOT.parents[4] / "patches" / "chromium-copy-popup-output-scale.patch"
SANITIZED = [
    "clang++",
    "-std=c++20",
    "-Wall",
    "-Wextra",
    "-Werror",
    "-Wno-unused-parameter",
    "-Wno-unused-private-field",
    "-g",
    "-O2",
    "-fsanitize=address,undefined",
    "-fno-sanitize-recover=all",
    "-fno-omit-frame-pointer",
]


def function_from_patch(patch, signature):
    lines = patch.read_text().splitlines()
    body = []
    for line in lines[lines.index(signature) :]:
        if line.startswith("-"):
            continue
        body.append(line[1:])
        if line[1:] == "}":
            return "\n".join(body) + "\n"
    raise ValueError(f"{signature} never closes in {patch.name}")


def presentation_reply_from_patch():
    return function_from_patch(PRESENTATION_PATCH, "+void ReportForcedRedrawPresentation(")


def popup_offset_from_patch():
    return "".join(
        function_from_patch(POPUP_PATCH, signature)
        for signature in (
            "+gfx::Vector2dF ArdiaSecondaryCopyScale(const gfx::Rect& source_dips,",
            "+gfx::Vector2d ArdiaSecondaryCopyOffset(const gfx::Rect& source_dips,",
            "+gfx::RectF ArdiaSecondaryDestRect(const gfx::Rect& source_dips,",
        )
    )


def build_and_run(test, sources, includes, passed):
    with tempfile.TemporaryDirectory(prefix="ardia-cli-media-lean-") as directory:
        executable = pathlib.Path(directory) / "scenarios"
        generated = pathlib.Path(directory) / "generated"
        generated.mkdir()
        (generated / "widget_base_presentation_reply_from_patch.inc").write_text(presentation_reply_from_patch())
        (generated / "rwhv_secondary_copy_offset_from_patch.inc").write_text(popup_offset_from_patch())
        flags = [flag for include in [*includes, generated] for flag in ("-I", str(include))]
        compiled = subprocess.run(
            [*SANITIZED, *flags, *map(str, sources), "-o", str(executable)],
            capture_output=True,
            text=True,
            timeout=180,
        )
        test.assertEqual(compiled.returncode, 0, compiled.stderr)
        result = subprocess.run([str(executable)], capture_output=True, text=True, timeout=60)
        test.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        test.assertIn(passed, result.stdout)


@unittest.skipUnless(shutil.which("clang++"), "clang++ is required")
class CliMediaLeanTests(unittest.TestCase):
    def test_screenshot_fast_paths_compile_and_pass_under_sanitizers(self):
        build_and_run(
            self,
            [
                ROOT / "ac_cli_screenshot.cc",
                ROOT / "ac_cli_screenshot_args.cc",
                ROOT / "ac_cli_screenshot_budget.cc",
                ROOT / "ac_cli_screenshot_encode.cc",
                ROOT / "ac_cli_screenshot_frames.cc",
                ROOT / "ac_cli_screenshot_som.cc",
                ROOT / "ac_cli_devtools_sessions.cc",
                STUBS / "scenarios.cc",
                STUBS / "screenshot_budget_scenarios.cc",
            ],
            [STUBS, ROOT.parents[2]],
            "cli media lean scenarios passed",
        )

    def test_lean_mode_leases_respect_tab_and_frame_policy_under_sanitizers(self):
        build_and_run(
            self,
            [ROOT / "ac_cli_lean_mode.cc", STUBS / "lean_mode_scenarios.cc"],
            [STUBS, ROOT.parents[2]],
            "lean mode scenarios passed",
        )

    def test_popup_lands_where_viz_copies_it_under_clip_and_max_edge(self):
        build_and_run(
            self,
            [STUBS / "popup_copy_offset_scenarios.cc"],
            [],
            "popup copy offset scenarios passed",
        )

    def test_page_script_report_waits_for_commit_and_clears_on_release(self):
        build_and_run(
            self,
            [STUBS / "page_script_report_scenarios.cc"],
            [ARDIACORE, STUBS, ROOT.parents[2]],
            "page script report scenarios passed",
        )


if __name__ == "__main__":
    unittest.main()
