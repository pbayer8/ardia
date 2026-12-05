#!/usr/bin/env bash
set -Eeuo pipefail

usage="usage: signed-carryover.sh <React Native app> <GPUI app>
  The carry-over on the real keychain: both apps signed with one Apple Development identity of the team under one
  test bundle id, started as installed copies (no ARDIA_DATA_DIR, so no mock keychain and no DevTools) in the user's
  own home, their data under the test bundle id's folders, with a throwaway keychain as the only and default one.
  A fake home would hide it: the Security framework reads the keychain list from the home. The React Native app
  creates the Ardia Safe Storage item and stores a cookie encrypted with it; the GPUI app must decrypt that cookie,
  which the local server sees in its next request. Both check an empty local feed, so neither updates itself.
  CI only (SMOKE_REAL_IDENTITY=1 on GitHub Actions): it changes the user's keychains and writes in their home for the run."
react_native="${1:?$usage}"
gpui="${2:?$usage}"
here="$(cd "$(dirname "$0")" && pwd)"
. "$here/lib/harness.sh"
. "$harness_root/scripts/release/keychains.sh"
if [ "${SMOKE_REAL_IDENTITY:-0}" != 1 ] || [ -z "${GITHUB_ACTIONS:-}" ]; then
  echo "SKIP  the carry-over on the real keychain (CI only: it sets a throwaway keychain as the default)"
  exit 0
fi
test_id="com.ardia.browser.signedcarry"
work="$(cd "$(mktemp -d "${TMPDIR:-/tmp}/ac-signed-carry.XXXXXX")" && pwd -P)"
keychain="$work/carry.keychain-db"
data="$HOME/Library/Application Support/$test_id"
keychain_password="$(openssl rand -hex 16)"
if [ -n "${SIGNED_CARRY_RESTORE:-}" ]; then
  restore_file="$SIGNED_CARRY_RESTORE"
  [ -s "$restore_file" ] || { echo "error: no keychain snapshot at $restore_file: the workflow takes it before it imports the smoke identity" >&2; exit 1; }
else
  restore_file="$work/keychains.restore"
  save_keychains "$restore_file"
fi
server=""
cleanup() {
  for pid in $(pgrep -f "^$work/" 2>/dev/null || true); do kill -KILL "$pid" 2>/dev/null || true; done
  [ -n "$server" ] && { kill "$server"; wait "$server"; } 2>/dev/null || true
  restore_keychains "$restore_file" || true
  security delete-keychain "$keychain" 2>/dev/null || true
  defaults delete "$test_id" >/dev/null 2>&1 || true
  rm -rf "$data" "$HOME/Library/Caches/$test_id" "$HOME/Library/Saved Application State/$test_id.savedState"
  rm -rf "$work"
}
trap cleanup EXIT
trap 'echo "FAIL  the carry-over on the real keychain stopped at line $LINENO: $BASH_COMMAND"' ERR
status=0
check() { if [ "$2" = 1 ]; then echo "PASS  $1${3:+  ($3)}"; else echo "FAIL  $1${3:+  ($3)}"; status=1; fi; }

security create-keychain -p "$keychain_password" "$keychain"
security set-keychain-settings -lut 3600 "$keychain"
security unlock-keychain -p "$keychain_password" "$keychain"
identity="$(signing_identity)"
if [ "$identity" = - ]; then
  echo "SKIP  the carry-over on the real keychain: it needs copies signed by an Apple identity with a team (SMOKE_CERTIFICATE_P12), and this run signs ad hoc, which uses the mock keychain"
  exit 0
fi

plain_entitlements="$work/plain.entitlements"
cat > "$plain_entitlements" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>com.apple.security.automation.apple-events</key>
	<true/>
	<key>com.apple.security.device.camera</key>
	<true/>
	<key>com.apple.security.device.audio-input</key>
	<true/>
