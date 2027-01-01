import type {
  AppConfig,
  CertFileResult,
  IpcResult,
  LauncherMode,
  MeshBridgeAPI,
  MessageStorageMode,
  NearbyPeer,
  SendPayload,
  StartVpnRequest,
  StatusReport,
  StorageModeStatus,
  StoredMessage,
  UpdateCheckResult,
  VpnStateResponse
} from './types';

export type UnlistenFn = () => void;

export function isTauriRuntime(): boolean {
  if (typeof window === 'undefined') return false;
  return Boolean(window.__TAURI_INTERNALS__?.invoke || window.__TAURI__?.core?.invoke);
}

async function tauriInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  if (typeof window !== 'undefined') {
    if (window.__TAURI_INTERNALS__?.invoke) {
      return window.__TAURI_INTERNALS__.invoke<T>(cmd, args);
    }
    if (window.__TAURI__?.core?.invoke) {
      return window.__TAURI__.core.invoke<T>(cmd, args);
    }
  }
  throw new Error('Tauri IPC runtime is unavailable.');
}

/**
 * Subscribe to a backend event emitted by the Tauri v2 Rust host.
 * Returns a no-op unlisten function when running in a plain browser.
 */
export async function onMeshEvent<T = unknown>(
  eventName: string,
  handler: (payload: T) => void
): Promise<UnlistenFn> {
  if (typeof window !== 'undefined' && window.__TAURI__?.event?.listen) {
    return window.__TAURI__.event.listen<T>(eventName, (event) => {
      handler(event.payload);
    });
  }
  return () => {};
}

function normalizeError<T>(err: unknown): IpcResult<T> {
  const message =
    err instanceof Error
      ? err.message
      : typeof err === 'string'
        ? err
        : 'Unexpected IPC error.';
  const lower = message.toLowerCase();
  const daemonOffline =
    lower.includes('no such file or directory') ||
    lower.includes('connection refused') ||
    lower.includes('daemon offline') ||
    lower.includes('socket') ||
    lower.includes('unavailable');
  return { ok: false, error: message, daemonOffline };
}

async function callCommand<T>(
  cmd: string,
  args?: Record<string, unknown>
): Promise<IpcResult<T>> {
  try {
    const res = await tauriInvoke<IpcResult<T> | T>(cmd, args);
    if (res && typeof res === 'object' && 'ok' in (res as Record<string, unknown>)) {
      return res as IpcResult<T>;
    }
    return { ok: true, data: res as T };
  } catch (err) {
    return normalizeError<T>(err);
  }
}

// Fallback mock/no-op state for plain browser `vite dev` previews.
// Contains zero cryptography, keys, or networking logic.
let devRelayEnabled = false;
let devStorageMode: MessageStorageMode = 'encrypted';
let devSocketPath = '/tmp/freeborn-meshd.sock';
let devDefaultMode: LauncherMode = 'gui';
let devPeers: string[] = [];
let devMessages: StoredMessage[] = [];
let devNextMsgId = 1;

function devConfig(): AppConfig {
  return {
    socketPath: devSocketPath,
    defaultSocketPath: '/tmp/freeborn-meshd.sock',
    envSocketOverride: false,
    defaultMode: devDefaultMode,
    envDefaultModeOverride: false
  };
}

function devStatus(): StatusReport {
  return {
    state: 'preview',
    protocol_version: 1,
    peer_id: '0'.repeat(64),
    paired_peers: [...devPeers],
    paired_peer_count: devPeers.length,
    relay_enabled: devRelayEnabled,
    relay_state: devRelayEnabled ? 'preview_enabled' : 'disabled',
    policy_managed: false,
    quic_enabled: false,
    transport_session: 'browser_preview',
    last_negotiated_group: null,
    tun_address: null,
    tun_mode: null,
    tun_peer_routes: [],
    raw_status: 'browser_preview (run via `tauri dev` for live daemon IPC)',
    source: 'status_json'
  };
}

