import argparse
from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
try:
    import tomllib
except ImportError:
    tomllib = None
import xml.etree.ElementTree as ET

REPO = Path(__file__).resolve().parents[2]
SUMMARY = re.compile(
    r"^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored; "
    r"(\d+) measured; (\d+) filtered out;",
    re.MULTILINE,
)
MACOS_CFG_ATTR = re.compile(r'#(!?)\[cfg\((?!not\()[^\]]*target_os\s*=\s*"macos"[^\]]*\)\]')
MOD_DECL = re.compile(
    r'#\[cfg\((?!not\()[^\]]*target_os\s*=\s*"macos"[^\]]*\)\]\s*'
    r'(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*([;{])'
)
PATH_MOD_DECL = re.compile(
    r'#\[path\s*=\s*"([^"]+)"\]\s*'
    r'(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*;'
)
TEST_FN = re.compile(
    r'((?:#\[[^\]]*\]\s*)+)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)\s*\('
)
TEST_ATTR = re.compile(r'#\[(?:gpui::)?test\b')
MACOS_HARNESSES = {
    "ardia-app": (
        "applescript_main_thread",
        "hosted_input",
        "native_windows",
        "quit_question_attached",
        "webkit_exit_teardown",
        "webkit_native",
        "webkit_tab_stores",
    ),
    "ardia-engine": (
        "appkit_main_thread",
        "framework_load",
    ),
    "ardia-ui": ("scale", "shots"),
}
NON_MACOS_HARNESSES = {
    "ardia-app": frozenset({"refusal_dialog_attached"}),
    "ardia-app-host": frozenset({"fake_engine"}),
}
LINUX_HARNESSES = (
    ("gpui_platform", "attached_linux"),
    ("ardia-app", "refusal_dialog_attached"),
    ("ardia-app-host", "fake_engine"),
)
WINDOWS_HARNESSES = (
    ("gpui_platform", "attached_windows"),
    ("ardia-app", "refusal_dialog_attached"),
    ("ardia-app-host", "fake_engine"),
)
MACOS_HEADLESS_HARNESSES = frozenset({("ardia-ui", "scale"), ("ardia-ui", "shots")})
MACOS_OWN_LANE_HARNESSES = frozenset({("ardia-app", "webkit_native"), ("ardia-app", "webkit_tab_stores")})
MACOS_SCALE_PARTS = ("owner", "auto-hiding-sidebar", "tabs-on-top")
WINDOWS_RACE_LAB_PREFIX = "race_lab::"
WINDOWS_RACE_LAB_THREADS = 2
LIBTEST_CHUNK_TESTS = 24
LIBTEST_RACE_CHUNK_TESTS = 4
LIBTEST_CHUNK_CHARS = 12000
LIBTEST_STARTED = re.compile(r"^test (\S+)(?: - [a-z ]+)? \.\.\. ", re.MULTILINE)
LIBTEST_OUTCOME = re.compile(r"^test (\S+)(?: - [a-z ]+)? \.\.\. (ok|FAILED|ignored)\b", re.MULTILINE)
UTF8_OUTPUT = {"encoding": "utf-8", "errors": "replace"}
LIBTEST_LIST_SUMMARY = re.compile(r"^(\d+) tests?, \d+ benchmarks?$", re.MULTILINE)
MACOS_ATTACHED_HARNESSES = frozenset({("gpui_platform", "attached_macos")})


def expected_macos_harnesses(packages, *, run_visual=False, run_attached=False, root=REPO):
    harnesses = []
    for package in packages:
        known = set(MACOS_HARNESSES.get(package, ())) | set(NON_MACOS_HARNESSES.get(package, ()))
        if package == "gpui_platform":
            known |= {"attached_macos", "attached_linux", "attached_windows"}
        actual = manifest_custom_harnesses(package, root=root)
        unknown = sorted(actual - known)
        if unknown:
            raise ValueError(f"{package} has unclassified harness=false test(s): {unknown}")
        missing = sorted(set(MACOS_HARNESSES.get(package, ())) - actual)
        if missing:
            raise ValueError(f"{package} is missing declared macOS harness(es): {missing}")
    if "ardia-app" in packages:
        harnesses += [("ardia-app", name) for name in MACOS_HARNESSES["ardia-app"]]
    if "ardia-engine" in packages:
        harnesses += [("ardia-engine", name) for name in MACOS_HARNESSES["ardia-engine"]]
    if run_visual and "ardia-ui" in packages:
        harnesses += [("ardia-ui", name) for name in MACOS_HARNESSES["ardia-ui"]]
    if run_attached:
        harnesses.append(("gpui_platform", "attached_macos"))
    return harnesses


def invoke(command):
    print("+", *(str(part) for part in command[:12]), flush=True)
    subprocess.run(command, check=True, timeout=2400)


def capture(command, show=False):
    result = subprocess.run(command, text=True, stdout=subprocess.PIPE, timeout=2400)
    if show or result.returncode:
        print(result.stdout, end="", flush=True)
    result.check_returncode()
    return result.stdout


