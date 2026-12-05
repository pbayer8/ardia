chromium_src="${CHROMIUM_SRC:-$HOME/chromium-build/chromium_git/chromium/src}"
case "${AC_TARGET_OS:-mac}:${AC_TARGET_CPU:-arm64}" in
  mac:x64) chromium_out="out/Release_GN_x64" ;;
  *) chromium_out="out/Release_GN_arm64" ;;
esac
chromium_framework="${ARDIACORE_FRAMEWORK:-$chromium_src/$chromium_out/Chromium Framework.framework}"
