#!/usr/bin/env bash
set -euo pipefail

usage="usage: gpui-smoke.sh <dist> <version>
  Checks a release in <dist> (Ardia-<version>.zip and appcast.xml, as the sign job leaves them) wherever it meets the
  GPUI app, against the newest published nightly (the build nightly users run), each zip checked against the
  published appcast's EdDSA signature:
  - the GPUI app as this release: it keeps the identity, feed, key, designated requirement and every entitlement of
    the build it replaces; that build's own Sparkle updates a copy of it (update-test.sh) and, on CI, the real
    identity installs it from its delta (delta-test.sh); data a React Native build made opens in it and reads back
    in the React Native build (carryover.sh --gpui);
  - the React Native app as this release while the newest nightly is the GPUI app (the way back): the GPUI app's
    Sparkle updates a copy to it, and data it made, used in the GPUI app, reads back in it;
  - neither: nothing to check.
  Test copies only, in a fake home; never the real data or /Applications/Ardia.app."
dist="${1:?$usage}"
version="${2:?$usage}"
here="$(cd "$(dirname "$0")" && pwd)"
root="$(git -C "$here" rev-parse --show-toplevel)"
. "$root/scripts/lib/releases.sh"
work="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/ac-gpui-smoke.XXXXXX")" && pwd -P)"
trap 'rm -rf "$work"' EXIT
status=0
check() { if [ "$2" = 1 ]; then echo "PASS  $1${3:+  ($3)}"; else echo "FAIL  $1${3:+  ($3)}"; status=1; fi; }
info() { /usr/libexec/PlistBuddy -c "Print :$2" "$1/Contents/Info.plist" 2>/dev/null || true; }
kind() { [ "$(info "$1" ArdiaMacApp)" = gpui ] && echo gpui || echo react-native; }
die() { echo "error: $*" >&2; exit 1; }

zip="$dist/Ardia-$version.zip"
feed="$dist/appcast.xml"
[ -f "$zip" ] && [ -f "$feed" ] || die "no $zip or $feed"
mkdir -p "$work/new" && ditto -x -k "$zip" "$work/new"
new="$(ls -d "$work/new"/*.app | awk 'NR == 1')"
[ -d "$new" ] || die "$zip holds no app"
swiftc -O "$here/ed25519.swift" -o "$work/ed25519" 2>/dev/null

new_kind="$(kind "$new")"
feed_exit=0
feed_status="$(curl -sSL --retry 3 -o "$work/published.xml" -w '%{http_code}' "${GPUI_SMOKE_FEED:-$LATEST_DOWNLOAD_URL/appcast.xml}" 2>"$work/feed.err")" || feed_exit=$?
[ "$feed_exit" = 0 ] || die "couldn't fetch the published appcast (curl exit $feed_exit, HTTP ${feed_status:-none}): $(head -c 200 "$work/feed.err")"
case "$feed_status" in
  200 | 000)
    [ -s "$work/published.xml" ] || die "the published appcast came back empty"
    python3 -I - "$work/published.xml" <<'APPCAST' || die "the published appcast isn't an appcast (above), so it can't say whether a nightly exists"
import sys
import xml.etree.ElementTree as tree
try:
    root = tree.parse(sys.argv[1]).getroot()
except tree.ParseError as problem:
    sys.exit(f"it doesn't parse as XML: {problem}")
if root.tag != "rss" or root.find("channel") is None:
    sys.exit(f"its root is <{root.tag}>, not <rss> with a <channel>")
APPCAST
    ;;
  404)
    [ "$new_kind" = react-native ] || die "no published appcast to check the GPUI app against"
    echo "SKIP  no published appcast yet, so no GPUI app to check this React Native release against"
    exit 0
    ;;
  *) die "couldn't fetch the published appcast (HTTP $feed_status)" ;;
esac
pick_published() {
  python3 -I - "$work/published.xml" "$version" "$1" <<'PICK'
import sys
import xml.etree.ElementTree as tree
SPARKLE = "{http://www.andymatuschak.org/xml-namespaces/sparkle}"
path, version, channel = sys.argv[1:4]
try:
    root = tree.parse(path).getroot()
except tree.ParseError as problem:
    sys.exit(f"the published appcast doesn't parse: {problem}")
best = None
for item in root.iterfind("channel/item"):
    enclosure = item.find("enclosure")
    if enclosure is None:
        continue
    short = item.findtext(SPARKLE + "shortVersionString") or enclosure.get(SPARKLE + "shortVersionString")
    build = item.findtext(SPARKLE + "version") or enclosure.get(SPARKLE + "version")
    tag = item.findtext(SPARKLE + "channel") or "stable"
    if not short or not build or not build.strip().isdigit() or short.strip() == version:
        continue
    if tag.strip() != channel:
        continue
    row = (int(build), enclosure.get("url", ""), enclosure.get("length", ""), enclosure.get(SPARKLE + "edSignature", ""))
    if not all(row[1:]) or any(c.isspace() for c in "".join(row[1:])):
        sys.exit(f"build {build}'s enclosure lacks a url, length or signature, or has spaces in one")
    if best is None or row[0] > best[0]:
        best = row
if best:
    print(*best)
PICK
}
fetch_published() {
  local as="$1" build="$2" url="$3" length="$4" signature="$5"
  curl -fsSL --retry 3 -o "$work/$as.zip" "$url" || die "couldn't download $url"
  [ "$(stat -f %z "$work/$as.zip")" = "$length" ] && "$work/ed25519" verify "$work/$as.zip" "$signature" "$(info "$new" SUPublicEDKey)" >/dev/null 2>&1 \
    || die "build $build's zip doesn't match the appcast's length and EdDSA signature"
  mkdir -p "$work/$as" && ditto -x -k "$work/$as.zip" "$work/$as"
  published_path="$(ls -d "$work/$as"/*.app | awk 'NR == 1')"
  [ -d "$published_path" ] || die "build $build's zip holds no app"
}

