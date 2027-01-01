import net from 'node:net';
import type {
  IpcResult,
  MessageStorageMode,
  NearbyPeer,
  SendPayload,
  StatusReport,
  StorageModeStatus,
  StoredMessage
} from './types';

export const DEFAULT_SOCKET_PATH = '/tmp/freeborn-meshd.sock';
export const MAX_REQUEST_BYTES = 65536;
export const SOCKET_TIMEOUT_MS = 5000;
const MAX_RESPONSE_BYTES = 1024 * 1024;
const PEER_ID_REGEX = /^[0-9a-f]{64}$/;

interface RawDaemonRequest {
  command: string;
  value: string | null;
}

interface RawDaemonResponse {
  ok?: unknown;
  message?: unknown;
  error?: unknown;
}

export function normalizePeerId(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  const normalized = value.trim().toLowerCase();
  return PEER_ID_REGEX.test(normalized) ? normalized : null;
}

export function validateSocketPath(value: unknown): { ok: true; value: string } | { ok: false; error: string } {
  if (typeof value !== 'string') {
    return { ok: false, error: 'Socket path must be a string.' };
  }
  const trimmed = value.trim();
  if (!trimmed) {
    return { ok: false, error: 'Socket path cannot be empty.' };
  }
  if (!trimmed.startsWith('/')) {
    return { ok: false, error: 'Socket path must be an absolute Unix path starting with "/".' };
  }
  if (/[\0\r\n]/.test(trimmed)) {
    return { ok: false, error: 'Socket path contains invalid control characters.' };
  }
  const maxSocketBytes =
    process.platform === 'darwin' ? 104 : process.platform === 'linux' ? 108 : 104;
  if (Buffer.byteLength(trimmed, 'utf8') > maxSocketBytes) {
    return {
      ok: false,
      error: `Socket path exceeds platform maximum length of ${maxSocketBytes} bytes.`
    };
  }
  return { ok: true, value: trimmed };
}

export function validatePem(pem: string): boolean {
  const trimmed = pem.trim();
  return (
    trimmed.includes('-----BEGIN CERTIFICATE-----') &&
    trimmed.includes('-----END CERTIFICATE-----') &&
    trimmed.indexOf('-----BEGIN CERTIFICATE-----') < trimmed.indexOf('-----END CERTIFICATE-----')
  );
}

export function validateSendPayload(
  payload: unknown
): { ok: true; value: SendPayload } | { ok: false; error: string } {
  if (!payload || typeof payload !== 'object') {
    return { ok: false, error: 'Send payload must be an object.' };
  }
  const record = payload as Record<string, unknown>;
  const peerId = normalizePeerId(record.peer_id);
  if (!peerId) {
    return { ok: false, error: 'PeerId must be exactly 64 hexadecimal characters.' };
  }
  if (typeof record.message !== 'string' || record.message.trim().length === 0) {
    return { ok: false, error: 'Message cannot be empty.' };
  }
  const address = typeof record.address === 'string' ? record.address.trim() : '';
  if (address && /[\0\r\n]/.test(address)) {
    return { ok: false, error: 'Endpoint address contains invalid characters.' };
  }
  const serverName = typeof record.server_name === 'string' ? record.server_name.trim() : '';
  if (serverName && /[\0\r\n]/.test(serverName)) {
    return { ok: false, error: 'Server name contains invalid characters.' };
  }
  const pem =
    typeof record.peer_certificate_pem === 'string' ? record.peer_certificate_pem.trim() : '';
  if (pem && !validatePem(pem)) {
    return {
      ok: false,
      error:
        'Pinned TLS certificate must be valid PEM text containing BEGIN and END CERTIFICATE markers.'
    };
  }

  const ttl_secs =
    typeof record.ttl_secs === 'number' &&
    Number.isFinite(record.ttl_secs) &&
    record.ttl_secs > 0
      ? Math.floor(record.ttl_secs)
      : undefined;

  const normalized: SendPayload = {
    peer_id: peerId,
    message: record.message,
    address: address || undefined,
    server_name: serverName || undefined,
    peer_certificate_pem: pem || undefined,
    ...(ttl_secs ? { ttl_secs } : {})
  };

  return { ok: true, value: normalized };
}

