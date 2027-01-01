#!/system/bin/sh
# Freeborn Mesh unified Magisk / KernelSU / APatch uninstall script.

STATE_DIR="/data/adb/freeborn-mesh"
PID_FILE="$STATE_DIR/meshd.pid"
SOCKET_PATH="$STATE_DIR/meshd.sock"

if [ -f "$PID_FILE" ]; then
  PID="$(cat "$PID_FILE" 2>/dev/null)"
  if [ -n "$PID" ] && kill -0 "$PID" 2>/dev/null; then
    kill "$PID" 2>/dev/null || true
    sleep 1
    kill -9 "$PID" 2>/dev/null || true
  fi
  rm -f "$PID_FILE"
fi

rm -f "$SOCKET_PATH"