nightly_row="$(pick_published nightly)" || die "couldn't read the published appcast"
if [ -z "$nightly_row" ]; then
  [ "$new_kind" = react-native ] || die "the published appcast has no nightly to check the GPUI app against"
  echo "SKIP  no published nightly, so no GPUI app to check this React Native release against"
  exit 0
fi
read -r nightly_build nightly_url nightly_length nightly_signature <<<"$nightly_row"
fetch_published nightly "$nightly_build" "$nightly_url" "$nightly_length" "$nightly_signature"
nightly="$published_path"
nightly_kind="$(kind "$nightly")"
echo "      this release: $version, the $new_kind app; the newest nightly: $(info "$nightly" CFBundleShortVersionString) (build $(info "$nightly" CFBundleVersion)), the $nightly_kind app"
if [ "$new_kind" = react-native ] && [ "$nightly_kind" = react-native ]; then
  echo "SKIP  neither this release nor the newest nightly is the GPUI app"
  exit 0
fi

same_identity() {
  local from="$1" to="$2" what="$3" same=1 key old_dr
  for key in CFBundleIdentifier SUFeedURL SUPublicEDKey; do
    [ "$(info "$to" $key)" = "$(info "$from" $key)" ] || { same=0; echo "      $key: $(info "$from" $key) → $(info "$to" $key)"; }
  done
  check "$what keeps the bundle id, feed and update key" $same
  old_dr="$(codesign -d -r- "$from" 2>&1 | sed -n 's/^designated => //p')"
  codesign --verify -R="$old_dr" "$to" 2>"$work/dr.log" && ok=1 || ok=0
  check "$what satisfies the designated requirement it replaces (Sparkle, the keychain and TCC trust it)" $ok "$(head -c 160 "$work/dr.log")"
  [ "$(info "$to" CFBundleVersion)" -gt "$(info "$from" CFBundleVersion)" ] && ok=1 || ok=0
  check "$what has a higher build number" $ok "$(info "$from" CFBundleVersion) → $(info "$to" CFBundleVersion)"
  python3 -I - "$from" "$to" > "$work/entitlements.log" 2>&1 <<'PY' && ok=1 || ok=0
import plistlib, subprocess, sys
def entitlements(app):
    out = subprocess.run(["codesign", "-d", "--entitlements", "-", "--xml", app], capture_output=True).stdout
    return plistlib.loads(out) if out.strip() else {}
before, after = entitlements(sys.argv[1]), entitlements(sys.argv[2])
lost = []
for key, value in before.items():
    now = after.get(key)
    if isinstance(value, list):
        lost += [f"{key}: {v}" for v in value if v not in (now or [])]
    elif now != value:
        lost.append(f"{key}: {value!r} → {now!r}")
print("; ".join(lost))
sys.exit(1 if lost else 0)
PY
  check "$what keeps every entitlement of the build it replaces (passkeys, keychain groups)" $ok "$(head -c 300 "$work/entitlements.log")"
}

if [ "$new_kind" = gpui ]; then
  update_from="$nightly"
  same_identity "$update_from" "$new" "the GPUI app"
  [ "$(python3 -I "$here/appcast.py" channel "$feed" "$version")" = nightly ] && ok=1 || ok=0
  check "the GPUI app's appcast item is on the nightly channel" $ok
  for installed_as in Ardia.app Netnyahoo.app; do
    echo "      an install named $installed_as"
    UPDATE_TEST_INSTALLED_NAME="$installed_as" TMPDIR="$work" "$here/update-test.sh" "$update_from" "$new" "$feed" "$version" || status=1
  done
  TMPDIR="$work" "$here/delta-test.sh" "$update_from" "$dist" "$version" || status=1
  react_native="$update_from"
  if [ "$nightly_kind" = gpui ]; then
    stable_row="$(pick_published stable)" || die "couldn't read the published appcast"
    [ -n "$stable_row" ] || die "the published appcast has no stable to carry data from"
    read -r stable_build stable_url stable_length stable_signature <<<"$stable_row"
    fetch_published stable "$stable_build" "$stable_url" "$stable_length" "$stable_signature"
    react_native="$published_path"
    echo "      the newest nightly is a GPUI build: data comes from the newest stable, $(info "$react_native" CFBundleShortVersionString)"
  fi
  TMPDIR="$work" "$here/carryover.sh" "$react_native" "$new" --gpui || status=1
  TMPDIR="$work" "$here/signed-carryover.sh" "$react_native" "$new" || status=1
else
  same_identity "$nightly" "$new" "the way back to the React Native app"
  for installed_as in Ardia.app Netnyahoo.app; do
    echo "      an install named $installed_as"
    UPDATE_TEST_INSTALLED_NAME="$installed_as" TMPDIR="$work" "$here/update-test.sh" "$nightly" "$new" "$feed" "$version" || status=1
  done
  TMPDIR="$work" "$here/carryover.sh" "$new" "$nightly" --gpui || status=1
fi
exit $status
