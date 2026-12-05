---
name: live-progress
description: >-
  Maintain a live, self-updating progress board for long-running or multi-part work in T3 Code
  (builds, multi-agent refactors, migrations, benchmark ratchets). Use it instead of re-posting
  status prose or one-shot charts whenever work spans more than a few minutes, has dependent
  tasks, runs a long build or test loop, or fans out to subagents. Derived from the Data Viz
  `visualize` skill (Codex and Cursor), with live probes, pass scoping, and an honest ETA added.
---

# Live progress

This skill is the Data Viz `visualize` skill adapted for work that keeps moving. `visualize`
produces one immutable picture. A progress board is **one durable page per thread** that you
patch incrementally while probes on the server keep its numbers live. The user sees it in the
Live Progress panel (`/progress`). A themed `progress.html` is kept on disk for every board.

It is backed by the `local.live-progress` T3 Code plugin. Call its commands through
`plugins_invoke` with `id: "local.live-progress"`, a `method`, and an `input`.

## When to use it

| Situation | Use |
| --- | --- |
| A static answer: a table, a comparison, or one chart | Markdown, Mermaid, or `visualize` / `html_render` |
| Work that lasts longer than ~5 minutes, or tasks that depend on each other | **live-progress** |
| A long build or test loop (Chromium, LLVM, Rust, a CI repro) | **live-progress** with `run.start` and a build probe |
| Fan-out to subagents or delegated threads | **live-progress** with `ownerThreadId` on each node |
| A status snapshot for mobile, chat, or Discord | `board.snapshot`, then `html_render` on its `html` |

Create one board per thread, then keep it current. Do not rebuild it from scratch or post the
same status as prose in chat. The board is the status.

## Inherited visual constitution (from `visualize`)

The renderer already follows these rules. Keep them if you supply `customViewHtml`.

- Flush, transparent canvas. No outer card, hero banner, gradient, glow, or decorative shadow.
- Only semantic theme tokens: `--background`, `--foreground`, `--card`, `--muted`,
  `--muted-foreground`, `--border`, `--accent`, `--primary`, `--success`, `--warning`,
  `--destructive`, `--info` (each with `-foreground`), `--chart-1..6`, `--radius`,
  `--font-sans`, `--font-mono`. Never write hex colors. T3 pushes its live theme into the frame.
- Font weights 400 and 500 only. Use sentence case. Put `tabular-nums` on every number,
  counter, rate, ETA, and diff.
- Borderless tracks and bars. Fluid CSS grid from 320 px to 1024 px. Never use fixed-`viewBox`
  SVG layouts.
- Each hue has one job: success for done, info for active, warning for needs-you, destructive
  for failed, and neutral for blocked. Always pair color with a text label.
- No looping or continuously repainting animation.
- Never invent data. A value comes from you, with a source, or from a probe binding.

## Board contract

The panel shows these regions in order. Empty regions are omitted.

1. **Header**: `title`, a `phase` pill, and two freshness badges (`Live · 2s ago` from probes,
   `Plan · 4m ago` from your last patch). The board flags itself when your plan lags an
   active run.
2. **KPI strip**: 2–4 peer `kpis`, a progress bar (`progress`, or build steps by default), and
   an **honest ETA** line.
3. **Needs you** (`decisions`) and **Biggest blocker** (`blocker`) rails.
4. **Active run** strip: step counter and 10-minute rate, or a heavy-step line. It shows
   current-pass errors only, earlier passes as one-line chips, and host load.
5. **Task view** tabs: Tree (grouped by `group`, such as waves), Active (unfinished work by
   urgency), and All. Statuses are `done`, `active`, `ready`, `blocked`, `failed`, and
   `needs-you`.
6. Collapsed sections: Landed wins (`highlights`), Diff churn (git probe), Shipped, Past
   passes, and Recent changes.

### Rules for maintaining the board

- **Patch incrementally.** `board.patch` merges. `upsertNodes` changes only the fields you send.
  `kpis`, `highlights`, `shipped`, and `probes` upsert by id. `decisions` is replaced as a
  whole. `removeIds` deletes by id. `view` is sticky until you set it again. Pass
  `expectedRev` when another agent may be writing. A conflict means you read the board again
  and retry.
