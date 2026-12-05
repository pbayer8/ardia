#!/usr/bin/env bash
# Step 1: check out Chromium $CHROMIUM_VERSION (env.sh) for the Mac, without history, and run its
# hooks; no build. Then step 3 (Helium and its substitutions), step 4 (our series), step 2 (GN args)
# and step 5 (build).
set -euo pipefail
source "$(dirname "$0")/step-guard.sh" "$@"
source "$(dirname "$0")/env.sh"
case "$(uname -s):$AC_TARGET_OS" in
  Darwin:mac | Linux:linux) ;;
  *) echo "01-sync.sh: run on the target operating system ($AC_TARGET_OS)" >&2; exit 64 ;;
esac
if [[ -e "$CB/chromium_git/chromium/src/out" ]]; then
  echo "01-sync.sh: an output tree already exists; use incremental patch/build steps" >&2
  exit 64
fi
chromium_commit=$(python3 "$AC_REPO/engine/patches/build/chromium-pin.py" commit)
tagged_commit=$(python3 "$AC_REPO/engine/patches/build/chromium-pin.py" tagged "$(lowprio_net timeout 300 git ls-remote https://chromium.googlesource.com/chromium/src.git "refs/tags/$CHROMIUM_VERSION" "refs/tags/$CHROMIUM_VERSION^{}")")
if [[ "$tagged_commit" != "$chromium_commit" ]]; then
  echo "01-sync.sh: Chromium's tag $CHROMIUM_VERSION names ${tagged_commit:-no commit}, but helium-pins.ini pins $chromium_commit" >&2
  exit 1
fi
if [[ "$AC_TARGET_OS" == linux ]]; then "$CB/depot_tools/ensure_bootstrap"; fi
"$AC_REPO/engine/patches/build/retire-series-base.sh" "$CB/chromium_git/chromium/src" "$AC_SERIES_BASE" "$CHROMIUM_VERSION"
mkdir -p "$CB/chromium_git/chromium"
cd "$CB/chromium_git/chromium"
cat > .gclient <<GCLIENT
solutions = [{'managed': False, 'name': 'src',
  'url': 'https://chromium.googlesource.com/chromium/src.git@refs/tags/$CHROMIUM_VERSION',
  'custom_vars': {'checkout_pgo_profiles': True, 'source_tarball': False, 'siso_version': 'latest'},
  'custom_deps': {}, 'deps_file': 'DEPS', 'safesync_url': ''}]
target_os = ['$AC_TARGET_OS']
target_cpu = ['$AC_TARGET_CPU']
GCLIENT
if [ -d src/.git ]; then
  lowprio_net timeout 3600 git -C src fetch --depth=1 --no-tags origin "refs/tags/$CHROMIUM_VERSION:refs/tags/$CHROMIUM_VERSION"
  git -C src -c advice.detachedHead=false checkout -q -f "refs/tags/$CHROMIUM_VERSION"
fi
lowprio_net timeout 7200 gclient sync --no-history --nohooks --reset --force -D -j 16
checked_out=$(git -C src rev-parse HEAD)
if [[ "$checked_out" != "$chromium_commit" ]]; then
  echo "01-sync.sh: src is at $checked_out after the sync, but helium-pins.ini pins Chromium $CHROMIUM_VERSION at $chromium_commit" >&2
  exit 1
fi
lowprio_net gclient runhooks
if [[ "$AC_TARGET_OS" == linux ]]; then
  python3 "$AC_REPO/engine/patches/build/normalize-sysroot.py" "$PWD/src"
  omitted_search_assets="$PWD/src/third_party/search_engines_data/resources_internal"
  if [[ -d "$omitted_search_assets" ]]; then rmdir "$omitted_search_assets"; fi
fi