async function pickCertFileFromBrowser(): Promise<IpcResult<CertFileResult | null>> {
  if (typeof document === 'undefined') {
    return { ok: true, data: null };
  }
  return new Promise((resolve) => {
    const input = document.createElement('input');
    input.type = 'file';
    input.accept = '.pem,.crt,.cer';
    input.onchange = async () => {
      const file = input.files?.[0];
      if (!file) {
        resolve({ ok: true, data: null });
        return;
      }
      if (file.size > 256 * 1024) {
        resolve({ ok: false, error: 'Certificate file exceeds 256 KiB limit.' });
        return;
      }
      try {
        const content = await file.text();
        resolve({
          ok: true,
          data: {
            name: file.name,
            content,
            bytes: file.size
          }
        });
      } catch (err) {
        resolve(normalizeError<CertFileResult | null>(err));
      }
    };
    input.oncancel = () => resolve({ ok: true, data: null });
    input.click();
  });
}

export const meshApi: MeshBridgeAPI = {
  getStatus(): Promise<IpcResult<StatusReport>> {
    if (!isTauriRuntime()) return Promise.resolve({ ok: true, data: devStatus() });
    return callCommand<StatusReport>('get_status');
  },

  listPeers(): Promise<IpcResult<string[]>> {
    if (!isTauriRuntime()) return Promise.resolve({ ok: true, data: [...devPeers] });
    return callCommand<string[]>('list_peers');
  },

  pairPeer(peerId: string): Promise<IpcResult<string>> {
    if (!isTauriRuntime()) {
      const cleaned = peerId.trim().toLowerCase();
      if (!devPeers.includes(cleaned)) devPeers = [...devPeers, cleaned];
      return Promise.resolve({ ok: true, data: `Paired ${cleaned} (browser preview)` });
    }
    return callCommand<string>('pair_peer', { peerId });
  },

  unpairPeer(peerId: string): Promise<IpcResult<string>> {
    if (!isTauriRuntime()) {
      const cleaned = peerId.trim().toLowerCase();
      devPeers = devPeers.filter((p) => p !== cleaned);
      return Promise.resolve({ ok: true, data: `Unpaired ${cleaned} (browser preview)` });
    }
    return callCommand<string>('unpair_peer', { peerId });
  },

  setDiscoverable(enabled: boolean): Promise<IpcResult<string>> {
    if (!isTauriRuntime()) {
      return Promise.resolve({
        ok: true,
        data: `Discoverable ${enabled ? 'enabled' : 'disabled'} (browser preview)`
      });
    }
    return callCommand<string>('set_discoverable', { enabled });
  },

  getNearbyPeers(): Promise<IpcResult<NearbyPeer[]>> {
    if (!isTauriRuntime()) return Promise.resolve({ ok: true, data: [] });
    return callCommand<NearbyPeer[]>('get_nearby_peers');
  },

  listMessages(peerId?: string): Promise<IpcResult<StoredMessage[]>> {
    if (!isTauriRuntime()) {
      const data = peerId
        ? devMessages.filter((m) => m.peer_id === peerId)
        : [...devMessages];
      return Promise.resolve({ ok: true, data });
    }
    return callCommand<StoredMessage[]>('list_messages', { peerId: peerId ?? null });
  },

  clearMessages(peerId?: string): Promise<IpcResult<string>> {
    if (!isTauriRuntime()) {
      devMessages = peerId ? devMessages.filter((m) => m.peer_id !== peerId) : [];
      return Promise.resolve({ ok: true, data: 'Messages cleared (browser preview)' });
    }
    return callCommand<string>('clear_messages', { peerId: peerId ?? null });
  },

  getStorageMode(): Promise<IpcResult<StorageModeStatus>> {
    if (!isTauriRuntime()) {
      return Promise.resolve({
        ok: true,
        data: { mode: devStorageMode, disk_files_present: false }
      });
    }
    return callCommand<StorageModeStatus>('get_storage_mode');
  },

  setStorageMode(
    mode: MessageStorageMode,
    migrate: boolean,
    wipeDisk: boolean
  ): Promise<IpcResult<StorageModeStatus>> {
    if (!isTauriRuntime()) {
      devStorageMode = mode;
      return Promise.resolve({
        ok: true,
        data: { mode: devStorageMode, disk_files_present: false }
      });
    }
    return callCommand<StorageModeStatus>('set_storage_mode', { mode, migrate, wipeDisk });
  },

  setRelay(enabled: boolean): Promise<IpcResult<string>> {
    if (!isTauriRuntime()) {
      devRelayEnabled = enabled;
      return Promise.resolve({
        ok: true,
        data: `Relay ${enabled ? 'enabled' : 'disabled'} (browser preview)`
      });
    }
    return callCommand<string>('set_relay_mode', { enabled });
  },

  sendMessage(payload: SendPayload): Promise<IpcResult<string>> {
    if (!isTauriRuntime()) {
      const now = Date.now();
      devMessages = [
        ...devMessages,
        {
          id: devNextMsgId++,
          peer_id: payload.peer_id,
          direction: 'out',
          text: payload.message,
          timestamp_ms: now,
          transport: devRelayEnabled ? 'relay' : 'direct',
          expires_at_ms: payload.ttl_secs ? now + payload.ttl_secs * 1000 : null
        }
      ];
      return Promise.resolve({ ok: true, data: 'Message recorded (browser preview)' });
    }
    return callCommand<string>('send_message', { payload });
  },

  pickCertFile(): Promise<IpcResult<CertFileResult | null>> {
    return pickCertFileFromBrowser();
  },

  getConfig(): Promise<IpcResult<AppConfig>> {
    if (!isTauriRuntime()) return Promise.resolve({ ok: true, data: devConfig() });
    return callCommand<AppConfig>('get_config');
  },

  setSocketPath(socketPath: string): Promise<IpcResult<AppConfig>> {
    if (!isTauriRuntime()) {
      devSocketPath = socketPath.trim() || '/tmp/freeborn-meshd.sock';
      return Promise.resolve({ ok: true, data: devConfig() });
    }
    return callCommand<AppConfig>('set_socket_path', { socketPath });
  },

  setDefaultMode(mode: LauncherMode): Promise<IpcResult<AppConfig>> {
    if (!isTauriRuntime()) {
      devDefaultMode = mode;
      return Promise.resolve({ ok: true, data: devConfig() });
    }
    return callCommand<AppConfig>('set_default_mode', { mode });
  },

  checkForUpdates(): Promise<IpcResult<UpdateCheckResult>> {
    if (!isTauriRuntime()) {
      return Promise.resolve({
        ok: false,
        error: 'Opt-in update checks run in the native Rust host (unavailable in browser preview).'
      });
    }
    return callCommand<UpdateCheckResult>('check_for_updates');
  }
};

