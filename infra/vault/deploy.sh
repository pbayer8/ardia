#!/usr/bin/env bash
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
app="$here/../../apps/vault"
step="${1:-all}"
. "$here/../lib.sh"

case "$step" in
  all | build | deploy) ;;
  *) echo "usage: infra/vault/deploy.sh [build|deploy]" >&2; exit 64 ;;
esac

if [ "$step" != deploy ]; then
  pnpm -C "$app" install --frozen-lockfile --ignore-workspace
  (cd "$app" && node --no-warnings --test "test/*.test.ts")
  node --no-warnings --test "$here/test/"*.test.mjs
  rsync -a --delete --exclude node_modules --exclude test --exclude README.md "$app/" "$here/app/"
fi
if [ "$step" != build ]; then
  cd "$here"
  hexclave_deploy
fi
