#!/system/bin/sh
# Freeborn Mesh unified Magisk / KernelSU / APatch installer script.
# Sets strict permissions (0755 on executables, 0600 on state/config files)
# and validates CPU architecture and /dev/tun support.

SKIPUNZIP=0

STATE_DIR="/data/adb/freeborn-mesh"
BIN_DIR="$MODPATH/system/bin"
DAEMON_BIN="$BIN_DIR/freeborn-meshd"

ui_print "- Installing Freeborn Mesh root module"

# Verify CPU architecture
ABI="$(getprop ro.product.cpu.abi 2>/dev/null || uname -m)"
case "$ABI" in
  arm64-v8a|aarch64)
    ui_print "- Detected supported architecture: $ABI"
    ;;
  x86_64)
    ui_print "- Detected supported architecture: $ABI"
    ;;
  *)
    abort "! Unsupported architecture: $ABI (supported: arm64-v8a, x86_64)"
    ;;
esac

# Check /dev/tun availability (warn rather than abort if created dynamically at boot)
if [ ! -c /dev/tun ]; then
  ui_print "! Warning: /dev/tun is not currently present; ensure TUN kernel support is enabled"
fi

# Create private state directory with owner-only permissions
mkdir -p "$STATE_DIR"
chmod 0700 "$STATE_DIR"
chown 0:0 "$STATE_DIR" 2>/dev/null || true

# Secure any pre-existing config/seed files inside STATE_DIR
for f in "$STATE_DIR"/identity.seed "$STATE_DIR"/config.toml "$STATE_DIR"/messages.enc; do
  if [ -f "$f" ]; then
    chmod 0600 "$f"
    chown 0:0 "$f" 2>/dev/null || true
  fi
done

# Module scripts and binaries: 0755
if [ -f "$MODPATH/service.sh" ]; then
  chmod 0755 "$MODPATH/service.sh"
fi
if [ -f "$MODPATH/uninstall.sh" ]; then
  chmod 0755 "$MODPATH/uninstall.sh"
fi
if [ -f "$DAEMON_BIN" ]; then
  chmod 0755 "$DAEMON_BIN"
  chown 0:0 "$DAEMON_BIN" 2>/dev/null || true
fi
if [ -f "$BIN_DIR/freeborn-mesh" ]; then
  chmod 0755 "$BIN_DIR/freeborn-mesh"
  chown 0:0 "$BIN_DIR/freeborn-mesh" 2>/dev/null || true
fi

# Config template: 0600
if [ -f "$MODPATH/config.toml" ]; then
  chmod 0600 "$MODPATH/config.toml"
  chown 0:0 "$MODPATH/config.toml" 2>/dev/null || true
fi

ui_print "- Permissions applied (0755 executables, 0600 state/config)"
ui_print "- Installation complete. Reboot to start freeborn-meshd."