// 50 MiB iOS NetworkExtension hard memory ceiling (matches tauri-plugin-weave-vpn).
const IOS_NE_MEMORY_CEILING_BYTES = 50 * 1024 * 1024;

let devVpnState: VpnStateResponse = {
  status: 'disconnected',
  backend: 'none',
  tunActive: false,
  relayEnabled: false,
  estimatedMemoryBytes: 0,
  memoryCeilingBytes: IOS_NE_MEMORY_CEILING_BYTES
};

/**
 * Start the mobile VPN tunnel via `tauri-plugin-weave-vpn`.
 * Safe no-op stub on desktop and browser previews.
 */
export function startVpn(
  payload: StartVpnRequest = {}
): Promise<IpcResult<VpnStateResponse>> {
  if (!isTauriRuntime()) {
    devVpnState = {
      ...devVpnState,
      status: 'disconnected',
      backend: 'none',
      tunActive: false,
      relayEnabled: Boolean(payload.relayEndpoint)
    };
    return Promise.resolve({ ok: true, data: { ...devVpnState } });
  }
  return callCommand<VpnStateResponse>('plugin:weave-vpn|start_vpn', { payload });
}

/**
 * Stop the mobile VPN tunnel via `tauri-plugin-weave-vpn`.
 */
export function stopVpn(): Promise<IpcResult<VpnStateResponse>> {
  if (!isTauriRuntime()) {
    devVpnState = {
      ...devVpnState,
      status: 'disconnected',
      backend: 'none',
      tunActive: false
    };
    return Promise.resolve({ ok: true, data: { ...devVpnState } });
  }
  return callCommand<VpnStateResponse>('plugin:weave-vpn|stop_vpn');
}

/**
 * Query the current mobile VPN tunnel state via `tauri-plugin-weave-vpn`.
 */
export function getVpnState(): Promise<IpcResult<VpnStateResponse>> {
  if (!isTauriRuntime()) {
    return Promise.resolve({ ok: true, data: { ...devVpnState } });
  }
  return callCommand<VpnStateResponse>('plugin:weave-vpn|get_vpn_state');
}

/**
 * Check whether an elevated local daemon socket is available (always `false` in store builds).
 */
export function isRootDaemonAvailable(): Promise<IpcResult<boolean>> {
  if (!isTauriRuntime()) {
    return Promise.resolve({ ok: true, data: false });
  }
  return callCommand<boolean>('plugin:weave-vpn|is_root_daemon_available');
}