- **Bind, don't hardcode.** Never type step counts, CPU, memory, diff stats, or subagent
  states into the board. Bind them: `{"probe": "build", "field": "done", "format": "int"}`.
  The field names are listed under Probes below.
- **Count each task once.** A shared prerequisite is one node that others reference in
  `blockedBy`. When all of a node's blockers are done, it shows as **Unlocked / Ready**. Ready
  is a first-class state: it means work can start now.
- **Subagents are ground truth.** Set `ownerThreadId` on a node a subagent owns. The node then
  follows that thread: running means active, waiting on input means needs-you, and idle after
  running means done. Your prose cannot override it.
- **Honest ETA.** Give a range plus `driver`, `confidence` (`low`, `med`, or `high`), and
  `basis`. An ETA missing any of these is stored as *unavailable*. Send `unavailableReason` when
  you can't estimate. During a single long step (a link or LTO), the step ETA pauses on its own.
  Never show `∞`.
- **Before → after.** Record landed wins as `highlights` with `before`, `after`, and `delta`,
  for example `3,061 → 365 (−88%)`.
- **Close it.** Call `board.close` when the work ends. Closing freezes the final page and stops
  probes. A `board.patch` with `reopen: true` resumes the board.

## Commands

| Method | Input | Notes |
| --- | --- | --- |
| `board.get` | `{threadId, sinceRev?, sinceHtmlHash?, includeHtml?}` | Returns `{unchanged:true}` (~60 bytes) when nothing moved, or `{missing:true}` when no board exists. |
| `board.patch` | `{threadId, title?, subtitle?, phase?, view?, kpis?, progress?, eta?, decisions?, blocker?, upsertNodes?, removeIds?, highlights?, shipped?, probes?, customViewHtml?, workspaceRoot?, expectedRev?, summary?, reopen?}` | `null` clears an optional field. `summary` labels the change in Recent changes. |
| `run.start` | `{threadId, label, runId?, phaseName?, logPath?, pid?, expectedRange?}` | Opens a new pass and attaches `build` and `proc` probes. Earlier errors move to history. |
| `run.end` | `{threadId, status: "succeeded"\|"failed"\|"cancelled", runId?, summary?, nextPhase?}` | Stops the step ETA and keeps the pass in history. |
| `board.snapshot` | `{threadId}` | Returns `{html, htmlPath, title, rev}`. Pass `html` to `html_render`. |
| `board.close` | `{threadId}` | Freezes the board and keeps `progress.html` readable. |

## Probes

Probes run on the server only while someone is watching or a run is active. None of them run a
shell.

| kind | Spec | Fields to bind |
| --- | --- | --- |
| `build` | `logPath` (Ninja, autoninja, or Siso log), `pid?`, `match?`, `expectedRange?` | `done`, `total`, `pct`, `rate` (steps/min), `etaSec`, `errorCount`, `passNumber`, `cores`, `rssBytes`, `flatSec` |
| `proc` | `pid`, `match?` (for example `["ld64.lld","clang"]`) | `cores`, `rssBytes`, `count`, `top` |
| `git` | `baseRef` (for example `origin/main`), `includeUncommitted?` (default true), `cwd?` | `filesChanged`, `insertions`, `deletions`, `net`, `uncommittedFiles` |
| `threads` | none | `subagents`, `running`, `needsInput`, `rootStatus` |
| `system` | none | `load1`, `cores`, `memUsedBytes`, `memTotalBytes`, `diskFreeBytes` |
| `file` | `path`, `mode: "json"\|"tail"`, `pattern?` | Top-level JSON numbers and strings, or `matches` and `last` |

