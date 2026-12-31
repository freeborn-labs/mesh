import { app, BrowserWindow, dialog, ipcMain } from 'electron';
import { spawn, type ChildProcess } from 'node:child_process';
import fsSync from 'node:fs';
import fs from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import {
  DEFAULT_SOCKET_PATH,
  clearMessages,
  fetchStatus,
  getNearbyPeers,
  getStorageMode,
  listMessages,
  pairPeer,
  sendMessage,
  setDiscoverable,
  setRelay,
  setStorageMode,
  unpairPeer,
  validatePem,
  validateSocketPath
} from './ipc-client';
import {
  decideLauncherMode,
  normalizeLauncherMode,
  readLauncherMode,
  runCliDelegation,
  writeLauncherMode
} from './launcher';
import type { AppConfig, CertFileResult, IpcResult, LauncherMode } from './types';

const MAX_CERT_BYTES = 65536;
const envSocket = process.env.FREEBORN_MESH_SOCKET?.trim();
const envDefaultMode = normalizeLauncherMode(process.env.FREEBORN_MESH_DEFAULT_MODE);
let currentSocketPath = envSocket || DEFAULT_SOCKET_PATH;
let mainWindow: BrowserWindow | null = null;
let managedDaemon: ChildProcess | null = null;

function findDaemonBinary(): string | null {
  const candidates = [
    process.env.FREEBORN_MESH_DAEMON?.trim(),
    path.join(process.resourcesPath, 'freeborn-meshd'),
    path.join(app.getAppPath(), '../../target/release/freeborn-meshd'),
    path.join(app.getAppPath(), '../../target/debug/freeborn-meshd')
  ].filter((c): c is string => Boolean(c));

  for (const candidate of candidates) {
    try {
      fsSync.accessSync(candidate, fsSync.constants.X_OK);
      return candidate;
    } catch {
      // try next candidate
    }
  }
  return null;
}

async function ensureDaemonRunning(): Promise<void> {
  const probe = await fetchStatus(currentSocketPath);
  if (probe.ok) return;

  const binary = findDaemonBinary();
  if (!binary) return;

  const stateDir = path.join(app.getPath('userData'), 'daemon');
  await fs.mkdir(stateDir, { recursive: true, mode: 0o700 });
  const statePath = path.join(stateDir, 'state.json');

  let exited = false;
  const child = spawn(binary, [], {
    env: {
      ...process.env,
      FREEBORN_MESH_SOCKET: currentSocketPath,
      FREEBORN_MESH_STATE: process.env.FREEBORN_MESH_STATE?.trim() || statePath
    },
    stdio: 'ignore'
  });
  managedDaemon = child;
  child.on('error', () => {
    exited = true;
    if (managedDaemon === child) {
      managedDaemon = null;
    }
  });
  child.on('exit', () => {
    exited = true;
    if (managedDaemon === child) {
      managedDaemon = null;
    }
  });

  for (let i = 0; i < 30; i++) {
    if (exited) return;
    try {
      const stat = await fs.stat(currentSocketPath);
      if (stat.isSocket()) return;
    } catch {
      // wait for daemon socket
    }
    await new Promise((r) => setTimeout(r, 100));
  }
}

function buildConfig(): AppConfig {
  return {
    socketPath: currentSocketPath,
    defaultSocketPath: DEFAULT_SOCKET_PATH,
    envSocketOverride: Boolean(envSocket),
    defaultMode: readLauncherMode(),
    envDefaultModeOverride: Boolean(envDefaultMode)
  };
}

