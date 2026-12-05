# Verification, Hidden Instances, and Visual Proof

Every fix starts from a failing test or real reproduction on the real code path (never a direct handler call or mock), and you verify it fails again with the fix reverted before pushing. Every user-visible fix ends with before/after visual proof (video or lossless pixels) across every layout and mode it touches.

## Never Steal Focus: Hidden Instances

Launch test builds only as background instances with an isolated scratch data dir:

```sh
open -g -n \
  --env ARDIA_BACKGROUND=1 \
  --env ARDIA_DATA_DIR=~/scratch/data \
  --env ARDIA_REMOTE_DEBUGGING_PORT=9222 \
  --env ARDIA_TEST_INPUT=1 \
  /path/to/Ardia.app
```

Or directly: `<app>/Contents/MacOS/ardia --background --data-dir ~/scratch/data` (`--mock-engine` skips Chromium).

- **`open -g` alone is not enough**: `ARDIA_BACKGROUND=1` makes the process `BackgroundOnly` and keeps all windows (including Chrome bubbles, PiP, sheets) at layer `-1000000` behind every other app. `lsappinfo front` must never show your PID.
- **Short private `ARDIA_DATA_DIR` under `~`**: `<data dir>/ArdiaControl.sock` fails silently above 100 bytes (`MAX_SOCKET_PATH`), leaving ~82 bytes for `ARDIA_DATA_DIR`. World-writable parent dirs (straight in `/tmp`) are refused too.
- **Never copy a live profile without scrubbing it**: a copy of `~/Library/Application Support/com.ardia.browser` contains `Chromium/SingletonLock`, `SingletonSocket`, and `SingletonCookie` symlinks pointing at the live browser — launching on it talks to the live app. Delete `Chromium/Singleton*` and disable sync in the copy first.
- **Never touch user state**: never touch the live profile, keychain, sync folder, general pasteboard (use a named pasteboard), `~/Downloads`, `~/Documents`, or `~/Desktop`. Never click a macOS permission dialog. Never register global extension shortcuts in test instances.
- **LaunchServices copies**: if a test exercises URL/file handlers or Finder Open With (`--env` isn't passed), give the test copy a unique bundle ID, distinct `CFBundleName`, and `LSEnvironment` with its scratch `ARDIA_DATA_DIR`, re-sign, and run `lsregister -f`.
- **Camera/mic tests**: use Chrome's fake devices on a copy signed ad hoc without device entitlements so macOS never raises a real consent dialog.

## Driving a Hidden GPUI Build

- **Control socket**: `<data dir>/ArdiaControl.sock` accepts newline-delimited JSON (`{"method":"methods"}` lists every method). Background instances refuse `eval_command` — use dedicated methods (`apply`, `tabs.*`, `peek.*`, `settings.set`) or seed `session.json` before launch (see `scripts/agent/config_matrix/live.py`).
- **Real input via socket**: with `ARDIA_TEST_INPUT=1`, send `{"method":"input","params":{"actions":[{"type":"move|click|key|text",...}]}}` in window points from top-left (`"native":true` posts an AppKit event directly to the window without moving the real pointer).
- **Aim at settled bounds**: a state change (a drop, a pin) is reported before the sidebar finishes sliding rows to their new places, so an accessibility read right after it can return a row mid-slide and the next press lands on its neighbour. Read the source and target through a helper that waits for the bounds to hold still (`steady` in `scripts/gpui-ux-invariants.mjs`) before sending `down`.
- **Right-button injected input**: `"native":true` on `click`, `down`, `up`, `drag` or key sends an AppKit event to the window without moving the real pointer. Right-button events go through the app's `sendEvent:`, so its event monitors see them. Drive a mouse gesture with `down`, a few `drag`s and `up` with `"button":"right"`; `status` then reports `mouseGesture`. These are injected AppKit events, not a real mouse. `input` works with program control off, but `status` needs it: seed `cliControl: true` in the scratch profile's settings.
- **Trackpad scroll**: `scripts/agent/trackpad <pid> <window-id> <x> <y> <dy> <steps> [end|hold|momentum|retouch …]` posts phased two-finger scroll events without moving the pointer or activating the app. Run `node scripts/page-stretch-check.mjs <app>` to check that a page springs back and takes clicks where it is drawn after a quick second touch over a cross-site iframe.
- **Page context menus**: launch with `ARDIA_TEST=contextMenu`, right-click over CDP (`Input.dispatchMouseEvent`), read `<data>/context-menu.json`, write `<label>\t0\n` to `<data>/context-menu.json.pick`, and right-click again (the `.pick` file is consumed synchronously, exposing menu-build races).
- **Pages over CDP**: `ARDIA_REMOTE_DEBUGGING_PORT` works only on scratch data dirs (`ac_main_delegate.cc` strips automation/debugging switches on real profiles).

## Real Input with `cua-driver` and Shared Screen Locks

Use `cua-driver` (install/update via `ardia skills install --auto`) from the start for UI, focus, keyboard, mouse, and gesture bugs — never dismiss an interaction bug from code reading or synthetic tests alone.

- **Pointer lock**: always gate real-input or screen-recording runs on the lock with `&&`, never `;`:
  - Preferred: `scripts/agent/locked pointer --wait 300 -- <script>` (lock lifetime equals script lifetime).
  - If using `--take`: `locked pointer --take <you> --ttl N --wait S && { ... ; locked pointer --release <you>; }`. A timed-out take exits non-zero; chaining with `;` steals the screen from another agent.
  - Scripts handed to an agent that already holds the lock must not call `--take` again (deadlocks).
- **`cua-driver` caveats**:
  - Background layer `-1000000` windows refuse `cua-driver` keyboard input (`window_not_key`) and `bring_to_front`; use socket `input` for hidden windows or test visibly on an unlocked test Mac under the pointer lock.
  - Desktop-scope `move_cursor` warps the pointer without firing `mouseMoved` events (won't trigger auto-hide edge hover); use socket `move` or a drag action.
  - `type_text` into a GPUI field needs `x,y` to focus it first; `hotkey` accepts `","` for `Cmd+,`.
  - `get_window_state` downscales by default — pass `"max_image_dimension": 0` for native 2x pixels. Window captures run ~180 ms apart (cannot catch 50–260 ms flashes; use in-app marks/tests for sub-frame glitches).
  - Video recording requires a persistent MCP bridge (`cua-driver mcp`); CLI one-shots return focus immediately after each command.

## Filming, Liquid Glass, and Locked-Screen Captures

- **Keep hidden GPUI drawing**: covered windows stop drawing, so `screencapture -l <windowID> -o` returns a stale frame. Launch with `ARDIA_FRAME_TAP=<scratch>` alongside `ARDIA_BACKGROUND=1` to keep frames updating. Note: the tap MP4 itself has only GPUI's layer (missing webpage content and native glass); use WindowServer captures for shareable proof and inspect a decoded frame before sharing.
- **Liquid Glass requires WindowServer / ScreenCaptureKit**: `devSnapshotWindow` and layer-mode `selfrec` drop Liquid Glass rims/bodies/shadows. Compare **key** windows (inactive `NSGlassEffectView` hides rim/alpha errors) over an identical borderless pattern backdrop placed directly below each window (`order(.below, relativeTo:)`), captured at native 2x resolution (`max_image_dimension: 0`).
- **ScreenCaptureKit rules**:
  - Call `_ = NSApplication.shared` before creating `SCContentFilter(desktopIndependentWindow:)`.
  - Run only one SCK recorder at a time, wrapped in `caffeinate -d -u -t 900` with a hard alarm/deadline (display sleep hangs `stopCapture`).
  - Always use `desktopIndependentWindow:` — never an app or display filter (leaks other windows).
- **Locked screen**: wrap `screencapture` in `timeout 20` (hangs when locked). When locked, render views headless with `ARDIA_SHOTS=<dir> cargo test -p ardia-ui --test shots`, verify state via control socket, and explicitly list what still needs a visual check.
- **Frame analysis**: use `.agents/skills/screen-recording-analysis/` (`scan.sh` at max native FPS + zoomed crops) whenever inspecting screen recordings or verifying animations/flickers. Homebrew `ffmpeg` lacks `drawtext`; render captions as PNGs and overlay them.
- **Before/after proof**: record old-failing and new-passing in identical state, stitch side-by-side or sequentially with `ffmpeg`, and watch your own frames for clipped/overlapping UI or staging bugs.

## Scale, Configuration Matrix, and Design Variants

- **Scale**: real power-user profiles have **multiple profiles with ~400 fully loaded tabs each**. Run perf, drag, and memory checks at 400+ tabs per profile across multiple profiles before calling a perf fix done. Never time smoothness on battery (Chrome caps at 30 fps under battery saver).
- **Configuration matrix**: verify UI/motion changes across vertical and horizontal tabs, docked and floating sidebar, minimalism on and off, light and dark themes, and nested groups (`scripts/agent/config-matrix`). Report default-only checks honestly as default-only.
- **Design variants workflow**: when asked for UI/UX options, build 4 genuinely distinct working variants behind a dev-only floating switcher (`?variant=<id>`, `Opt+1..4`, persisted in `localStorage`, plus a temporary `layout` telemetry field). Once one is chosen, delete all losing variants, the switcher wiring, and the temporary field.

## Security Boundaries and Telemetry

- **Boundary tests**: any code accepting data from a page, frame, device, app, plugin, or control socket gets a row in `apps/browser/src/boundaries.json` and runs shared hostile inputs checked at the sink.
- **Telemetry**: every feature and fix ships with consent-gated telemetry (`crates/ardia-telemetry` on macOS, `apps/browser/src/state/telemetry` on shared UI): use counts, timings, enums, and flags only — never URLs, titles, page content, or free text. Update "What's Sent" copy when adding events/fields and note what metric to watch in the PR.

## Launch Variables Quick Reference

The GPUI app (`crates/ardia-app/src/cli.rs`) and engine (`ac_launch_switches.cc`, `scripts/lib/instance.mjs`) share this launch contract (`ARDIA_TEST` and `ARDIA_TRACE` apply only to non-distribution builds on a scratch `ARDIA_DATA_DIR` with `--use-mock-keychain`):

- `ARDIA_DATA_DIR=<dir>`: isolated profile, documents, defaults, mock keychain, Sparkle state (Debug builds require it).
- `ARDIA_BACKGROUND=1`: hidden test instance (background-only, layer `-1000000`, logged menus/panels).
- `ARDIA_REMOTE_DEBUGGING_PORT=<port>`: DevTools/CDP port (scratch data dir only).
- `ARDIA_MOCK_ENGINE=1` / `ARDIA_TEST_INPUT=1` / `ARDIA_FRAME_TAP=<dir>` / `ARDIACORE_FRAMEWORK=<path>`.
- `ARDIA_INSTANCE=<k=v,...>`: `chromiumSwitches`, `downloadsDir`, `updateFeed`, `allowAudio`, `allowOcclusion`, `releaseNotes`, `cliHome`, `cliBinDir`, `cliUrl`, `syncFolder`, `sharedFolders`, `importSourceDir`, `importSafariHome`.
- `ARDIA_SWITCHES=<name=on|off,...>`: kill switches and experiments (honored in every build).
- `ARDIA_TRACE=<keys>`: `visibility`, `pip`, `pipZoom`, `trafficLights`, `profileGate`.
- `ARDIA_TEST=<keys>`: `keychain=file`, `safeStorageAnswer=start-over`, `reauth=granted`, `contextMenu`, `appMenu`, `appDialog`, `controlDoorbell`, `cdpTabsVisible`, `nativeDragRefused`, `bundledPlugins=<dir>`, `systemMediaPermission=denied|ask|ask-slow`, `systemLocationPermission=ask|denied|granted`, `screenRecording=allowed|denied`, `bluetoothChooser`, `mediaRouteProvider`, `externalProtocolNoLaunch`, `externalProtocolApp=<path>`, `applyProfileGate`, `pipSelfTest=...`, `fakeFullScreenMs=<ms>`, `shadersKeyWindow`, `peekStrict`, `peekMesh=...`, `peekReady=never`, `peekReduceMotion`, `peekSlow=<n>`, `importSecret=...`, `importDiaBundleId=...`, `importDiaWindows=...`, `applePasswordsPanel`, `systemPanelRace`, `loginsDelay=...`, `onboarding`, `whatsNew`, `telemetry`.
