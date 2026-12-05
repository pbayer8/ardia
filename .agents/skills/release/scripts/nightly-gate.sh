#!/usr/bin/env bash
# The nightly's quick perf gate on the bench Mac: CI's dry-run candidate against the previous published nightly.
#
#   .claude/skills/release/scripts/nightly-gate.sh <version> <dry-run id> [--host mini] [--previous <version>] [--fresh]
#   .claude/skills/release/scripts/nightly-gate.sh <version> --dmg <Ardia-<version>.dmg> [--host mini] [--fresh]
#
# Downloads the dry run's release artifact (gh), copies its DMG and this checkout's perf tooling to <host>
# (~/ardia-scratch/ng/<key>/<attempt>), runs scripts/benchmarks/desktop/quick-gate.sh
# there detached under the perflab lock, waits for it (NIGHTLY_GATE_DEADLINE seconds, default 2400), prints the verdict
# table and exits with the gate's status: 0 pass, 1 a row fails (don't publish; report the rows), 2 invalid (rerun),
# 75 the lock stayed busy, 76 the deadline passed (the gate keeps running there; rerun this to read it). Copies the
# verdict to dist/<version>-gate/verdict.md. Reuses a finished pass/fail verdict only when the candidate DMG and
# control match; invalid/errored runs and --fresh start a new attempt in its own directory.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(git -C "$here" rev-parse --show-toplevel)"
usage() { sed -n '2,/^set /p' "$0" | sed '$d; s/^# \{0,1\}//'; exit "${1:-64}"; }
version="" run="" dmg="" host=mini previous="" fresh=0
while [ $# -gt 0 ]; do
  case "$1" in
    -h | --help) usage 0 ;;
    --host) host="${2:?}"; shift 2 ;;
    --dmg) dmg="${2:?}"; shift 2 ;;
    --previous) previous="${2:?}"; shift 2 ;;
    --fresh) fresh=1; shift ;;
    -*) usage ;;
    *) if [ -z "$version" ]; then version="$1"; elif [ -z "$run" ]; then run="$1"; else usage; fi; shift ;;
  esac
done
[ -n "$version" ] && { [ -n "$run" ] || [ -n "$dmg" ]; } || usage
local_dir="$root/dist/$version-gate"
mkdir -p "$local_dir"
if [ -z "$dmg" ]; then
  gh run download "$run" -R ardia-browser/ardia -n release -D "$local_dir/artifact" || { echo "nightly-gate: couldn't download run $run's release artifact" >&2; exit 10; }
  shopt -s nullglob
  dmgs=("$local_dir"/artifact/Ardia-*.dmg)
  shopt -u nullglob
  dmg="${dmgs[0]:-}"
fi
[ -s "$dmg" ] || { echo "nightly-gate: no DMG to gate" >&2; exit 10; }
dmg_sha="$(shasum -a 256 "$dmg" | awk '{ print $1 }')"
prev_id="${previous:-auto}"
prev_id="${prev_id//[^A-Za-z0-9._-]/_}"
key="$(printf '%s:%s:%s' "$version" "$dmg_sha" "$prev_id" | shasum -a 256 | cut -c1-6)"
base="ardia-scratch/ng/$key"
attempt=""
if [ "$fresh" = 0 ]; then
  existing="$(ssh "$host" bash -s -- "$base" <<'EOF'
set -euo pipefail
base="$HOME/$1"
current="$(cd "$base/current" 2>/dev/null && pwd -P || true)"
if [ -n "$current" ]; then
  if [ -f "$current/status" ]; then
    saved="$(cat "$current/status" 2>/dev/null || true)"
    if [ "$saved" = 0 ] || [ "$saved" = 1 ]; then
      printf 'reuse:%s:%s\n' "$saved" "$current"
      exit 0
    fi
  elif [ -f "$current/runner.pid" ]; then
    rpid="$(cat "$current/runner.pid" 2>/dev/null || true)"
    if [ -n "$rpid" ] && kill -0 "$rpid" 2>/dev/null; then
      printf 'attach:%s\n' "$current"
      exit 0
    fi
  fi
fi
printf 'new\n'
EOF
)" || exit 10
  case "$existing" in
    reuse:0:* | reuse:1:*)
      rest="${existing#reuse:}"
      saved_status="${rest%%:*}"
      saved_dir="${rest#*:}"
      ssh "$host" bash -s -- "$saved_dir" <<'EOF' | grep -v '^\[bench' | tee "$local_dir/verdict.md"
cat "$1/gate.log" 2>/dev/null || true
EOF
      exit "$saved_status"
      ;;
    attach:*)
      attempt="${existing#attach:}"
      echo "nightly-gate: a gate for $version is already running on $host; reading it"
      ;;
    new) ;;
    *)
      echo "nightly-gate: unexpected state on $host: $existing" >&2
      exit 10
      ;;
  esac
fi
if [ -z "$attempt" ]; then
  attempt_rel="$base/a$(printf '%04x' $((RANDOM % 65536)))"
  attempt="$(ssh "$host" bash -s -- "$attempt_rel" <<'EOF'
set -euo pipefail
dir="$HOME/$1"
mkdir -p "$dir/repo"
if [ ! -d "$dir/repo/.git" ]; then git -C "$dir/repo" init -q; fi
touch "$HOME/ardia-scratch/ng/.metadata_never_index"
printf '%s\n' "$dir"
EOF
)" || exit 10
  (cd "$root" && rsync -a --no-times --checksum -R scripts/benchmarks/desktop scripts/lib scripts/agent package.json "$host:$attempt_rel/repo/") || exit 10
  rsync -a "$dmg" "$host:$attempt_rel/candidate.dmg" || exit 10
  ssh "$host" bash -s -- "$attempt" "$base" "$previous" <<'EOF' || exit 10
set -euo pipefail
dir="$1"
base="$HOME/$2"
previous="${3:-}"
cd "$dir"
nohup zsh -lc '
  dir="$1"
  base="$2"
  previous="${3:-}"
  printf "%s\n" "$$" > "$dir/runner.pid"
  ln -sfn "$dir" "$base/current"
  args=("$dir/candidate.dmg" --out "$dir/g")
  if [ -n "$previous" ]; then args+=(--previous "$previous"); fi
  "$dir/repo/scripts/benchmarks/desktop/quick-gate.sh" "${args[@]}"
  rc=$?
  printf "%s\n" "$rc" > "$dir/status.tmp"
  mv "$dir/status.tmp" "$dir/status"
' _ "$dir" "$base" "$previous" > "$dir/gate.log" 2>&1 < /dev/null &
EOF
fi
echo "nightly-gate: running on $host ($attempt/gate.log)"
deadline=$(( $(date +%s) + ${NIGHTLY_GATE_DEADLINE:-2400} ))
status=""
while [ "$(date +%s)" -lt "$deadline" ]; do
  status="$(ssh "$host" bash -s -- "$attempt" <<'EOF' 2>/dev/null || true
cat "$1/status" 2>/dev/null || true
EOF
)"
  [ -n "$status" ] && break
  sleep 30
done
ssh "$host" bash -s -- "$attempt" <<'EOF' | grep -v '^\[bench' | tee "$local_dir/verdict.md"
cat "$1/gate.log" 2>/dev/null || true
EOF
[ -n "$status" ] || { echo "nightly-gate: still running after the deadline; rerun this to read it" >&2; exit 76; }
exit "$status"