function registerIpcHandlers(): void {
  ipcMain.handle('mesh:get-status', async () => {
    return fetchStatus(currentSocketPath);
  });

  ipcMain.handle('mesh:pair-peer', async (_event, peerId: unknown) => {
    return pairPeer(currentSocketPath, peerId);
  });

  ipcMain.handle('mesh:unpair-peer', async (_event, peerId: unknown) => {
    return unpairPeer(currentSocketPath, peerId);
  });

  ipcMain.handle('mesh:set-discoverable', async (_event, enabled: unknown) => {
    return setDiscoverable(currentSocketPath, enabled);
  });

  ipcMain.handle('mesh:get-nearby-peers', async () => {
    return getNearbyPeers(currentSocketPath);
  });

  ipcMain.handle('mesh:list-messages', async (_event, peerId: unknown) => {
    return listMessages(currentSocketPath, typeof peerId === 'string' ? peerId : undefined);
  });

  ipcMain.handle('mesh:clear-messages', async (_event, peerId: unknown) => {
    return clearMessages(currentSocketPath, typeof peerId === 'string' ? peerId : undefined);
  });

  ipcMain.handle('mesh:get-storage-mode', async () => {
    return getStorageMode(currentSocketPath);
  });

  ipcMain.handle(
    'mesh:set-storage-mode',
    async (_event, mode: unknown, migrate: unknown, wipeDisk: unknown) => {
      return setStorageMode(currentSocketPath, mode, migrate, wipeDisk);
    }
  );

  ipcMain.handle('mesh:set-relay', async (_event, enabled: unknown) => {
    return setRelay(currentSocketPath, enabled);
  });

  ipcMain.handle('mesh:send-message', async (_event, payload: unknown) => {
    return sendMessage(currentSocketPath, payload);
  });

  ipcMain.handle('mesh:get-config', async (): Promise<IpcResult<AppConfig>> => {
    return { ok: true, data: buildConfig() };
  });

  ipcMain.handle(
    'mesh:set-socket-path',
    async (_event, nextPath: unknown): Promise<IpcResult<AppConfig>> => {
      const validated = validateSocketPath(nextPath);
      if (!validated.ok) {
        return { ok: false, error: validated.error };
      }
      currentSocketPath = validated.value;
      return { ok: true, data: buildConfig() };
    }
  );

  ipcMain.handle(
    'mesh:set-default-mode',
    async (_event, mode: unknown): Promise<IpcResult<AppConfig>> => {
      const normalized = normalizeLauncherMode(mode);
      if (!normalized) {
        return { ok: false, error: 'Default launch mode must be "gui" or "cli".' };
      }
      const saved = writeLauncherMode(normalized as LauncherMode);
      if (!saved.ok) {
        return { ok: false, error: saved.error };
      }
      return { ok: true, data: buildConfig() };
    }
  );

  ipcMain.handle('mesh:pick-cert-file', async (): Promise<IpcResult<CertFileResult | null>> => {
    const parent = BrowserWindow.getFocusedWindow() ?? mainWindow ?? undefined;
    const options: Electron.OpenDialogOptions = {
      title: 'Select pinned TLS certificate (PEM)',
      properties: ['openFile'],
      filters: [
        { name: 'PEM Certificates', extensions: ['pem', 'crt', 'cer', 'txt'] },
        { name: 'All Files', extensions: ['*'] }
      ]
    };
    const selection = parent
      ? await dialog.showOpenDialog(parent, options)
      : await dialog.showOpenDialog(options);

    if (selection.canceled || selection.filePaths.length === 0) {
      return { ok: true, data: null };
    }

    const filePath = selection.filePaths[0];
    try {
      const stat = await fs.stat(filePath);
      if (!stat.isFile()) {
        return { ok: false, error: 'Selected path is not a regular file.' };
      }
      if (stat.size === 0) {
        return { ok: false, error: 'Selected certificate file is empty.' };
      }
      if (stat.size > MAX_CERT_BYTES) {
        return {
          ok: false,
          error: `Certificate file exceeds ${MAX_CERT_BYTES} bytes limit.`
        };
      }
      const content = await fs.readFile(filePath, 'utf8');
      if (!validatePem(content)) {
        return {
          ok: false,
          error: 'Selected file does not appear to contain a PEM certificate.'
        };
      }
      return {
        ok: true,
        data: {
          name: path.basename(filePath),
          content: content.trim(),
          bytes: stat.size
        }
      };
    } catch (error) {
      const message = error instanceof Error ? error.message : 'Unable to read certificate file.';
      return { ok: false, error: message };
    }
  });
}

function createWindow(): void {
  mainWindow = new BrowserWindow({
    width: 1120,
    height: 760,
    minWidth: 780,
    minHeight: 560,
    title: 'Freeborn Mesh',
    backgroundColor: '#101c33',
    titleBarStyle: process.platform === 'darwin' ? 'hiddenInset' : 'default',
    trafficLightPosition: process.platform === 'darwin' ? { x: 16, y: 16 } : undefined,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      webSecurity: true,
      allowRunningInsecureContent: false
    }
  });

  const packagedIndexPath = path.join(__dirname, '../dist/index.html');
  const packagedIndexUrl = pathToFileURL(packagedIndexPath).href;
  const devServerUrl = process.env.VITE_DEV_SERVER_URL;
  let devServerOrigin: string | null = null;
  if (devServerUrl) {
    try {
      devServerOrigin = new URL(devServerUrl).origin;
    } catch {
      devServerOrigin = null;
    }
  }

  mainWindow.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  mainWindow.webContents.on('will-navigate', (event, targetUrl) => {
    try {
      const parsed = new URL(targetUrl);
      if (devServerOrigin && parsed.origin === devServerOrigin) return;
      if (parsed.href === packagedIndexUrl) return;
    } catch {
      // invalid URL - block navigation
    }
    event.preventDefault();
  });

  if (devServerUrl) {
    void mainWindow.loadURL(devServerUrl);
  } else {
    void mainWindow.loadFile(packagedIndexPath);
  }

  mainWindow.on('closed', () => {
    mainWindow = null;
  });
}

const launcherDecision = decideLauncherMode({
  argv: process.argv,
  isPackaged: app.isPackaged,
  env: process.env,
  stdinIsTty: Boolean(process.stdin.isTTY),
  stdoutIsTty: Boolean(process.stdout.isTTY),
  configMode: readLauncherMode()
});

if (launcherDecision.mode === 'cli') {
  void runCliDelegation(launcherDecision.forwardedArgs, process.env, process.resourcesPath).then(
    (exitCode) => {
      app.exit(exitCode);
    }
  );
} else {
  app.whenReady().then(async () => {
    registerIpcHandlers();
    await ensureDaemonRunning();
    createWindow();

    app.on('activate', () => {
      if (BrowserWindow.getAllWindows().length === 0) {
        createWindow();
      }
    });
  });

  app.on('will-quit', () => {
    const daemon = managedDaemon;
    managedDaemon = null;
    if (daemon && daemon.exitCode === null && !daemon.killed) {
      daemon.kill('SIGTERM');
      const forceKillTimer = setTimeout(() => {
        if (daemon.exitCode === null) {
          try {
            daemon.kill('SIGKILL');
          } catch {
            // process already exited
          }
        }
      }, 2000);
      forceKillTimer.unref();
      daemon.once('exit', () => {
        clearTimeout(forceKillTimer);
      });
    }
  });

  app.on('window-all-closed', () => {
    if (process.platform !== 'darwin') {
      app.quit();
    }
  });
}