def package_flags(packages, harnesses=()):
    build_packages = sorted(set(packages) | {pkg for pkg, _ in harnesses})
    flags = [arg for package in build_packages for arg in ("-p", package)]
    for package in ("ardia-state", "ardia-theme"):
        if package in build_packages:
            flags += ["--features", f"{package}/test-hooks"]
    harness_set = set(harnesses)
    if ("ardia-app", "refusal_dialog_attached") in harness_set:
        flags += ["--features", "ardia-app/attached-harness"]
    if ("gpui_platform", "attached_linux") in harness_set:
        flags += ["--features", "gpui_platform/x11"]
    return flags


def workspace_manifest_names():
    metadata = json.loads(capture([
        "cargo", "metadata", "--locked", "--no-deps", "--format-version", "1",
    ]))
    return {
        Path(item["manifest_path"]).resolve(): item["name"]
        for item in metadata["packages"]
    }


def cargo_profile_flags():
    if os.environ.get("CARGO_PROFILE_TEST_OPT_LEVEL") == "0":
        return [
            "--config", "profile.test.package.gpui.opt-level=1",
            "--config", "profile.test.package.ardia-ui.opt-level=1",
        ]
    return []


def build_all_tests(flags, expected_harnesses=(), *, require_translate_shim=False):
    command = [
        "cargo", "test", "--locked", "--no-run",
        *cargo_profile_flags(),
        "--message-format=json-render-diagnostics",
        *flags, "--lib", "--bins", "--tests",
    ]
    print("+", *(str(part) for part in command[:14]), flush=True)
    raw = capture(command)
    manifest_names = workspace_manifest_names()
    harnesses = {}
    standard = []
    translate_builds = []
    for line in raw.splitlines():
        try:
            message = json.loads(line)
        except ValueError:
            continue
        reason = message.get("reason")
        if reason == "build-script-executed":
            package_id = message.get("package_id", "").replace("\\", "/")
            if "/ardia-app#" in package_id or "#ardia-app@" in package_id:
                translate_builds.append(message)
        elif reason == "compiler-artifact" and message.get("executable"):
            profile = message.get("profile") or {}
            target = message.get("target") or {}
            if not profile.get("test"):
                continue
            manifest = Path(message["manifest_path"]).resolve()
            pkg_name = manifest_names.get(manifest)
            if not pkg_name:
                continue
            exe = Path(message["executable"])
            kinds = tuple(target.get("kind", ()))
            if "test" in kinds:
                harnesses[(pkg_name, target["name"])] = (exe, manifest.parent)
            standard.append((pkg_name, target["name"], kinds, exe, manifest.parent))
    if require_translate_shim:
        if not translate_builds or any("translate_shim" not in build.get("cfgs", ()) for build in translate_builds):
            raise ValueError("ardia-app must build and link the translation shim on macOS")
    missing = [pair for pair in expected_harnesses if pair not in harnesses]
    if missing:
        raise ValueError(f"compiled test build omitted harness binary: {missing}")
    return harnesses, standard


def run_logged(command, *, cwd, env, timeout=2400):
    with tempfile.TemporaryFile() as log:
        finished = subprocess.run(command, cwd=cwd, env=env, stdout=log, stderr=subprocess.STDOUT, timeout=timeout)
        log.seek(0)
        return finished.returncode, log.read().decode(**UTF8_OUTPUT)


def run_harness_binary(exe, manifest_dir, *, xvfb_display=None, capture_output=False, env_extra=None):
    env = os.environ.copy()
    env["CARGO_MANIFEST_DIR"] = str(manifest_dir)
    env.update(env_extra or {})
    command = [str(exe)]
    if xvfb_display is not None:
        env["GPUI_ATTACHED_REQUIRE_DISPLAY"] = "1"
        command = ["xvfb-run", "-n", str(xvfb_display), "-s", "-screen 0 1280x1024x24", *command]
    if not capture_output:
        print("+", *command, flush=True)
        subprocess.run(command, cwd=manifest_dir, env=env, check=True, timeout=2400)
        return ""
    returncode, output = run_logged(command, cwd=manifest_dir, env=env)
    if returncode != 0:
        raise ValueError(f"harness {exe.name} failed (exit {returncode}):\n{output}")
    return f"+ {' '.join(command)}\n{output}"


TOML_HELPER = (
    "import json, sys, tomllib; "
    "json.dump(tomllib.loads(sys.stdin.read()).get('test', []), sys.stdout, default=str)"
)
TOML_CMD = None


