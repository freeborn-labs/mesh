export interface StatusReport {
  state?: string | null;
  protocol_version?: string | number | null;
  peer_id?: string | null;
  paired_peers?: string[] | null;
  paired_peer_count?: number | null;
  relay_enabled?: boolean | null;
  relay_state?: string | null;
  policy_managed?: boolean | null;
  quic_enabled?: boolean | null;
  transport_session?: string | null;
  last_negotiated_group?: string | null;
  tun_address?: string | null;
  tun_mode?: string | null;
  tun_peer_routes?: string[] | null;
  listener?: string | null;
  sessions_active?: number | null;
  raw_status?: string | null;
  source?: 'status_json' | 'legacy_status';
}

export interface SendPayload {
  peer_id: string;
  message: string;
  address?: string;
  server_name?: string;
  peer_certificate_pem?: string;
  ttl_secs?: number;
}

export interface IpcResult<T = string> {
  ok: boolean;
  data?: T;
  error?: string;
  daemonOffline?: boolean;
}

export interface CertFileResult {
  name: string;
  content: string;
  bytes: number;
}

export type LauncherMode = 'gui' | 'cli';

export interface AppConfig {
  socketPath: string;
  defaultSocketPath: string;
  envSocketOverride: boolean;
  defaultMode: LauncherMode;
  envDefaultModeOverride: boolean;
}

export interface NearbyPeer {
  peer_id: string;
  name: string;
  addr: string;
  last_seen_secs: number;
}

export interface StoredMessage {
  id: number;
  peer_id: string;
  direction: 'in' | 'out';
  text: string;
  timestamp_ms: number;
  transport: string;
  expires_at_ms?: number | null;
}

export type MessageStorageMode = 'encrypted' | 'ram_only' | 'unencrypted';

export interface StorageModeStatus {
  mode: MessageStorageMode;
  disk_files_present: boolean;
}

export interface UpdateCheckResult {
  currentVersion: string;
  latestVersion: string;
  updateAvailable: boolean;
  publishedAt: string | null;
  notesUrl: string | null;
  checksumsUrl: string | null;
  signatureUrl: string | null;
  manifestUrl: string;
  minisignKeyPinned: boolean;
  minisignKeyHint: string;
  verificationNotice: string;
  checkedAt: string;
}

export interface MeshBridgeAPI {
  getStatus(): Promise<IpcResult<StatusReport>>;
  listPeers(): Promise<IpcResult<string[]>>;
  pairPeer(peerId: string): Promise<IpcResult<string>>;
  unpairPeer(peerId: string): Promise<IpcResult<string>>;
  setDiscoverable(enabled: boolean): Promise<IpcResult<string>>;
  getNearbyPeers(): Promise<IpcResult<NearbyPeer[]>>;
  listMessages(peerId?: string): Promise<IpcResult<StoredMessage[]>>;
  clearMessages(peerId?: string): Promise<IpcResult<string>>;
  getStorageMode(): Promise<IpcResult<StorageModeStatus>>;
  setStorageMode(
    mode: MessageStorageMode,
    migrate: boolean,
    wipeDisk: boolean
  ): Promise<IpcResult<StorageModeStatus>>;
  setRelay(enabled: boolean): Promise<IpcResult<string>>;
  sendMessage(payload: SendPayload): Promise<IpcResult<string>>;
  pickCertFile(): Promise<IpcResult<CertFileResult | null>>;
  getConfig(): Promise<IpcResult<AppConfig>>;
  setSocketPath(socketPath: string): Promise<IpcResult<AppConfig>>;
  setDefaultMode(mode: LauncherMode): Promise<IpcResult<AppConfig>>;
  checkForUpdates(): Promise<IpcResult<UpdateCheckResult>>;
}

export type VpnBackendKind =
  | 'none'
  | 'androidVpnService'
  | 'iosPacketTunnel'
  | 'localDaemon';

export type VpnStatus =
  | 'disconnected'
  | 'connecting'
  | 'connected'
  | 'disconnecting'
  | 'error';

export type VpnStorageMode = 'encrypted' | 'ramOnly' | 'unencrypted';

export interface StartVpnRequest {
  relayEndpoint?: string;
  mtu?: number;
  storageMode?: VpnStorageMode;
  stateDir?: string;
}

export interface VpnStateResponse {
  status: VpnStatus;
  backend: VpnBackendKind;
  tunActive: boolean;
  relayEnabled: boolean;
  estimatedMemoryBytes: number;
  memoryCeilingBytes: number;
  lastError?: string;
}
