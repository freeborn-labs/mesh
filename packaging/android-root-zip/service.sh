#!/system/bin/sh
# Freeborn Mesh unified Magisk / KernelSU / APatch late_start service script.
# Launches the static freeborn-meshd daemon opening /dev/tun directly.

MODDIR="${0%/*}"
STATE_DIR="/data/adb/freeborn-mesh"
SOCKET_PATH="$STATE_DIR/meshd.sock"
PID_FILE="$STATE_DIR/meshd.pid"
LOG_FILE="$STATE_DIR/meshd.log"
DAEMON_BIN="$MODDIR/system/bin/freeborn-meshd"
TUN_DEV="freeborn0"
ROUTE_TABLE="51820"
FW_MARK="0x4642"

# Wait until Android finishes booting
while [ "$(getprop sys.boot_completed)" != "1" ]; do
  sleep 2
done

mkdir -p "$STATE_DIR"
chmod 0700 "$STATE_DIR"

if [ ! -x "$DAEMON_BIN" ]; then
  echo "freeborn-meshd binary missing or not executable: $DAEMON_BIN" >> "$LOG_FILE"
  exit 1
fi

# Stop any stale instance tracked in PID_FILE
if [ -f "$PID_FILE" ]; then
  OLD_PID="$(cat "$PID_FILE" 2>/dev/null)"
  if [ -n "$OLD_PID" ] && kill -0 "$OLD_PID" 2>/dev/null; then
    exit 0
  fi
  rm -f "$PID_FILE"
fi

# Ensure stale Unix socket is removed before starting daemon
if [ -S "$SOCKET_PATH" ]; then
  rm -f "$SOCKET_PATH"
fi

# Ensure /dev/tun exists for direct TUN mode
if [ ! -c /dev/tun ]; then
  mkdir -p /dev/net 2>/dev/null || true
  if [ -c /dev/net/tun ]; then
    ln -s /dev/net/tun /dev/tun 2>/dev/null || true
  fi
fi

# Optional policy routing setup (keep fail-closed and scoped to TUN_DEV):
#   ip rule add not fwmark "$FW_MARK" table "$ROUTE_TABLE" priority 100
#   ip route add default dev "$TUN_DEV" table "$ROUTE_TABLE"
#
# Optional nftables kill-switch / leak-guard example (when nft is available):
#   nft add table inet freeborn_mesh
#   nft 'add chain inet freeborn_mesh output { type filter hook output priority 0; policy accept; }'
#   nft add rule inet freeborn_mesh output oifname "$TUN_DEV" accept
#   nft add rule inet freeborn_mesh output meta mark "$FW_MARK" accept
#
# Uncomment and adapt the above rules only when enabling system-wide tunnel routing.
# By default, freeborn-meshd starts with local IPC only until the root app enables tunneling.

# Ensure restrictive permissions on persistent state/key material
for f in "$STATE_DIR"/identity.seed "$STATE_DIR"/config.toml "$STATE_DIR"/messages.enc; do
  if [ -f "$f" ]; then
    chmod 0600 "$f"
  fi
done

"$DAEMON_BIN" \
  --state-dir "$STATE_DIR" \
  --socket "$SOCKET_PATH" \
  --tun-device "$TUN_DEV" \
  >> "$LOG_FILE" 2>&1 &

echo "$!" > "$PID_FILE"
chmod 0600 "$PID_FILE" "$LOG_FILE" 2>/dev/null || true

# Tighten socket permissions once created
i=0
while [ "$i" -lt 10 ]; do
  if [ -S "$SOCKET_PATH" ]; then
    chmod 0600 "$SOCKET_PATH"
    break
  fi
  sleep 1
  i=$((i + 1))
done
