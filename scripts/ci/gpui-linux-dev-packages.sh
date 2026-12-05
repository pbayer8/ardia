#!/usr/bin/env bash
set -euo pipefail
archives=$1
mkdir -p "$archives/partial"
libraries=(xvfb xauth libxcb1-dev libx11-dev libx11-xcb-dev libxkbcommon-dev libxkbcommon-x11-dev
  libwayland-dev libfontconfig-dev libfreetype-dev libvulkan1 mesa-vulkan-drivers libasound2-dev libssl-dev dbus gnome-keyring pkg-config lld bubblewrap)
options=(-o Acquire::Retries=1 -o Acquire::http::Timeout=20 -o Acquire::https::Timeout=20
  -o "Dir::Cache::archives=$archives")
installed() {
  local package
  for package in "${libraries[@]}"; do
    [ "$(dpkg-query -W -f='${db:Status-Status}' "$package" 2>/dev/null)" = installed ] || return 1
  done
}
shopt -s nullglob
cached=("$archives"/*.deb)
if (( ${#cached[@]} )) && sudo dpkg --auto-deconfigure -i "${cached[@]}" && installed; then
  exit 0
fi
if ! sudo apt-get "${options[@]}" install -y -qq --no-install-recommends --download-only "${libraries[@]}"; then
  sources=()
  if [ -r /etc/apt/sources.list.d/ubuntu.sources ]; then
    sources=(-o Dir::Etc::sourcelist=/etc/apt/sources.list.d/ubuntu.sources -o Dir::Etc::sourceparts=-)
  fi
  sudo apt-get "${options[@]}" "${sources[@]}" update -qq
  sudo apt-get "${options[@]}" install -y -qq --no-install-recommends --download-only "${libraries[@]}"
fi
cached=("$archives"/*.deb)
if (( ${#cached[@]} )); then
  sudo dpkg --auto-deconfigure -i "${cached[@]}"
fi
installed
