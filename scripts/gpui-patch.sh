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
              exactly (diff -r, and the same files executable), and require it to reverse-apply
              cleanly to the tree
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

scratch_git() {
  GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null GIT_ATTR_NOSYSTEM=1 \
    git -C "$scratch" -c core.attributesFile=/dev/null -c core.excludesFile=/dev/null "$@"
}

reuse_unchanged_binaries() {
  awk '
    function close_section() {
      if (!in_section) return
      if (!reading_new) { if (binary) old[head] = body }
      else if (binary && (head in old)) printf "%s", old[head]
      else printf "%s", body
      head = ""
      body = ""
      binary = 0
      in_section = 0
    }
    !reading_new && FILENAME == ARGV[2] { close_section(); reading_new = 1 }
    /^diff --git / { close_section(); in_section = 1; in_header = 1 }
    !in_section { if (reading_new) print; next }
    $0 == "GIT binary patch" { binary = 1; in_header = 0 }
    in_header { head = head $0 "\n" }
    { body = body $0 "\n" }
    END { close_section() }
  ' "$1" "$2"
}

write_patch() {
  scratch=$(mktemp -d)
  bootstrap_into "$scratch"
  scratch_git init -q
  scratch_git add -A
  scratch_git -c user.name=gpui-patch -c user.email=gpui-patch@localhost commit -q -m base
  rm -rf "$scratch/third_party/gpui"
  mkdir -p "$scratch/third_party/gpui"
  tar -C "$root/third_party/gpui" "${excludes[@]}" -cf - . | tar -C "$scratch/third_party/gpui" -xf -
  scratch_git add -A
  {
    sed '/^diff --git /,$d' "$patch"
    scratch_git diff --cached --binary --full-index -M --no-ext-diff
  } > "$patch.new"
  reuse_unchanged_binaries "$patch" "$patch.new" > "$patch.next"
  rm "$patch.new"
  mv "$patch.next" "$patch"
  echo "gpui-patch: wrote $patch"
}

executables_in() {
  (cd "$1" && find . \( -name .DS_Store -o -name target \) -prune -o -type f -perm -u+x -print | LC_ALL=C sort)
}

check_patch() {
  scratch=$(mktemp -d)
  apply_into "$scratch"
  if ! diff -rq "${excludes[@]}" "$scratch/third_party/gpui" "$root/third_party/gpui" ||
    ! diff <(executables_in "$scratch/third_party/gpui") <(executables_in "$root/third_party/gpui") ||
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
