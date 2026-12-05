---
name: verify-ui
description: Verify Ardia UI, motion, Liquid Glass, focus, keyboard, mouse, and gesture fixes with hidden instances, real input (cua-driver or control socket), lossless pixel checks, and max-FPS before/after video proof.
---

# Verify UI

Use this skill for any user-visible UI, layout, animation, Liquid Glass, focus, keyboard, mouse, or gesture bug or feature in Ardia. Never declare a UI/interaction fix done from code reading or mocked/synthetic tests alone.

## 1. Pick the Right Proof Method

| What changed | Required proof |
| --- | --- |
| Click, drag, focus, shortcut, menu, gesture | Reproduce and verify with real input (`cua-driver` on an unlocked Mac under `scripts/agent/locked pointer --wait 300 -- <script>`, or `ARDIA_TEST_INPUT=1` socket `input` for hidden instances). |
| Layout, hover, popover, sidebar, visual polish | Before/after capture across layouts (`scripts/agent/config-matrix`: vertical/horizontal tabs, docked/floating, minimalism on/off, light/dark, nested groups). |
| Animation, flicker, swipe, transition | Max-FPS recording analyzed with `.agents/skills/screen-recording-analysis/scripts/scan.sh` + zoomed crops of spike frames. |
| Liquid Glass | Real WindowServer / ScreenCaptureKit capture of **key** windows over an identical borderless pattern backdrop (`order(.below, relativeTo:)`), at native 2x resolution (`max_image_dimension: 0`). Never use `devSnapshotWindow` or `selfrec` layer mode for glass proof. |
| Soft glow, shadow, dark gradient | Lossless float readback (Metal texture / `CARenderer` into `rgba16Float`, or `cargo test -p ardia-app --lib power_up::glow_pixels`). Never judge banding from 8-bit `screencapture` or compressed video. |
| Locked screen fallback | `ARDIA_SHOTS=<dir> cargo test -p ardia-ui --test shots` + control socket state + explicitly list what still needs a visual check. |

## 2. Launch Safely (Never Steal Focus)

1. Use a short private data dir under `~` (under 82 bytes so `ArdiaControl.sock` stays under `MAX_SOCKET_PATH`).
2. If copying a real profile, delete `Chromium/Singleton*` and disable sync in the copy first.
3. Launch hidden:
   ```sh
   open -g -n \
     --env ARDIA_BACKGROUND=1 \
     --env ARDIA_DATA_DIR=~/scratch/verify-ui \
     --env ARDIA_REMOTE_DEBUGGING_PORT=9222 \
     --env ARDIA_TEST_INPUT=1 \
     --env ARDIA_FRAME_TAP=~/scratch/verify-ui/tap \
     /path/to/Ardia.app
   ```
4. Seed `session.json` before launch rather than sending shortcuts to change modes.
5. Wrap `screencapture` in `timeout 20`. Wrap ScreenCaptureKit recordings in `caffeinate -d -u -t 900` with a hard alarm, one recorder at a time, `desktopIndependentWindow:` filter only.

## 3. Produce Before/After Proof

1. Record the **old build failing** and the **new build passing** in the exact same state and crop.
2. Inspect decoded frames yourself (and run `screen-recording-analysis/scripts/scan.sh` on motion captures) to catch clipped text, overlap, flicker, or staging bugs in the "after".
3. Stitch before and after into a single MP4 (side-by-side or sequential; Homebrew `ffmpeg` lacks `drawtext`, so render labels via PNG + `overlay`).
4. For GitHub PRs, upload PNG strips to an orphan `media/<pr-or-issue>-<name>` branch (see `.agents/guides/git-and-prs.md`) and embed raw links in the PR body.

See `.agents/guides/verification.md` and `.agents/guides/gpui.md` for full launch variables, `cua-driver` caveats, and AccessKit/AX tree rules.
