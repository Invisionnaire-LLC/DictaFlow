#!/usr/bin/env bash
# Start a built app once and check that it works: it stays up, shows its windows, loads the
# speech model and quits cleanly. It runs with a temporary home folder and an unused hotkey, so
# an installed DictaFlow, its settings and its history are left alone.
#
#   ./scripts/smoke-macos.sh path/to/DictaFlow.app
set -euo pipefail

BIN="${1:?give the path of the app}/Contents/MacOS/dictaflow"
MODEL="${MODEL:-$HOME/Library/Application Support/DictaFlow/models/ggml-large-v3-turbo-q8_0.bin}"
TEMP="$(mktemp -d /tmp/dictaflow-smoke.XXXXXX)"
DATA="$TEMP/Library/Application Support/DictaFlow"
LOG="$TEMP/Library/Logs/DictaFlow/app.log"
PID=""

cleanup() {
  [[ -z "$PID" ]] || kill "$PID" 2>/dev/null || true
  rm -rf "$TEMP"
}
trap cleanup EXIT
fail() {
  echo "SMOKE FAILED: $1" >&2
  tail -20 "$LOG" "$TEMP/output.log" >&2 2>/dev/null || true
  exit 1
}

[[ -f "$MODEL" ]] || fail "the speech model is not on this Mac yet; open DictaFlow once first"
mkdir -p "$DATA/models" "$TEMP/Library/LaunchAgents"
ln -s "$MODEL" "$DATA/models/"
cat >"$DATA/settings.json" <<'JSON'
{"hotkey":{"code":"F19","modifiers":["Control","Alt","Shift"]},"hud_style":"classic","check_for_updates":false}
JSON

HOME="$TEMP" CFFIXED_USER_HOME="$TEMP" "$BIN" >"$TEMP/output.log" 2>&1 &
PID=$!
for _ in $(seq 120); do
  grep -q "whisper prewarm complete" "$LOG" 2>/dev/null && break
  kill -0 "$PID" 2>/dev/null || fail "the app stopped by itself"
  sleep 0.5
done
grep -q "whisper prewarm complete" "$LOG" || fail "the speech model did not load"

WINDOWS="$(osascript -l JavaScript -e "
  ObjC.import('CoreGraphics');
  const all = ObjC.deepUnwrap(ObjC.castRefToObject(\$.CGWindowListCopyWindowInfo(0, 0)));
  all.filter((w) => w.kCGWindowOwnerPID == $PID && w.kCGWindowIsOnscreen).length")"
[[ "$WINDOWS" -ge 1 ]] || fail "the pill did not appear"

# The same request macOS sends for Quit.
osascript -l JavaScript -e "
  ObjC.import('AppKit');
  \$.NSRunningApplication.runningApplicationWithProcessIdentifier($PID).terminate" >/dev/null
for _ in $(seq 40); do
  kill -0 "$PID" 2>/dev/null || break
  sleep 0.25
done
kill -0 "$PID" 2>/dev/null && fail "the app did not quit"
STATUS=0
wait "$PID" || STATUS=$?
PID=""
[[ "$STATUS" == 0 ]] || fail "the app crashed while quitting (status $STATUS)"
echo "SMOKE OK"
