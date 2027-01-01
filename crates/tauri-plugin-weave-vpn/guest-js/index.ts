import { invoke } from '@tauri-apps/api/core';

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

export type StorageMode = 'encrypted' | 'ramOnly' | 'unencrypted';

export interface StartVpnRequest {
  relayEndpoint?: string;
  mtu?: number;
  storageMode?: StorageMode;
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

export async function startVpn(
  payload: StartVpnRequest = {},
): Promise<VpnStateResponse> {
  return invoke<VpnStateResponse>('plugin:weave-vpn|start_vpn', { payload });
}

export async function stopVpn(): Promise<VpnStateResponse> {
  return invoke<VpnStateResponse>('plugin:weave-vpn|stop_vpn');
}

export async function getVpnState(): Promise<VpnStateResponse> {
  return invoke<VpnStateResponse>('plugin:weave-vpn|get_vpn_state');
}

export async function isRootDaemonAvailable(): Promise<boolean> {
  return invoke<boolean>('plugin:weave-vpn|is_root_daemon_available');
}
