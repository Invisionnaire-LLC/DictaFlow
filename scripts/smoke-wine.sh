#!/usr/bin/env bash
# Install the built Windows app in Wine, start it once, check that it works and uninstall it.
# Runs on the build machine itself, which has Wine. Wine is not Windows: this catches an app
# that doesn't install or start, not what only a real PC shows.
#
#   smoke-wine.sh path/to/DictaFlow_x64-setup.exe
#
# Installing Microsoft's web view takes over a minute, so a Windows folder that has it is kept
# in /srv/dictaflow/wine and copied for each test.
set -euo pipefail

SETUP="$(realpath "${1:?give the path of the installer}")"
MODEL="${MODEL:-/srv/dictaflow/work/models/ggml-large-v3-turbo-q8_0.bin}"
[[ -f "$MODEL" ]] || { echo "SMOKE FAILED: the speech model is not at $MODEL" >&2; exit 1; }
BASE=/srv/dictaflow/wine
TEMP="$(mktemp -d /srv/dictaflow/smoke-wine.XXXXXX)"
export DISPLAY=:96 WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml=" LANG=C.UTF-8

Xvfb "$DISPLAY" -screen 0 1440x900x24 -nolisten tcp -fbdir "$TEMP" >/dev/null 2>&1 &
SCREEN=$!
cleanup() {
  [[ -z "${SHOT:-}" ]] || cp "$TEMP/Xvfb_screen0" "$SHOT" 2>/dev/null || true
  WINEPREFIX="$TEMP/wine" timeout -k 2 10 wineserver -k 2>/dev/null || true
  kill "$SCREEN" 2>/dev/null || true
  rm -rf "$TEMP"
}
trap cleanup EXIT
sleep 1

WEBVIEW="drive_c/Program Files (x86)/Microsoft/EdgeWebView/Application"
if [[ ! -d "$BASE/$WEBVIEW" ]]; then
  rm -rf "$BASE"
  export WINEPREFIX="$BASE"
  wineboot -i >/dev/null 2>&1
  curl -fsSL -o "$TEMP/webview.exe" "https://go.microsoft.com/fwlink/p/?LinkId=2124703"
  timeout 240 wine "$TEMP/webview.exe" /silent /install || true
  wineserver -k || true
  [[ -d "$BASE/$WEBVIEW" ]] || { echo "SMOKE FAILED: the web view did not install" >&2; exit 1; }
fi
cp -a "$BASE" "$TEMP/wine"
export WINEPREFIX="$TEMP/wine"

INSTALLED="$WINEPREFIX/drive_c/users/$(id -un)/AppData/Local/DictaFlow"
DATA="$INSTALLED" # Windows gives both the same folder
LOG="$DATA/logs/app.log"
fail() {
  echo "SMOKE FAILED: $1" >&2
  tail -n 30 "$LOG" "$TEMP/output.log" >&2 2>/dev/null || true
  exit 1
}

timeout -k 5 60 wine "$SETUP" /S || fail "the installer stopped with status $?"
[[ -f "$INSTALLED/dictaflow.exe" ]] || fail "the app was not installed"

mkdir -p "$DATA/models"
ln -s "$MODEL" "$DATA/models/"
echo '{"hud_style":"classic","check_for_updates":false}' >"$DATA/settings.json"
cat "$MODEL" >/dev/null # Wine reads it slowly from a cold disk
wine "$INSTALLED/dictaflow.exe" >"$TEMP/output.log" 2>&1 &
APP=$!
# The web view starts a "renderer" once it shows a page. This is checked at the start because the
# web view may stop later: Wine lacks a part of Windows it draws with (DirectComposition).
page_open() { pgrep -f 'msedgewebview2\.exe.*--type=renderer' >/dev/null; }
for _ in $(seq 60); do
  page_open && break
  sleep 0.5
done
page_open || fail "the app's windows did not open"
for _ in $(seq "${WAIT:-480}"); do
  grep -q "whisper prewarm complete" "$LOG" 2>/dev/null && break
  kill -0 "$APP" 2>/dev/null || fail "the app stopped by itself"
  sleep 0.5
done
grep -q "whisper prewarm complete" "$LOG" || fail "the speech model did not load"
[[ -z "${KEEP_LOG:-}" ]] || cat "$LOG"

wine taskkill /F /IM dictaflow.exe >/dev/null 2>&1 || true
rm "$DATA/models/"* # links to the model that all builds share
echo '[]' | tee "$DATA/history.json" >"$DATA/models/stand-in.bin"
cp "$INSTALLED/uninstall.exe" "$TEMP/"
uninstall() { timeout -k 5 60 wine "$TEMP/uninstall.exe" /S "$@" _?="$(winepath -w "$INSTALLED")" || true; }
uninstall
[[ ! -f "$INSTALLED/dictaflow.exe" ]] || fail "the uninstaller left the app behind"
[[ -f "$DATA/settings.json" && -f "$DATA/history.json" ]] || fail "the uninstaller deleted the user's data unasked"
uninstall /DELETEAPPDATA
[[ ! -e "$DATA" ]] || fail "the uninstaller left data behind: $(find "$DATA" -type f | head)"
echo "SMOKE OK"
