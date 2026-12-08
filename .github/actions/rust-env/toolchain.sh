#!/usr/bin/env bash
set -euo pipefail
exec >"$RUST_TOOLCHAIN_LOG" 2>&1 </dev/null
trap 'printf "%s\n" "$?" >"$RUST_TOOLCHAIN_STATUS.part" && mv "$RUST_TOOLCHAIN_STATUS.part" "$RUST_TOOLCHAIN_STATUS"' EXIT
if ! command -v rustup >/dev/null && [ ! -x "$HOME/.cargo/bin/rustup" ]; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none --no-modify-path
fi
export PATH="$HOME/.cargo/bin:$PATH"
if [ -n "$TOOLCHAIN" ]; then
  rustup toolchain install "$TOOLCHAIN" --profile minimal
  rustup override set "$TOOLCHAIN"
else
  rustup toolchain install --profile minimal
fi
if [ -n "$COMPONENTS" ]; then
  read -r -a comp_list <<<"$COMPONENTS"
  rustup component add "${comp_list[@]}"
fi
if [ -n "$TARGET" ]; then
  rustup target add "$TARGET"
fi
