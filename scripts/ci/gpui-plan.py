import argparse
from fnmatch import fnmatchcase
import json
import os
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]
FULL = (
    "Cargo.toml",
    "Cargo.lock",
    "*/Cargo.toml",
    "*/Cargo.lock",
    "rust-toolchain.toml",
    "rustfmt.toml",
    "clippy.toml",
    "third_party/*",
    ".github/workflows/*",
    ".github/actions/rust-*",
    "scripts/ci/gpui-*",
    "scripts/gpui-checks.sh",
)
BUNDLE = (
    "Cargo.toml",
    "Cargo.lock",
    "*/Cargo.toml",
    "*/Cargo.lock",
    "third_party/gpui/*",
    "scripts/build-gpui-macos*",
    "scripts/release/gpui-*",
    "resources/*",
    "*/resources/*",
    "*/icons/*",
    "*.icns",
    "*.xcassets/*",
)
MAC_ONLY = (
    "crates/ardia-app/src/webkit/*",
    "crates/ardia-app/swift/*",
    "crates/ardia-app/tests/macos_integration/*",
    "*.mm",
    "*.swift",
    "*_macos.rs",
    "scripts/build-gpui-macos*",
)


def cargo_packages():
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT,
    ))
    return {
        Path(package["manifest_path"]).parent.relative_to(ROOT).as_posix(): package
        for package in metadata["packages"]
        if package["id"] in metadata["workspace_members"]
    }


def matches(path, patterns):
    return any(fnmatchcase(path, pattern) for pattern in patterns)


def reverse_closure(packages, touched):
    scoped = set(touched)
    while True:
        dependents = {
            path for path, package in packages.items()
            if any(
                dependency.get("path") and Path(dependency["path"]).is_relative_to(ROOT)
                and Path(dependency["path"]).relative_to(ROOT).as_posix() in scoped
                for dependency in package["dependencies"]
            )
        }
        if dependents <= scoped:
            return scoped
        scoped |= dependents


def plan(packages, paths, full=False):
    touched = {package for package in packages if any(path.startswith(package + "/") for path in paths)}
    if full or any(
        matches(path, FULL) or not any(path.startswith(owner + "/") for owner in packages)
        for path in paths
    ):
        selected = set(packages)
    else:
        selected = reverse_closure(packages, touched)
    names = sorted(packages[path]["name"] for path in selected)
    is_full = selected == set(packages)
    bundle = full or any(matches(path, BUNDLE) for path in paths)
    desktop = full or not paths or not all(matches(path, MAC_ONLY) for path in paths)
    macos_attached = full or not paths or any(
        matches(path, FULL) or path.startswith("third_party/gpui/") for path in paths
    )
    platforms = {
        "linux": {"gpui_windows", "gpui_macos", "gpui_apple"},
        "windows": {"gpui_linux", "gpui_macos", "gpui_apple"},
        "macos": {"gpui_linux", "gpui_windows"},
    }
    return {
        **{f"{platform}_crates_csv": ",".join(name for name in names if name not in excluded)
           for platform, excluded in platforms.items()},
        "crates": names,
        "crates_csv": ",".join(packages[path]["name"] for path in sorted(selected) if path.startswith("crates/")),
        "full": is_full,
        "desktop": desktop,
        "bundle": bundle,
        "macos_visual": "ardia-ui" in names,
        "macos_attached": macos_attached,
    }


def main():
    parser = argparse.ArgumentParser()
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--base")
    group.add_argument("--full", action="store_true")
    args = parser.parse_args()
    paths = []
    if args.base:
        changed = subprocess.check_output(
            ["git", "diff", "--name-only", "--no-renames", "-z", args.base, "HEAD"], cwd=ROOT,
        )
        paths = [os.fsdecode(path) for path in changed.split(b"\0") if path]
    data = plan(cargo_packages(), paths, args.full)
    print(json.dumps(data, indent=2))
    if output := os.environ.get("GITHUB_OUTPUT"):
        with open(output, "a") as stream:
            for name, value in data.items():
                encoded = value if isinstance(value, str) else json.dumps(value, separators=(",", ":"))
                stream.write(f"{name}={encoded}\n")


if __name__ == "__main__":
    main()