Paths must resolve inside the workspace (the thread's worktree or `workspaceRoot`), the system
temp directory, `/tmp`, or the plugin's data directory. Symlinks that escape these roots are
rejected. A build log is never read whole. Each sample reads only new bytes, at most 256 KiB.

**Pass scoping.** A new pass starts on `run.start`, or when the log is replaced or truncated,
when steps regress, when the total shrinks, or when a finished build prints progress again.
Siso's growing total does not start a new pass. A pass's errors never appear in a later pass.

**Heavy step.** When steps stay flat for more than 25 s while the tracked tree uses at least
half a core, the build reads
`Single long step · ld64.lld · 12.5 cores · 13.1 GB · 8m · usually 14–23 min` instead of
stalled. The build counts as idle only when both steps and CPU are flat.

## Examples

### Chromium build with Siso and ThinLTO

```json
{"id":"local.live-progress","method":"run.start","input":{
  "threadId":"<thread>","label":"autoninja -C out/Release chrome","phaseName":"Compile",
  "logPath":"/tmp/chrome-build.log","pid":41200,"expectedRange":"14–23 min link"}}
```

```json
{"id":"local.live-progress","method":"board.patch","input":{
  "threadId":"<thread>","title":"Chromium release build","phase":"Compile",
  "kpis":[
    {"id":"steps","label":"Build steps","value":{"probe":"build","field":"done","format":"int"}},
    {"id":"rate","label":"Rate","value":{"probe":"build","field":"rate","format":"rate"}},
    {"id":"errors","label":"Errors this pass","value":{"probe":"build","field":"errorCount"},"tone":"destructive"}],
  "eta":{"range":"35–50 min","driver":"compile steps then ThinLTO link","confidence":"med",
         "basis":"10-min step rate plus last 3 links at 14–23 min"},
  "probes":[{"kind":"system"},{"kind":"proc","id":"link","pid":41200,"match":["ld64.lld","clang"]}]}}
```

When the build fails, call `run.end` with `"failed"`, fix the error, then call `run.start`
again. The board shows *Pass 1 failed · 5 errors* as a chip, and Pass 2 starts with no errors.

### Multi-agent wave refactor

```json
{"id":"local.live-progress","method":"board.patch","input":{
  "threadId":"<thread>","title":"Store refactor","view":"tree",
  "upsertNodes":[
    {"id":"schema","title":"Shared schema module","group":"Wave 1","status":"done","prNumber":4812},
    {"id":"store","title":"Move store onto schema","group":"Wave 2","status":"active",
     "blockedBy":["schema"],"ownerThreadId":"<child-thread>","ownerLabel":"Subagent A"},
    {"id":"ui","title":"Keyed tree rendering","group":"Wave 2","status":"blocked","blockedBy":["schema"]},
    {"id":"migrate","title":"Migrate stored boards","group":"Wave 3","status":"blocked","blockedBy":["store","ui"]}],
  "decisions":[{"id":"cache","title":"Cache policy","ask":"Keep 30 s after the last poll, or drop on close?",
                "options":["30 s grace","Drop on close"],"urgency":"blocking"}],
  "probes":[{"kind":"threads"}]}}
```

`ui` shows as **Unlocked** because `schema` is done. If nothing is running, the composer banner
says "1 task unlocked — nothing running".

### Diff-stat ratchet

```json
{"id":"local.live-progress","method":"board.patch","input":{
  "threadId":"<thread>","probes":[{"kind":"git","baseRef":"origin/main"}],
  "kpis":[{"id":"net","label":"Net lines","value":{"probe":"git","field":"net","format":"int"}}],
  "highlights":[{"id":"store-lines","label":"Store module","before":"3,061","after":365,"delta":"−88%"}]}}
```

### Snapshot for mobile or chat

Call `board.snapshot`, then pass the returned `html` to `html_render`. The page is
self-contained, follows the theme, and needs no network access.

## Custom views (escape hatch)

`customViewHtml` replaces the built-in layout with your own HTML fragment. The page keeps the
same CSP, theme sync, and live bridge. Bind elements with `data-live="probes.build.metrics.done"`
(plus an optional `data-live-format`), `data-live-bar="<path to a 0–100 value>"`, and
`data-live-state="<path>"`. You can also define `window.onProgressUpdate(state, prev)`. Use it
only when the built-in board cannot answer the user's question.