function isOfflineErrorCode(code: string | undefined): boolean {
  return (
    code === 'ENOENT' ||
    code === 'ECONNREFUSED' ||
    code === 'ENOTSOCK' ||
    code === 'EPIPE' ||
    code === 'ECONNRESET'
  );
}

function sendRawRequest(
  socketPath: string,
  request: RawDaemonRequest,
  timeoutMs = SOCKET_TIMEOUT_MS
): Promise<IpcResult<string>> {
  const serialized = `${JSON.stringify(request)}\n`;
  const byteLength = Buffer.byteLength(serialized, 'utf8');
  if (byteLength > MAX_REQUEST_BYTES) {
    return Promise.resolve({
      ok: false,
      error: `Request exceeds freeborn-meshd limit (${byteLength} > ${MAX_REQUEST_BYTES} bytes).`
    });
  }

  return new Promise((resolve) => {
    let settled = false;
    let receivedBytes = 0;
    let buffer = '';

    const finish = (result: IpcResult<string>) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      socket.destroy();
      resolve(result);
    };

    const socket = net.createConnection({ path: socketPath });

    const timer = setTimeout(() => {
      finish({
        ok: false,
        error: `Timed out waiting for freeborn-meshd after ${timeoutMs}ms.`,
        daemonOffline: false
      });
    }, timeoutMs);

    socket.on('connect', () => {
      socket.write(serialized, 'utf8');
    });

    socket.on('data', (chunk: Buffer) => {
      receivedBytes += chunk.byteLength;
      if (receivedBytes > MAX_RESPONSE_BYTES) {
        finish({
          ok: false,
          error: 'Daemon response exceeded maximum allowed size.'
        });
        return;
      }

      buffer += chunk.toString('utf8');
      const newlineIndex = buffer.indexOf('\n');
      if (newlineIndex === -1) return;

      const line = buffer.slice(0, newlineIndex).trim();
      if (!line) {
        finish({ ok: false, error: 'Daemon returned an empty response.' });
        return;
      }

      let parsed: RawDaemonResponse;
      try {
        parsed = JSON.parse(line) as RawDaemonResponse;
      } catch {
        finish({
          ok: false,
          error: 'Daemon returned malformed JSON response.'
        });
        return;
      }

      const ok = parsed.ok === true;
      const message =
        typeof parsed.message === 'string'
          ? parsed.message
          : typeof parsed.error === 'string'
            ? parsed.error
            : '';

      if (ok) {
        finish({ ok: true, data: message });
      } else {
        finish({
          ok: false,
          error: message || 'Daemon rejected the request.'
        });
      }
    });

    socket.on('error', (err: NodeJS.ErrnoException) => {
      const offline = isOfflineErrorCode(err.code);
      const detail =
        err.code === 'ENOENT'
          ? `Daemon socket not found at ${socketPath}. Is freeborn-meshd running?`
          : err.code === 'ECONNREFUSED'
            ? `Connection refused at ${socketPath}. The daemon may have stopped.`
            : err.code === 'EACCES'
              ? `Permission denied accessing ${socketPath}.`
              : err.message || 'Socket communication error.';
      finish({ ok: false, error: detail, daemonOffline: offline });
    });

    socket.on('end', () => {
      if (settled) return;
      const trimmed = buffer.trim();
      if (!trimmed) {
        finish({
          ok: false,
          error: 'Daemon closed the connection without responding.',
          daemonOffline: true
        });
        return;
      }
      try {
        const parsed = JSON.parse(trimmed) as RawDaemonResponse;
        if (parsed.ok === true) {
          finish({ ok: true, data: typeof parsed.message === 'string' ? parsed.message : '' });
        } else {
          finish({
            ok: false,
            error:
              typeof parsed.message === 'string'
                ? parsed.message
                : typeof parsed.error === 'string'
                  ? parsed.error
                  : 'Daemon rejected the request.'
          });
        }
      } catch {
        finish({ ok: false, error: 'Daemon returned an incomplete response.' });
      }
    });
  });
}

