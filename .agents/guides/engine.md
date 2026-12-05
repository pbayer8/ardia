# Engine Build, CI, and Publishing Guide

ArdiaCore (`engine/`) is built against a persistent Chromium + Helium checkout (`~/chromium-build`). Full rebuilds take ~5 hours; treat `~/chromium-build/chromium_git/chromium/src/out` as sacred and never run `gclient sync` or `gn clean`.

## Incremental Engine Builds Are Encouraged

When a bug or feature belongs in the engine, make the change in the same branch, build incrementally, and publish the updated prebuilt engine rather than working around it in UI code.

- **Always build Mac trees through `scripts/agent/engine-build`**, never raw `gn`/`autoninja`/`siso` by hand:
  - `gn` sizes lld's `--read-workers` from `cpu_count()`. `engine-build` caps Python workers to 2 (`--read-workers=1`). A manual `gn` regen changes every link command and turns a ~90-step incremental into a ~70k-step full rebuild, and `siso -n` does not show command-line changes.
  - Before building a tree, verify `grep -o 'read-workers=[0-9]*' out/Release_GN_arm64/obj/chrome/chrome_framework_shared_library.ninja` prints `=1`.
- **Never kill `siso` mid-build**: interrupting `siso ninja` corrupts `.siso_fs_state` and triggers a ~70–85k-step rebuild. Wait for it to finish.
- **Hold the chromium lock for the whole edit -> build cycle**:
  - `AC_LOCK_ROOT=$T/lock scripts/agent/locked chromium --take <you>`
  - Run `apply.sh` / `engine-build` with `--as <you>` and the same `AC_LOCK_ROOT` (pass per command, never `export AC_LOCK_ROOT`, which also moves cargo/xcodebuild locks).
  - Copy the built `Chromium Framework.framework` out under the lock (`ditto`), then release `--release <you>`.
  - `apply.sh` copies the entire working tree's `engine/` files; verify `engine/patches/series.py check` before building.
  - Never put new code straight into the Chromium checkout — it belongs in `engine/chromium/src` (`//chrome/browser/ardia`) or `engine/ardiacore/src` (`//ardia/core`), or as a patch listed in `engine/patches/series`.
- **Check version alignment**: compare `engine/patches/build/env.sh` against the local tree's `chrome/VERSION` before trusting a tree.
- **Fast read-only C++ syntax check**: read `defines`/`include_dirs`/`cflags`/`cflags_cc` from `out/.../obj/chrome/browser/ardia/ardia.ninja`, strip `-fmodules*`/`-fprofile*`/modulemap flags, prepend `-I<scratch>`, and run the tree's `clang -fsyntax-only` without touching `out/`.
- **Platform engine keys**: `engine/engine-key.sh --platform macos|linux` hashes only that platform's inputs. macOS-only changes keep Linux's key, and vice versa; Windows sources live under `scripts/windows/engine/` so they never move macOS's key.

## Engine CI and Seeds

Linux x64, Windows x64, and branch engine builds run on CI via `.github/workflows/engine-ci.yml` (`gh workflow run engine-ci.yml --ref <branch>`).

- **Cache trust boundary**: only trusted runs on `main` write caches/artifacts that `main` and releases restore (`scripts/ci/engine-trust.test.mjs` enforces this). PR and fork runs restore read-only and write only PR-scoped keys.
- **Sticky-disk commit trap**: Blacksmith sticky-disk skips committing changes if any step in the job fails. Seal artifacts before late validation steps that may fail.
- **macOS Actions cache limit**: GitHub's 10 GB Actions cache evicts Mac engine trees immediately; Mac CI parts use Actions artifacts via `scripts/engine/ci/artifact_store.py`. `actions/cache` also silently ignores paths containing `..`.
- **Windows arm64**: must build on an arm64 macOS host/runner (x86_64 hosts hit V8's `mksnapshot` arm64 simulator crash). Always verify Windows arm64 builds on `windows-11-arm` before pinning.
- **Linux arm64 and macOS x64**: main-only cross builds (`linux-arm64` on the Linux runner, `mac-x64` on the arm64 Mac runner); pull requests never build them. Each CPU has its own table (`prebuilt-engines-linux-arm64.tsv`, `prebuilt-engines-mac-x64.tsv`) and asset names in the shared `engine-<key12>` release, so they never touch the arm64 Mac or x64 Linux rows. Adding a platform: seed it with **Engine seed** right after the PR lands, or main's leg for it fails until then.
- **Adding a new patch file**: extend the series base with `scripts/engine/series-base-pack.py extend` rather than re-packing the entire tree from scratch. A macOS-only patch line in `engine/patches/series` needs a corresponding Windows skip if it does not apply on Windows.
- **Publishing**: `main` publishes automatically when `ENGINE_MAIN_PUBLISH=true` (reusing `<asset>.published.json` markers rather than clobbering assets). For manual publishing on a build machine without `gh` auth, pack on the builder and upload from a signed-in host.
- **Cross-OS tarballs**: set `COPYFILE_DISABLE=1` when tarring on macOS for Linux/Windows so AppleDouble `._*` files aren't copied into the Chromium tree.

## Keeping `siso` Incremental Across Resets and Copies

- **Copying `~/chromium-build` between Macs with different home paths**: `out/Release_GN_arm64/.siso_fs_state` (zstd-compressed protobuf) keys entries by absolute path. Before the first build on the destination Mac, decompress `.siso_fs_state`, rewrite the old home prefix in field-1 entries' name (field 2) and symlink target (field 5), recompress, and set mode `0600`. Preserve nanosecond mtimes (`tar --format=posix` or `zstd` piped tar).
- **Re-running `03-helium.py` while keeping `out/`**:
  1. Copy `out/.../.siso_fs_state` aside first (`siso` rotates it to `.siso_fs_state.0` on startup) and run `siso fs export`.
  2. Rename `src/out` beside `src` (same volume preserves mtimes) so `03-helium.py` doesn't reject symlinks in `out/`. Reverse any patch under `third_party/llvm-build/` that `git reset` won't touch.
  3. After step 4, put the kept directory back at `src/out/<config>` (never `mv keep src/out`, which nests it).
  4. Restore nanosecond mtimes for every source file whose SHA-256 matches the exported `siso` state (using `git status` alone misses files Helium changed and our series reverted back to HEAD).
- **Snapshot/fork `siso` rescue**: if a VM snapshot truncates mtimes to whole seconds or changes toolchain symlink mtimes, restore file/symlink mtimes from `siso fs export` by SHA-256, patch FUSE/ciopfs `win_toolchain` entries in the state to disk mtimes (`siso fs import`), and patch `.siso_deps` if a build already ran. Don't trust `siso -n` after a manifest regen.
