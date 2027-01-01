import { contextBridge, ipcRenderer } from 'electron';
import type {
  AppConfig,
  CertFileResult,
  IpcResult,
  MeshBridgeAPI,
  MessageStorageMode,
  NearbyPeer,
  SendPayload,
  StatusReport,
  StorageModeStatus,
  StoredMessage,
  UpdateCheckResult
} from './types';

const api: MeshBridgeAPI = {
  getStatus: (): Promise<IpcResult<StatusReport>> => ipcRenderer.invoke('mesh:get-status'),
  pairPeer: (peerId: string): Promise<IpcResult<string>> =>
    ipcRenderer.invoke('mesh:pair-peer', peerId),
  unpairPeer: (peerId: string): Promise<IpcResult<string>> =>
    ipcRenderer.invoke('mesh:unpair-peer', peerId),
  setDiscoverable: (enabled: boolean): Promise<IpcResult<string>> =>
    ipcRenderer.invoke('mesh:set-discoverable', enabled),
  getNearbyPeers: (): Promise<IpcResult<NearbyPeer[]>> =>
    ipcRenderer.invoke('mesh:get-nearby-peers'),
  listMessages: (peerId?: string): Promise<IpcResult<StoredMessage[]>> =>
    ipcRenderer.invoke('mesh:list-messages', peerId),
  clearMessages: (peerId?: string): Promise<IpcResult<string>> =>
    ipcRenderer.invoke('mesh:clear-messages', peerId),
  getStorageMode: (): Promise<IpcResult<StorageModeStatus>> =>
    ipcRenderer.invoke('mesh:get-storage-mode'),
  setStorageMode: (
    mode: MessageStorageMode,
    migrate: boolean,
    wipeDisk: boolean
  ): Promise<IpcResult<StorageModeStatus>> =>
    ipcRenderer.invoke('mesh:set-storage-mode', mode, migrate, wipeDisk),
  setRelay: (enabled: boolean): Promise<IpcResult<string>> =>
    ipcRenderer.invoke('mesh:set-relay', enabled),
  sendMessage: (payload: SendPayload): Promise<IpcResult<string>> =>
    ipcRenderer.invoke('mesh:send-message', payload),
  pickCertFile: (): Promise<IpcResult<CertFileResult | null>> =>
    ipcRenderer.invoke('mesh:pick-cert-file'),
  getConfig: (): Promise<IpcResult<AppConfig>> => ipcRenderer.invoke('mesh:get-config'),
  setSocketPath: (socketPath: string): Promise<IpcResult<AppConfig>> =>
    ipcRenderer.invoke('mesh:set-socket-path', socketPath),
  setDefaultMode: (mode: 'gui' | 'cli'): Promise<IpcResult<AppConfig>> =>
    ipcRenderer.invoke('mesh:set-default-mode', mode),
  checkForUpdates: (): Promise<IpcResult<UpdateCheckResult>> =>
    ipcRenderer.invoke('mesh:check-for-updates')
};

contextBridge.exposeInMainWorld('mesh', api);