function asOptionalString(value: unknown): string | null {
  return typeof value === 'string' ? value : null;
}

function asOptionalBoolean(value: unknown): boolean | null {
  return typeof value === 'boolean' ? value : null;
}

function asOptionalNumber(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function asOptionalStringArray(value: unknown): string[] | null {
  if (!Array.isArray(value)) return null;
  return value.filter((item): item is string => typeof item === 'string');
}

export function parseStatusJson(raw: string): StatusReport | null {
  let obj: unknown;
  try {
    obj = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
    return null;
  }
  const r = obj as Record<string, unknown>;
  const pairedPeers = asOptionalStringArray(r.paired_peers);
  const report: StatusReport = {
    state: asOptionalString(r.state),
    protocol_version:
      typeof r.protocol_version === 'string' || typeof r.protocol_version === 'number'
        ? r.protocol_version
        : null,
    peer_id: asOptionalString(r.peer_id),
    paired_peers: pairedPeers,
    paired_peer_count:
      pairedPeers !== null ? pairedPeers.length : asOptionalNumber(r.paired_peer_count),
    relay_enabled: asOptionalBoolean(r.relay_enabled),
    relay_state: asOptionalString(r.relay_state),
    policy_managed: asOptionalBoolean(r.policy_managed),
    quic_enabled: asOptionalBoolean(r.quic_enabled),
    transport_session: asOptionalString(r.transport_session),
    last_negotiated_group: asOptionalString(r.last_negotiated_group),
    tun_address: asOptionalString(r.tun_address),
    tun_mode: asOptionalString(r.tun_mode),
    tun_peer_routes: asOptionalStringArray(r.tun_peer_routes),
    listener: asOptionalString(r.listener),
    sessions_active: asOptionalNumber(r.sessions_active),
    raw_status: asOptionalString(r.raw_status) ?? raw,
    source: 'status_json'
  };
  return report;
}

export function parseLegacyStatus(raw: string): StatusReport {
  const parts = raw
    .split(';')
    .map((segment) => segment.trim())
    .filter(Boolean);

  const kv = new Map<string, string>();
  let stateToken: string | null = null;

  for (const part of parts) {
    const eqIdx = part.indexOf('=');
    if (eqIdx === -1) {
      if (!stateToken) stateToken = part;
      continue;
    }
    const key = part.slice(0, eqIdx).trim();
    const val = part.slice(eqIdx + 1).trim();
    kv.set(key, val);
  }

  const mode = kv.get('mode') ?? null;
  const relayPref = kv.get('relay_preference') ?? null;
  const listener = kv.get('listener') ?? null;
  const pairedRaw = kv.get('paired_peers');
  const pairedCount =
    pairedRaw !== undefined && /^\d+$/.test(pairedRaw) ? Number.parseInt(pairedRaw, 10) : null;
  const activeRaw = kv.get('sessions_active');
  const activeCount =
    activeRaw !== undefined && /^\d+$/.test(activeRaw) ? Number.parseInt(activeRaw, 10) : null;
  const localPeer = kv.get('local_peer');
  const tunAddr = kv.get('tun_address');
  const relayEnabled = relayPref === 'on' ? true : relayPref === 'off' ? false : mode === 'relay' ? true : mode === 'direct' ? false : null;

  return {
    state: stateToken ?? 'daemon_ready',
    protocol_version: 'legacy-status',
    peer_id: localPeer && localPeer !== 'unconfigured' ? localPeer : null,
    paired_peers: null,
    paired_peer_count: pairedCount,
    relay_enabled: relayEnabled,
    relay_state: relayEnabled === null ? null : relayEnabled ? 'enabled' : 'disabled',
    policy_managed: null,
    quic_enabled: listener ? listener.includes('quic') : null,
    transport_session: kv.get('transport_session') ?? null,
    last_negotiated_group: kv.get('negotiated_group') ?? null,
    tun_address: tunAddr && tunAddr !== 'disabled' ? tunAddr : null,
    tun_mode: tunAddr && tunAddr !== 'disabled' ? 'enabled' : 'disabled',
    tun_peer_routes: null,
    listener: listener && listener !== 'disabled' ? listener : null,
    sessions_active: activeCount,
    raw_status: raw,
    source: 'legacy_status'
  };
}

function shouldFallbackToLegacyStatus(errorMessage: string | undefined): boolean {
  if (!errorMessage) return false;
  const lower = errorMessage.toLowerCase();
  return (
    lower.includes('unknown command') ||
    lower.includes('unsupported command') ||
    lower.includes('invalid command') ||
    lower.includes('unrecognized command') ||
    lower.includes('status_json')
  );
}

export async function fetchStatus(socketPath: string): Promise<IpcResult<StatusReport>> {
  const jsonRes = await sendRawRequest(socketPath, { command: 'status_json', value: null });
  if (jsonRes.ok && typeof jsonRes.data === 'string') {
    const parsed = parseStatusJson(jsonRes.data);
    if (parsed) {
      return { ok: true, data: parsed };
    }
    return { ok: true, data: parseLegacyStatus(jsonRes.data) };
  }

  if (jsonRes.daemonOffline) {
    return { ok: false, error: jsonRes.error, daemonOffline: true };
  }

  if (shouldFallbackToLegacyStatus(jsonRes.error)) {
    const legacyRes = await sendRawRequest(socketPath, { command: 'status', value: null });
    if (legacyRes.ok && typeof legacyRes.data === 'string') {
      return { ok: true, data: parseLegacyStatus(legacyRes.data) };
    }
    return {
      ok: false,
      error: legacyRes.error || 'Failed to read status from daemon.',
      daemonOffline: legacyRes.daemonOffline
    };
  }

  return {
    ok: false,
    error: jsonRes.error || 'Failed to query daemon status.',
    daemonOffline: jsonRes.daemonOffline
  };
}

export async function pairPeer(socketPath: string, rawPeerId: unknown): Promise<IpcResult<string>> {
  const peerId = normalizePeerId(rawPeerId);
  if (!peerId) {
    return { ok: false, error: 'PeerId must be exactly 64 lowercase hexadecimal characters.' };
  }
  return sendRawRequest(socketPath, { command: 'pair', value: peerId });
}

export async function unpairPeer(
  socketPath: string,
  rawPeerId: unknown
): Promise<IpcResult<string>> {
  const peerId = normalizePeerId(rawPeerId);
  if (!peerId) {
    return { ok: false, error: 'PeerId must be exactly 64 lowercase hexadecimal characters.' };
  }
  return sendRawRequest(socketPath, { command: 'unpair', value: peerId });
}

export async function setRelay(socketPath: string, enabled: unknown): Promise<IpcResult<string>> {
  if (typeof enabled !== 'boolean') {
    return { ok: false, error: 'Relay mode must be a boolean.' };
  }
  return sendRawRequest(socketPath, { command: 'relay', value: enabled ? 'on' : 'off' });
}

export async function setDiscoverable(
  socketPath: string,
  enabled: unknown
): Promise<IpcResult<string>> {
  if (typeof enabled !== 'boolean') {
    return { ok: false, error: 'Discoverable must be a boolean.' };
  }
  return sendRawRequest(socketPath, { command: 'discover', value: enabled ? 'on' : 'off' });
}

export async function getNearbyPeers(socketPath: string): Promise<IpcResult<NearbyPeer[]>> {
  const res = await sendRawRequest(socketPath, { command: 'nearby', value: null });
  if (!res.ok) {
    return { ok: false, error: res.error, daemonOffline: res.daemonOffline };
  }
  try {
    const parsed = JSON.parse(res.data || '[]');
    if (!Array.isArray(parsed)) return { ok: true, data: [] };
    return {
      ok: true,
      data: parsed.filter(
        (item): item is NearbyPeer =>
          item &&
          typeof item.peer_id === 'string' &&
          typeof item.name === 'string' &&
          typeof item.addr === 'string' &&
          typeof item.last_seen_secs === 'number'
      )
    };
  } catch {
    return { ok: false, error: 'Malformed nearby peers response.' };
  }
}

export async function listMessages(
  socketPath: string,
  peerId?: string
): Promise<IpcResult<StoredMessage[]>> {
  let value: string | null = null;
  if (peerId !== undefined && peerId.trim() !== '') {
    const normalized = normalizePeerId(peerId);
    if (!normalized) {
      return { ok: false, error: 'PeerId must be exactly 64 hexadecimal characters.' };
    }
    value = normalized;
  }
  const res = await sendRawRequest(socketPath, { command: 'messages.list', value });
  if (!res.ok) {
    return { ok: false, error: res.error, daemonOffline: res.daemonOffline };
  }
  try {
    const parsed = JSON.parse(res.data || '[]');
    if (!Array.isArray(parsed)) return { ok: true, data: [] };
    return { ok: true, data: parsed as StoredMessage[] };
  } catch {
    return { ok: false, error: 'Malformed messages response.' };
  }
}

export async function clearMessages(
  socketPath: string,
  peerId?: string
): Promise<IpcResult<string>> {
  let value: string | null = null;
  if (peerId !== undefined && peerId.trim() !== '') {
    const normalized = normalizePeerId(peerId);
    if (!normalized) {
      return { ok: false, error: 'PeerId must be exactly 64 hexadecimal characters.' };
    }
    value = normalized;
  }
  return sendRawRequest(socketPath, { command: 'messages.clear', value });
}

export async function getStorageMode(
  socketPath: string
): Promise<IpcResult<StorageModeStatus>> {
  const res = await sendRawRequest(socketPath, { command: 'storage.get_mode', value: null });
  if (!res.ok) {
    return { ok: false, error: res.error, daemonOffline: res.daemonOffline };
  }
  try {
    return { ok: true, data: JSON.parse(res.data || '{}') as StorageModeStatus };
  } catch {
    return { ok: false, error: 'Malformed storage mode response.' };
  }
}

export async function setStorageMode(
  socketPath: string,
  mode: unknown,
  migrate: unknown,
  wipeDisk: unknown
): Promise<IpcResult<StorageModeStatus>> {
  if (mode !== 'encrypted' && mode !== 'ram_only' && mode !== 'unencrypted') {
    return { ok: false, error: 'Invalid storage mode.' };
  }
  if (typeof migrate !== 'boolean') {
    return { ok: false, error: 'migrate must be an explicit boolean.' };
  }
  if (typeof wipeDisk !== 'boolean') {
    return { ok: false, error: 'wipeDisk must be an explicit boolean.' };
  }
  const res = await sendRawRequest(socketPath, {
    command: 'storage.set_mode',
    value: JSON.stringify({
      mode: mode as MessageStorageMode,
      migrate,
      wipe_disk: wipeDisk
    })
  });
  if (!res.ok) {
    return { ok: false, error: res.error, daemonOffline: res.daemonOffline };
  }
  try {
    return { ok: true, data: JSON.parse(res.data || '{}') as StorageModeStatus };
  } catch {
    return { ok: false, error: 'Malformed storage mode response.' };
  }
}

export async function sendMessage(
  socketPath: string,
  payload: unknown
): Promise<IpcResult<string>> {
  const validated = validateSendPayload(payload);
  if (!validated.ok) {
    return { ok: false, error: validated.error };
  }
  return sendRawRequest(socketPath, {
    command: 'send',
    value: JSON.stringify(validated.value)
  });
}
