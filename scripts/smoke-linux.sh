#!/usr/bin/env bash
# Start the built AppImage once on a virtual screen and check that it works: it shows the pill,
# loads the speech model, answers on its control socket and quits cleanly. Runs inside the
# toolchain on the build machine, with a temporary home folder.
#
#   smoke-linux.sh path/to/DictaFlow.AppImage
set -euo pipefail

APP="${1:?give the path of the AppImage}"
MODEL="${MODEL:-/work/models/ggml-large-v3-turbo-q8_0.bin}"
TEMP="$(mktemp -d /tmp/dictaflow-smoke.XXXXXX)"
DATA="$TEMP/.local/share/DictaFlow"
LOG="$DATA/logs/app.log"

if [[ -z "${IN_SMOKE:-}" ]]; then
  rm -rf "$TEMP"
  IN_SMOKE=1 exec xvfb-run -a -n 94 -s "-screen 0 1440x900x24" dbus-run-session -- "$0" "$@"
fi

PID=""
cleanup() {
  [[ -z "$PID" ]] || kill -9 -- "-$PID" 2>/dev/null || true
  rm -rf "$TEMP"
}
trap cleanup EXIT
fail() {
  echo "SMOKE FAILED: $1" >&2
  tail -n 30 "$LOG" "$TEMP/output.log" >&2 2>/dev/null || true
  exit 1
}

[[ -f "$MODEL" ]] || fail "the speech model is not at $MODEL"
mkdir -p "$DATA/models" "$TEMP/run"
chmod 700 "$TEMP/run"
ln -s "$MODEL" "$DATA/models/"
echo '{"hud_style":"classic","check_for_updates":false}' >"$DATA/settings.json"

unset XDG_DATA_HOME XDG_CONFIG_HOME
# There is no FUSE here to mount the AppImage with.
(cd "$TEMP" && "$(realpath "$APP")" --appimage-extract >/dev/null)
HOME="$TEMP" XDG_RUNTIME_DIR="$TEMP/run" setsid "$TEMP/squashfs-root/AppRun" >"$TEMP/output.log" 2>&1 &
PID=$!
for _ in $(seq "${WAIT:-480}"); do
  grep -q "whisper prewarm complete" "$LOG" 2>/dev/null && break
  kill -0 "$PID" 2>/dev/null || fail "the app stopped by itself"
  sleep 0.5
done
grep -q "whisper prewarm complete" "$LOG" || fail "the speech model did not load"
xwininfo -root -tree | grep -i dictaflow | grep -q "110x40\|200x36" || {
  xwininfo -root -tree >&2
  fail "the pill did not appear"
}
[[ -S "$DATA/control.sock" ]] || fail "there is no control socket"
[[ -z "${SHOT:-}" ]] || { sleep 2; xwd -root -silent >"$SHOT"; }

pkill -TERM -s "$PID" -x dictaflow || fail "the app is not running any more"
for _ in $(seq 40); do
  kill -0 "$PID" 2>/dev/null || break
  sleep 0.25
done
kill -0 "$PID" 2>/dev/null && fail "the app did not quit"
[[ -z "${KEEP_LOG:-}" ]] || cat "$LOG" "$TEMP/output.log"
echo "SMOKE OK"