</dict>
</plist>
PLIST
copy_as_test() {
  local from="$1" to="$2"
  ditto "$from" "$to"
  rm -f "$to/Contents/embedded.provisionprofile"
  /usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier $test_id" -c "Set :CFBundleName Ardia Signed Carry" "$to/Contents/Info.plist"
  codesign --force --timestamp=none --options runtime --entitlements "$plain_entitlements" --sign "$identity" "$to"
  codesign --verify --deep --strict "$to"
}
copy_as_test "$react_native" "$work/react-native/Ardia.app"
copy_as_test "$gpui" "$work/gpui/Ardia.app"
swiftc -O "$here/quit.swift" -o "$work/quit" 2>"$work/swiftc.log" || { sed 's/^/      /' "$work/swiftc.log"; exit 1; }
codesign --force --timestamp=none --sign "$identity" "$work/quit"
isolate_keychain "$keychain"

rm -rf "$data"
mkdir -p "$data" "$work/www"
printf '{"version":1,"completedAt":1,"introMusicMuted":true}' > "$data/onboarding.json"
python3 -I -u - "$work/www/requests.log" > "$work/server.port" 2>"$work/server.err" <<'PY' &
import http.server, socketserver, sys
class LocalServer(http.server.ThreadingHTTPServer):
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]
log = open(sys.argv[1], "a", buffering=1)
class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/appcast.xml":
            self.send_response(200)
            self.send_header("Content-Type", "application/rss+xml")
            self.end_headers()
            self.wfile.write(b'<?xml version="1.0"?><rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle" version="2.0"><channel><title>Ardia</title></channel></rss>')
            return
        log.write(f"{self.path} cookie={self.headers.get('Cookie', '')}\n")
        self.send_response(200)
        if self.path.startswith("/set"):
            self.send_header("Set-Cookie", "signed_carry=yes; Max-Age=31536000; Path=/")
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        seen = f'<img src="/seen{self.path}">'.encode() if not self.path.startswith("/seen") else b""
        self.wfile.write(b"<!doctype html><title>signed carry</title>ok" + seen)
    def log_message(self, *args):
        pass
server = LocalServer(("127.0.0.1", 0), Page)
print(server.server_port, flush=True)
server.serve_forever()
PY
server=$!
for _ in $(seq 1 50); do [ -s "$work/server.port" ] && break; sleep 0.1; done
port="$(head -1 "$work/server.port")"
[ -n "$port" ] || { [ -s "$work/server.err" ] && cat "$work/server.err" >&2; echo "error: the local server didn't start" >&2; exit 1; }
feed="http://127.0.0.1:$port/appcast.xml"

started=$(date +%s)
first="$(open_until_seen "$work/react-native/Ardia.app" "" "http://127.0.0.1:$port/set" /set "$work/www/requests.log" "$work/react-native.log" "$work/quit" ARDIA_INSTANCE="updateFeed=$feed")"
check "the React Native app, signed, loaded the page that sets the cookie" "$([ -n "$first" ] && echo 1 || echo 0)" "$first"
[ -n "$first" ] || explain_launch "$work/react-native.log" "$started" Ardia
security find-generic-password -s "Ardia Safe Storage" -a "Ardia" "$keychain" >/dev/null 2>&1 && ok=1 || ok=0
check "it created the Ardia Safe Storage item in the default keychain" $ok
cookies="$(sqlite3 -readonly "file:$data/Chromium/Default/Cookies?immutable=1" "select hex(substr(encrypted_value,1,3)) from cookies where name = 'signed_carry'" 2>/dev/null || true)"
check "the cookie is stored encrypted with the Safe Storage key (v10)" "$([ "$cookies" = 763130 ] && echo 1 || echo 0)" "${cookies:-no row}"
started=$(date +%s)
second="$(open_until_seen "$work/gpui/Ardia.app" "" "http://127.0.0.1:$port/check" /check "$work/www/requests.log" "$work/gpui.log" "$work/quit" ARDIA_UPDATE_FEED="$feed")"
[[ "$second" == *"signed_carry=yes"* ]] && ok=1 || ok=0
check "the GPUI app, signed like it, decrypted the cookie with the same keychain item and sent it" $ok "${second:-no request}"
[ "$ok" = 1 ] || explain_launch "$work/gpui.log" "$started" Ardia
[ -f "$data/gpui-adopted.json" ] && ok=1 || ok=0
check "the GPUI app kept its backup of the React Native documents first" $ok
exit $status
