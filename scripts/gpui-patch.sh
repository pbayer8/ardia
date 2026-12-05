#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: scripts/gpui-patch.sh <command>

Rebuilds third_party/gpui from the bootstrap commit plus patches/gpui-liquid-glass.patch.

  apply DIR   write the bootstrap commit's third_party/gpui into DIR and apply the patch there
  write       regenerate patches/gpui-liquid-glass.patch from the current third_party/gpui,
              keeping the patch's header
  check       apply the patch to a fresh bootstrap copy, require it to match third_party/gpui
              exactly (diff -r), and require it to reverse-apply cleanly to the tree
EOF
}

root=$(git rev-parse --show-toplevel)
base=f3502a2ed01715a2bcf98c959ef25c06d7519c71
patch="$root/patches/gpui-liquid-glass.patch"
excludes=(--exclude .DS_Store --exclude target)
scratch=""
trap '[[ -z "$scratch" ]] || rm -rf "$scratch"' EXIT

bootstrap_into() {
  git -C "$root" cat-file -e "$base^{commit}" 2>/dev/null ||
    git -C "$root" fetch --quiet --no-tags --depth=1 origin "$base"
  mkdir -p "$1"
  git -C "$root" archive "$base" third_party/gpui | tar -x -C "$1"
}

apply_into() {
  local dir=$1
  if [[ -e "$dir/third_party/gpui" ]]; then
    echo "gpui-patch: $dir/third_party/gpui already exists" >&2
    exit 1
  fi
  bootstrap_into "$dir"
  git init -q "$dir"
  git -C "$dir" apply --whitespace=nowarn "$patch"
}

write_patch() {
  scratch=$(mktemp -d)
  bootstrap_into "$scratch"
  git init -q "$scratch"
  git -C "$scratch" add -A
  git -C "$scratch" -c user.name=gpui-patch -c user.email=gpui-patch@localhost commit -q -m base
  rm -rf "$scratch/third_party/gpui"
  mkdir -p "$scratch/third_party/gpui"
  tar -C "$root/third_party/gpui" "${excludes[@]}" -cf - . | tar -C "$scratch/third_party/gpui" -xf -
  git -C "$scratch" add -A
  {
    sed '/^diff --git /,$d' "$patch"
    git -C "$scratch" diff --cached --binary --full-index -M
  } > "$patch.new"
  mv "$patch.new" "$patch"
  echo "gpui-patch: wrote $patch"
}

check_patch() {
  scratch=$(mktemp -d)
  apply_into "$scratch"
  if ! diff -rq "${excludes[@]}" "$scratch/third_party/gpui" "$root/third_party/gpui" ||
    ! git -C "$root" apply -R --check "$patch"; then
    echo "gpui-patch: patches/gpui-liquid-glass.patch does not reproduce third_party/gpui; run scripts/gpui-patch.sh write and commit the patch" >&2
    exit 1
  fi
  echo "gpui-patch: the patch reproduces third_party/gpui"
}

case "${1:-}" in
  apply)
    [[ $# -eq 2 ]] || { usage >&2; exit 2; }
    apply_into "$2"
    echo "gpui-patch: wrote $2/third_party/gpui"
    ;;
  write) write_patch ;;
  check) check_patch ;;
  -h | --help) usage ;;
  *) usage >&2; exit 2 ;;
esac
