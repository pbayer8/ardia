#!/usr/bin/env bash
set -euo pipefail
usage='usage: scripts/linux/release-assets.sh <linux dir> <version>

Checks that a Linux release build in <linux dir> can ship as <version>: its
provenance.txt names this commit'"'"'s exact engine and no uncommitted changes,
every package the release carries is there with its .sha256 (a format
provenance.txt records as dropped is left out), each .sha256 is one line naming
its own file, and every file matches its .sha256. On success it prints each asset to upload, one path per line. The
Release workflow runs it before it tags, and publish.sh runs it again to collect
the uploads.'
case "${1:-}" in
  -h|--help) echo "$usage"; exit 0 ;;
esac
[ $# -eq 2 ] || { echo "$usage" >&2; exit 64; }
linux=$1
version=$2
fail() { echo "release-assets.sh: $*" >&2; exit 1; }
[ -d "$linux" ] || fail "$linux is not a directory"
provenance="$linux/provenance.txt"
[ -f "$provenance" ] || fail "$linux has no provenance.txt"
grep -q '^engine key [0-9a-f]\{40\} (exact[,)]' "$provenance" && ! grep -q 'uncommitted changes' "$provenance" \
  || fail "$linux is a Linux test build (an inexact engine or uncommitted changes, $provenance), not a release"
files=("Ardia-$version-linux-x64.tar.xz" "Ardia-$version-linux-x64.AppImage" "ardia-bin-$version.src.tar.gz" "ardia-cli-$version-linux-x64.tar.gz")
for format in deb rpm flatpak; do
  if grep -q "^$format dropped" "$provenance"; then
    echo "note: $(grep -m1 "^$format dropped" "$provenance"): the release ships without the .$format" >&2
  else
    files+=("Ardia-$version-linux-x64.$format")
  fi
done
sums=()
for file in "${files[@]}"; do
  for asset in "$file" "$file.sha256"; do
    [ -f "$linux/$asset" ] || fail "$linux has no $asset (build with scripts/linux/release.sh first, or remove $linux to publish without Linux)"
  done
  awk -v name="$file" '{ hash = substr($0, 1, 64); named = (length(hash) == 64 && hash !~ /[^0-9a-f]/ && substr($0, 65, 1) == " " && substr($0, 66, 1) ~ /[ *]/ && substr($0, 67) == name) } END { exit !(NR == 1 && named) }' "$linux/$file.sha256" \
    || fail "$file.sha256 isn't one checksum line naming $file"
  sums+=("$file.sha256")
done
if command -v shasum >/dev/null; then
  checker=(shasum -a 256 -c --quiet)
else
  checker=(sha256sum -c --quiet)
fi
(cd "$linux" && "${checker[@]}" "${sums[@]}") >&2 || fail "the Linux assets in $linux don't match their .sha256 files"
for file in "${files[@]}"; do
  printf '%s\n' "$linux/$file" "$linux/$file.sha256"
done