def resolve_tomllib_cmd():
    global TOML_CMD
    if TOML_CMD is not None:
        return TOML_CMD
    seen = set()
    candidates = []
    for name in (
        sys.executable,
        "python3",
        "python3.14",
        "python3.13",
        "python3.12",
        "python3.11",
        "/opt/homebrew/bin/python3",
        "/usr/local/bin/python3",
    ):
        exe = name if name and os.path.sep in name and os.access(name, os.X_OK) else shutil.which(name)
        if exe and exe not in seen:
            seen.add(exe)
            candidates.append([exe, "-I", "-c", TOML_HELPER])
    if uv := shutil.which("uv"):
        candidates.append([
            uv, "run", "--no-project", "--offline", "--python", ">=3.11",
            "python", "-I", "-c", TOML_HELPER,
        ])
    for cmd in candidates:
        try:
            probe = subprocess.run(cmd, input="", text=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        except OSError:
            continue
        if probe.returncode == 0:
            TOML_CMD = cmd
            return cmd
    raise ValueError("parsing Cargo.toml requires Python 3.11+ (tomllib)")


def parse_toml_test_entries(text):
    if tomllib is not None:
        return tomllib.loads(text).get("test", [])
    result = subprocess.run(
        resolve_tomllib_cmd(), input=text, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    )
    if result.returncode != 0:
        raise ValueError(f"failed to parse Cargo.toml via tomllib: {result.stderr.strip()}")
    return json.loads(result.stdout)


def package_dir(package, root=REPO):
    vendored = root / "third_party" / "gpui" / package
    return vendored if vendored.is_dir() else root / "crates" / package


def manifest_custom_harnesses(package, root=REPO):
    manifest = package_dir(package, root) / "Cargo.toml"
    if not manifest.exists():
        return set()
    return {
        entry["name"]
        for entry in parse_toml_test_entries(manifest.read_text(encoding="utf-8"))
        if entry.get("harness") is False and "name" in entry
    }


INLINE_MOD_DECL = re.compile(r'\b(?:pub(?:\([^)]*\))?\s+)?mod\s+([A-Za-z0-9_]+)\s*\{')


def skip_rust_non_code(text, idx):
    length = len(text)
    if text.startswith("//", idx):
        nl = text.find("\n", idx + 2)
        return length if nl == -1 else nl + 1
    if text.startswith("/*", idx):
        idx += 2
        nest = 1
        while idx < length and nest > 0:
            if text.startswith("/*", idx):
                nest += 1
                idx += 2
            elif text.startswith("*/", idx):
                nest -= 1
                idx += 2
            else:
                idx += 1
        return idx
    if text[idx] in {"r", "b"}:
        pos = idx + 1
        if text[idx] == "b" and pos < length and text[pos] == "r":
            pos += 1
        if text[idx] == "r" or pos > idx + 1:
            hashes = 0
            while pos < length and text[pos] == "#":
                hashes += 1
                pos += 1
            if pos < length and text[pos] == '"':
                closing = '"' + ("#" * hashes)
                end = text.find(closing, pos + 1)
                return length if end == -1 else end + len(closing)
        elif pos < length and text[pos] == '"':
            idx = pos
    if text[idx] == '"':
        idx += 1
        while idx < length:
            if text[idx] == "\\":
                idx += 2
            elif text[idx] == '"':
                return idx + 1
            else:
                idx += 1
        return length
    if text[idx] == "'" and idx + 1 < length:
        if text[idx + 1] == "\\":
            end = text.find("'", idx + 2)
            if end != -1 and end - idx <= 12:
                return end + 1
        elif idx + 2 < length and text[idx + 2] == "'" and text[idx + 1] != "'":
            return idx + 3
    return None


def brace_end(text, open_pos):
    depth = 0
    idx = open_pos
    length = len(text)
    while idx < length:
        skipped = skip_rust_non_code(text, idx)
        if skipped is not None:
            idx = skipped
            continue
        ch = text[idx]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return idx + 1
        idx += 1
    return length


def brace_body(text, open_pos):
    return text[open_pos:brace_end(text, open_pos)]


def inline_mod_spans(text):
    spans = []
    for match in INLINE_MOD_DECL.finditer(text):
        open_pos = match.end() - 1
        spans.append((open_pos, brace_end(text, open_pos), match.group(1)))
    return spans


def enclosing_mod_prefix(base_mod, spans, pos):
    parts = [base_mod] if base_mod else []
    for start, end, name in spans:
        if start < pos < end:
            parts.append(name)
    return "::".join(parts)


def module_prefix_for(root, filepath):
    rel = filepath.relative_to(root).with_suffix("")
    parts = list(rel.parts)
    if parts and parts[-1] in {"mod", "lib", "main"}:
        parts = parts[:-1]
    return "::".join(parts)


def resolve_mod_prefixes(root, files):
    prefixes = {filepath.resolve(): module_prefix_for(root, filepath) for filepath in files}
    edges = []
    for filepath in files:
        text = filepath.read_text(encoding="utf-8")
        if "#[path" not in text:
            continue
        owner = filepath.resolve()
        for match in PATH_MOD_DECL.finditer(text):
            rel, name = match.group(1), match.group(2)
            candidate = (filepath.parent / rel).resolve()
            if not candidate.exists():
                alt = (filepath.parent / filepath.stem / rel).resolve()
                if alt.exists():
                    candidate = alt
            if candidate in prefixes:
                edges.append((owner, candidate, name))
    for _ in range(len(edges) + 1):
        changed = False
        for owner, target, name in edges:
            parent = prefixes[owner]
            mapped = f"{parent}::{name}" if parent else name
            if prefixes[target] != mapped:
                prefixes[target] = mapped
                changed = True
        if not changed:
            break
    return prefixes


def scan_macos_source_tree(root):
    prefixes = set()
    direct_tests = set()
    if not root.exists():
        return prefixes, direct_tests
    files = sorted(root.rglob("*.rs"))
    mod_prefixes = resolve_mod_prefixes(root, files)
    for filepath in files:
        text = filepath.read_text(encoding="utf-8")
        if 'target_os = "macos"' not in text:
            continue
        base_mod = mod_prefixes[filepath.resolve()]
        spans = inline_mod_spans(text)
        for match in MACOS_CFG_ATTR.finditer(text):
            if match.group(1) == "!":
                prefixes.add(f"{base_mod}::" if base_mod else "")
                break
        for match in MOD_DECL.finditer(text):
            name = match.group(1)
            owner = enclosing_mod_prefix(base_mod, spans, match.start())
            sub = f"{owner}::{name}::" if owner else f"{name}::"
            prefixes.add(sub)
        if 'cfg!(target_os = "macos")' in text and "macro_rules!" in text:
            prefixes.add(f"{base_mod}::" if base_mod else "")
        for match in TEST_FN.finditer(text):
            attrs, fn_name = match.group(1), match.group(2)
            if not TEST_ATTR.search(attrs):
                continue
            owner = enclosing_mod_prefix(base_mod, spans, match.start())
            if MACOS_CFG_ATTR.search(attrs):
                direct_tests.add((owner, fn_name))
                continue
            open_pos = text.find("{", match.end())
            if open_pos != -1 and 'target_os = "macos"' in brace_body(text, open_pos):
                direct_tests.add((owner, fn_name))
    return prefixes, direct_tests


def discover_macos_selectors(package, root=REPO):
    crate_dir = package_dir(package, root)
    src_prefixes, src_tests = scan_macos_source_tree(crate_dir / "src")
    targets = {package.replace("-", "_"): (src_prefixes, src_tests)}
    tests_dir = crate_dir / "tests"
    if tests_dir.exists():
        for entry in sorted(tests_dir.iterdir()):
            if entry.is_dir() and (entry / "main.rs").exists():
                targets[entry.name] = scan_macos_source_tree(entry)
            elif entry.is_file() and entry.suffix == ".rs":
                text = entry.read_text(encoding="utf-8")
                if 'target_os = "macos"' in text:
                    targets[entry.stem] = ({""}, set())
    return targets


def is_macos_selected(target_selectors, target, test_name):
    if target not in target_selectors:
        return False
    prefixes, direct_tests = target_selectors[target]
    if "" in prefixes:
        return True
    if any(test_name.startswith(prefix) for prefix in prefixes):
        return True
    leaf = test_name.rsplit("::", 1)[-1]
    for base_mod, fn_name in direct_tests:
        if leaf != fn_name:
            continue
        if not base_mod or test_name == fn_name or test_name.startswith(base_mod + "::"):
            return True
    return False


def standard_nextest_filter(packages, *, root=REPO):
    pkg_expr = " | ".join(f"package(={pkg})" for pkg in sorted(set(packages)))
    excluded = sorted({
        f"{pkg}::{target}"
        for pkg in packages
        for target in manifest_custom_harnesses(pkg, root=root)
    })
    if excluded:
        excl_expr = " | ".join(f"binary_id(={bid})" for bid in excluded)
        return f"({pkg_expr}) - ({excl_expr})"
    return pkg_expr


def list_nextest(flags, allowed_packages=None, custom_harnesses=(), filter_expr=None):
    command = ["cargo", "nextest", "list", *cargo_profile_flags(), *flags, "--message-format", "json"]
    if filter_expr:
        command += ["-E", filter_expr]
    data = json.loads(capture(command))
    expected, ignored, identities = set(), set(), {}
    allowed_binaries = []
    custom_set = set(custom_harnesses)
    for binary_id, suite in data["rust-suites"].items():
        package, target = suite["package-name"], suite["binary-name"]
        if allowed_packages is not None and package not in allowed_packages:
            continue
        if (package, target) in custom_set:
            continue
        allowed_binaries.append(binary_id)
        for test, details in suite["testcases"].items():
            name = f"{package}/{target}/{test}"
            identities[binary_id, test] = name
            if details["ignored"]:
                ignored.add(name)
            else:
                expected.add(name)
    return data, expected, ignored, identities, sorted(allowed_binaries)


def nextest_config(junit, *, serial_bundle_script=False):
    parts = [f"[profile.ci.junit]\npath = {json.dumps(str(junit))}\n"]
    if serial_bundle_script:
        parts.append(
            "[test-groups.serial-bundle-script]\n"
            "max-threads = 1\n\n"
            "[[profile.ci.overrides]]\n"
            'filter = "test(bundle_script::)"\n'
            'test-group = "serial-bundle-script"\n'
        )
    return "\n".join(parts)


def run_nextest(flags, identities, scratch, expr=None, *, serial_bundle_script=False):
    junit = scratch / "junit.xml"
    config = scratch / "nextest.toml"
    config.write_text(nextest_config(junit, serial_bundle_script=serial_bundle_script))
    command = [
        "cargo", "nextest", "run", *cargo_profile_flags(), *flags,
        "--config-file", str(config),
        "--profile", "ci",
        "--no-fail-fast",
        "--status-level", "fail",
        "--no-tests", "fail",
    ]
    if expr:
        command += ["-E", expr]
    invoke(command)
    return {
        identities[case.attrib["classname"], case.attrib["name"]]
        for case in ET.parse(junit).iter("testcase")
        if case.find("failure") is None and case.find("error") is None and case.find("skipped") is None
    }


def binary_filter_expr(data, allowed_binaries):
    if len(allowed_binaries) == len(data["rust-suites"]):
        return None
    return " | ".join(f"binary_id(={bid})" for bid in allowed_binaries)


def report(expected=(), ignored=(), passed=(), doctests=0, ignored_doctests=0):
    return {
        "expected": sorted(expected),
        "ignored": sorted(ignored),
        "passed": sorted(passed),
        "doctests": doctests,
        "ignored_doctests": ignored_doctests,
    }


def run_doctests(pkg_flags):
    doc_log = capture(["cargo", "test", "--locked", "--no-fail-fast", *cargo_profile_flags(), *pkg_flags, "--doc"], show=True)
    doc_results = [tuple(map(int, match)) for match in SUMMARY.findall(doc_log)]
    return sum(row[0] for row in doc_results), sum(row[2] for row in doc_results)


def run_lane(jobs):
    return "".join(job() for job in jobs)


def run_lanes(lanes, *, beside=None):
    lanes = [lane for lane in lanes if lane]
    if not lanes and beside is None:
        return None
    with ThreadPoolExecutor(max_workers=len(lanes) + 1) as pool:
        beside_future = pool.submit(beside) if beside is not None else None
        futures = [pool.submit(run_lane, lane) for lane in lanes]
        errors = []
        for future in futures:
            try:
                print(future.result(), end="", flush=True)
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                errors.append(error)
        result = None
        if beside_future is not None:
            try:
                result = beside_future.result()
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                errors.append(error)
    if errors:
        raise ValueError("\n".join(str(error) for error in errors))
    return result


def harness_job(executables, pair, **options):
    exe, manifest_dir = executables[pair]
    return lambda: run_harness_binary(exe, manifest_dir, capture_output=True, **options)


def run_portable(platform, packages, harnesses):
    pkg_flags = package_flags(packages, harnesses)
    flags = ["--locked", *pkg_flags, "--lib", "--bins", "--tests"]
    executables, _ = build_all_tests(pkg_flags, harnesses)
    base_filter = standard_nextest_filter(packages)
    _, expected, ignored, identities, _ = list_nextest(
        flags, allowed_packages=set(packages), custom_harnesses=harnesses, filter_expr=base_filter,
    )
    with tempfile.TemporaryDirectory(prefix=f"gpui-{platform}-") as tmp:
        passed = run_nextest(flags, identities, Path(tmp), expr=base_filter) if expected else set()
    if passed != expected:
        raise ValueError(f"{platform}: missing {sorted(expected - passed)}, unexpected {sorted(passed - expected)}")
    return pkg_flags, executables, expected, ignored, passed


class LibtestJob:
    def __init__(self, package, target, exe, manifest_dir, names, race=False):
        self.package = package
        self.target = target
        self.exe = exe
        self.manifest_dir = manifest_dir
        self.names = names
        self.race = race

    def identity(self, name):
        return f"{self.package}/{self.target}/{name}"


def libtest_env(manifest_dir):
    env = os.environ.copy()
    env["CARGO_MANIFEST_DIR"] = str(manifest_dir)
    return env


def list_libtests(exe, manifest_dir, *, ignored=False):
    command = [str(exe), "--list", *(["--ignored"] if ignored else [])]
    result = subprocess.run(
        command, cwd=manifest_dir, env=libtest_env(manifest_dir), **UTF8_OUTPUT,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=600,
    )
    if result.returncode != 0:
        raise ValueError(f"listing {exe.name} failed (exit {result.returncode}):\n{result.stdout}")
    names = [line[:-len(": test")] for line in result.stdout.splitlines() if line.endswith(": test")]
    summary = LIBTEST_LIST_SUMMARY.findall(result.stdout)
    if len(summary) != 1 or int(summary[0]) != len(names):
        raise ValueError(
            f"could not read the test list of {exe.name}: read {len(names)} name(s), "
            f"libtest summary {summary or 'missing'}:\n{result.stdout}"
        )
    return names


def libtest_chunks(names, size, max_chars=LIBTEST_CHUNK_CHARS):
    if not names:
        return []
    count = max(1, -(-len(names) // size))
    while True:
        chunks = [names[start::count] for start in range(count)]
        if all(sum(len(name) + 3 for name in chunk) <= max_chars for chunk in chunks) or count >= len(names):
            return [chunk for chunk in chunks if chunk]
        count += 1


def windows_libtest_jobs(standard, packages):
    allowed = set(packages)
    custom = {(pkg, target) for pkg in packages for target in manifest_custom_harnesses(pkg)}
    jobs, expected, ignored = [], set(), set()
    runnable = 0
    for pkg, target, kinds, exe, manifest_dir in standard:
        if pkg not in allowed or ("test" in kinds and (pkg, target) in custom):
            continue
        runnable += 1
        skipped = set(list_libtests(exe, manifest_dir, ignored=True))
        names = [name for name in list_libtests(exe, manifest_dir) if name not in skipped]
        ignored |= {f"{pkg}/{target}/{name}" for name in skipped}
        expected |= {f"{pkg}/{target}/{name}" for name in names}
        race = [name for name in names if pkg == "ardia-app" and "lib" in kinds and name.startswith(WINDOWS_RACE_LAB_PREFIX)]
        racing = set(race)
        rest = [name for name in names if name not in racing]
        jobs += [
            LibtestJob(pkg, target, exe, manifest_dir, chunk, race=True)
            for chunk in libtest_chunks(race, LIBTEST_RACE_CHUNK_TESTS)
        ]
        jobs += [LibtestJob(pkg, target, exe, manifest_dir, chunk) for chunk in libtest_chunks(rest, LIBTEST_CHUNK_TESTS)]
    if not expected:
        raise ValueError(
            f"windows: zero tests listed across {runnable} test binaries of {', '.join(sorted(allowed))}"
        )
    return jobs, expected, ignored


def run_libtest_job(job):
    command = [str(job.exe), "--exact", "--test-threads=1", *job.names]
    returncode, output = run_logged(command, cwd=job.manifest_dir, env=libtest_env(job.manifest_dir))
    names = set(job.names)
    summaries = [tuple(map(int, row)) for row in SUMMARY.findall(output)]
    started = set(LIBTEST_STARTED.findall(output))
    if (
        returncode == 0
        and len(summaries) == 1
        and summaries[0][:3] == (len(names), 0, 0)
        and started == names
    ):
        return {job.identity(name) for name in names}
    reported = {name for name, outcome in LIBTEST_OUTCOME.findall(output) if outcome == "ok"}
    missing = sorted(names - reported)
    summary = f"{summaries[0][0]} of {len(names)} passed" if len(summaries) == 1 else "no single libtest summary"
    raise ValueError(
        f"{job.package}/{job.target}: exit {returncode}, {summary}, not seen passing {missing}:\n{output}"
    )


def run_libtest_jobs(jobs, *, workers, race_limit, run_job=None):
    run_job = run_job or run_libtest_job
    pending = sorted(jobs, key=lambda job: not job.race)
    ready = threading.Condition()
    running_races = [0]
    passed, failures = set(), []
    total, done = len(pending), [0]

    def take():
        with ready:
            while pending:
                for index, job in enumerate(pending):
                    if not job.race or running_races[0] < race_limit:
                        del pending[index]
                        running_races[0] += job.race
                        return job
                ready.wait()
            return None

    def work():
        while True:
            job = take()
            if job is None:
                return
            started = time.monotonic()
            outcome = "ok"
            try:
                names = run_job(job)
            except (OSError, ValueError, subprocess.SubprocessError) as error:
                outcome = "FAILED"
                with ready:
                    failures.append(str(error))
            else:
                with ready:
                    passed.update(names)
            finally:
                with ready:
                    running_races[0] -= job.race
                    done[0] += 1
                    print(
                        f"[{done[0]}/{total}] {outcome} {job.package}/{job.target} "
                        f"{len(job.names)} test(s) in {time.monotonic() - started:.1f}s",
                        flush=True,
                    )
                    ready.notify_all()

    threads = [threading.Thread(target=work) for _ in range(max(1, workers))]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    if failures:
        raise ValueError("\n".join(failures))
    return passed


def finish_portable(platform, output, harnesses, expected, ignored, passed, doctests, ignored_doctests):
    result = report(expected, ignored, passed, doctests, ignored_doctests)
    result["harnesses"] = [f"{pkg}/{target}" for pkg, target in harnesses]
    print(
        f"==> {platform}: {len(result['passed'])} passed, {len(result['ignored'])} ignored, "
        f"{doctests} doctests, {len(harnesses)} harnesses",
        flush=True,
    )
    output.write_text(json.dumps(result, indent=2) + "\n")


def run_linux(packages, output, *, run_harnesses=False):
    harnesses = list(LINUX_HARNESSES) if run_harnesses else []
    pkg_flags, executables, expected, ignored, passed = run_portable("linux", packages, harnesses)
    lanes = [
        [harness_job(executables, pair, xvfb_display=99 + idx)]
        for idx, pair in enumerate(harnesses)
    ]
    doctests, ignored_doctests = run_lanes(lanes, beside=lambda: run_doctests(pkg_flags))
    finish_portable("linux", output, harnesses, expected, ignored, passed, doctests, ignored_doctests)


def run_windows(packages, output, *, run_harnesses=False):
    harnesses = list(WINDOWS_HARNESSES) if run_harnesses else []
    pkg_flags = package_flags(packages, harnesses)
    executables, standard = build_all_tests(pkg_flags, harnesses)
    jobs, expected, ignored = windows_libtest_jobs(standard, packages)
    workers = os.cpu_count() or 4
    print(f"==> windows: {len(expected)} tests in {len(jobs)} libtest chunks on {workers} workers", flush=True)
    passed = run_libtest_jobs(jobs, workers=workers, race_limit=WINDOWS_RACE_LAB_THREADS)
    if passed != expected:
        raise ValueError(f"windows: missing {sorted(expected - passed)}, unexpected {sorted(passed - expected)}")
    lanes = [[harness_job(executables, pair) for pair in harnesses]]
    doctests, ignored_doctests = run_lanes(lanes, beside=lambda: run_doctests(pkg_flags))
    finish_portable("windows", output, harnesses, expected, ignored, passed, doctests, ignored_doctests)


def start_clippy(packages, target_dir):
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(target_dir)
    crates = [package for package in packages if not package.startswith("gpui")]
    command = [str(REPO / "scripts" / "gpui-checks.sh"), "--crates", ",".join(crates) or "none", "clippy"]
    print("+", *command, flush=True)
    log = tempfile.TemporaryFile(mode="w+", **UTF8_OUTPUT)
    process = subprocess.Popen(command, cwd=REPO, env=env, text=True, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    return process, log


def finish_clippy(clippy, *, cancel=False):
    process, log = clippy
    try:
        if cancel:
            raise KeyboardInterrupt
        code = process.wait(timeout=2400)
    except (subprocess.TimeoutExpired, KeyboardInterrupt):
        previous = signal.signal(signal.SIGINT, signal.SIG_IGN)
        try:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.wait()
        finally:
            signal.signal(signal.SIGINT, previous)
        raise
    finally:
        log.seek(0)
        print(log.read(), end="", flush=True)
        log.close()
    if code:
        raise ValueError(f"clippy failed (exit {code})")


def split_macos_harnesses(harnesses):
    headless = [pair for pair in harnesses if pair in MACOS_HEADLESS_HARNESSES]
    own_lane = [pair for pair in harnesses if pair in MACOS_OWN_LANE_HARNESSES]
    attached = [pair for pair in harnesses if pair in MACOS_ATTACHED_HARNESSES]
    taken = set(headless) | set(own_lane) | set(attached)
    serial = [pair for pair in harnesses if pair not in taken]
    return headless, own_lane, serial, attached


def headless_lanes(executables, headless):
    lanes = []
    for pair in headless:
        if pair == ("ardia-ui", "scale") and "ARDIA_SCALE_SESSION_DIR" not in os.environ:
            lanes += [
                [harness_job(executables, pair, env_extra={"ARDIA_SCALE_PART": part})]
                for part in MACOS_SCALE_PARTS
            ]
        else:
            lanes.append([harness_job(executables, pair)])
    return lanes


def run_macos(packages, output, *, all_tests=False, run_visual=False, run_attached=False, clippy_target_dir=None):
    harnesses = expected_macos_harnesses(packages, run_visual=run_visual, run_attached=run_attached)
    pkg_flags = package_flags(packages, harnesses)
    flags = ["--locked", *pkg_flags, "--lib", "--bins", "--tests"]
    linting = start_clippy(packages, clippy_target_dir) if clippy_target_dir is not None else None
    try:
        executables, _ = build_all_tests(
            pkg_flags, harnesses, require_translate_shim=("ardia-app" in packages),
        )
    finally:
        if linting is not None:
            if sys.exc_info()[0] is KeyboardInterrupt:
                finish_clippy(linting, cancel=True)
            else:
                finish_clippy(linting)
    allowed_packages = set(packages)
    base_filter = standard_nextest_filter(packages)
    data, expected, ignored, identities, allowed_binaries = list_nextest(
        flags, allowed_packages=allowed_packages, custom_harnesses=harnesses, filter_expr=base_filter,
    )
    nextest_expected = set(expected)

    selectors = {pkg: discover_macos_selectors(pkg) for pkg in packages}
    selected = set()
    by_binary = {}
    allowed_set = set(allowed_binaries)
    for binary_id, suite in data["rust-suites"].items():
        if binary_id not in allowed_set:
            continue
        package, target = suite["package-name"], suite["binary-name"]
        for test, details in suite["testcases"].items():
            if details["ignored"]:
                continue
            name = f"{package}/{target}/{test}"
            if all_tests or package.startswith("gpui") or is_macos_selected(selectors.get(package, {}), target, test):
                selected.add(name)
                by_binary.setdefault(binary_id, []).append(test)

    for package, target in harnesses:
        expected.add(f"{package}/{target}/@harness")

    headless, own_lane, serial, attached = split_macos_harnesses(harnesses)

    def run_selected():
        passed = set()
        with tempfile.TemporaryDirectory(prefix="gpui-macos-") as tmp:
            if selected:
                if not all_tests and selected != nextest_expected:
                    parts = [
                        f"(binary_id(={bid}) & (" + " | ".join(f"test(={t})" for t in tests) + "))"
                        for bid, tests in by_binary.items()
                    ]
                    expr = " | ".join(parts)
                else:
                    expr = base_filter
                passed = run_nextest(flags, identities, Path(tmp), expr=expr, serial_bundle_script=True)
                if passed != selected:
                    raise ValueError(f"macos: missing {sorted(selected - passed)}, unexpected {sorted(passed - selected)}")
        return passed

    lanes = [*headless_lanes(executables, headless), *([harness_job(executables, pair)] for pair in own_lane)]
    passed = run_lanes(lanes, beside=run_selected)
    for pair in serial:
        exe, manifest_dir = executables[pair]
        run_harness_binary(exe, manifest_dir)
    for pair in [*headless, *own_lane, *serial]:
        passed.add(f"{pair[0]}/{pair[1]}/@harness")

    for pair in attached:
        exe, manifest_dir = executables[pair]
        run_harness_binary(exe, manifest_dir)
        passed.add(f"{pair[0]}/{pair[1]}/@harness")

    result = report(expected, ignored, passed)
    print(
        f"==> macos: {len(result['passed'])} passed (inventory {len(result['expected'])}, "
        f"{len(result['ignored'])} ignored)",
        flush=True,
    )
    output.write_text(json.dumps(result, indent=2) + "\n")


def verify(macos_path, linux_path=None):
    macos = json.loads(macos_path.read_text())
    linux = json.loads(linux_path.read_text()) if linux_path is not None else None

    macos_expected = set(macos["expected"])
    macos_passed = set(macos["passed"])
    linux_expected = set(linux["expected"]) if linux else set()
    linux_passed = set(linux["passed"]) if linux else set()

    if linux and linux_expected != linux_passed:
        raise ValueError(f"linux missed {sorted(linux_expected - linux_passed)}")

    covered = macos_passed | linux_passed
    missing = macos_expected - covered
    if missing:
        raise ValueError(
            f"macOS inventory has {len(missing)} uncovered test(s) not run on Linux or macOS: "
            f"{sorted(missing)[:15]}"
        )

    offloaded = len(macos_expected & linux_passed)
    macos_only = len(macos_expected - linux_passed)
    doctests = linux["doctests"] if linux else macos["doctests"]
    print(f"Linux passed: {len(linux_passed)} libtests, {doctests} doctests")
    print(f"macOS passed: {len(macos_passed)} tests/harnesses (inventory: {len(macos_expected)})")
    print(
        f"Coverage: {len(covered)}/{len(macos_expected | linux_expected)} passed "
        f"(offloaded to Linux: {offloaded}/{len(macos_expected)}, macOS-only: {macos_only})"
    )


def main():
    sys.stdout.reconfigure(errors="replace")
    parser = argparse.ArgumentParser()
    subparsers = parser.add_subparsers(dest="command", required=True)

    linux_cmd = subparsers.add_parser("linux")
    linux_cmd.add_argument("report", type=Path)
    linux_cmd.add_argument("--crates", required=True)
    linux_cmd.add_argument("--harnesses", action="store_true")

    windows_cmd = subparsers.add_parser("windows")
    windows_cmd.add_argument("report", type=Path)
    windows_cmd.add_argument("--crates", required=True)
    windows_cmd.add_argument("--harnesses", action="store_true")

    macos_cmd = subparsers.add_parser("macos")
    macos_cmd.add_argument("report", type=Path)
    macos_cmd.add_argument("--crates", required=True)
    macos_cmd.add_argument("--all-tests", action="store_true")
    macos_cmd.add_argument("--visual", action="store_true")
    macos_cmd.add_argument("--attached", action="store_true")
    macos_cmd.add_argument("--clippy-target-dir", type=Path)

    verify_cmd = subparsers.add_parser("verify")
    verify_cmd.add_argument("--macos", type=Path, required=True)
    verify_cmd.add_argument("--linux", type=Path)

    args = parser.parse_args()
    os.chdir(REPO)
    if args.command == "linux":
        run_linux(
            [c for c in args.crates.split(",") if c],
            args.report.resolve(),
            run_harnesses=args.harnesses,
        )
    elif args.command == "windows":
        run_windows(
            [c for c in args.crates.split(",") if c],
            args.report.resolve(),
            run_harnesses=args.harnesses,
        )
    elif args.command == "macos":
        run_macos(
            [c for c in args.crates.split(",") if c],
            args.report.resolve(),
            all_tests=args.all_tests,
            run_visual=args.visual,
            run_attached=args.attached,
            clippy_target_dir=args.clippy_target_dir.resolve() if args.clippy_target_dir else None,
        )
    else:
        verify(args.macos.resolve(), args.linux.resolve() if args.linux else None)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"GPUI tests: {error}")
