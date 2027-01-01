import { app, BrowserWindow, dialog, ipcMain, Menu, nativeImage, Tray } from 'electron';
import fs from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import zlib from 'node:zlib';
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
import { ensureDaemonRunning, stopManagedDaemon } from './sidecar';
import { checkForUpdates } from './updater';
import type { AppConfig, CertFileResult, IpcResult, LauncherMode, StatusReport } from './types';

const MAX_CERT_BYTES = 65536;
const envSocket = process.env.FREEBORN_MESH_SOCKET?.trim();
const envDefaultMode = normalizeLauncherMode(process.env.FREEBORN_MESH_DEFAULT_MODE);
let currentSocketPath = envSocket || DEFAULT_SOCKET_PATH;
let mainWindow: BrowserWindow | null = null;
let tray: Tray | null = null;
let trayStatusLabel = 'Daemon Offline';
let quitCleanupStarted = false;
let quitCleanupDone = false;

function crc32(buf: Buffer): number {
  let crc = 0xffffffff;
  for (let i = 0; i < buf.length; i++) {
    crc ^= buf[i];
    for (let j = 0; j < 8; j++) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function pngChunk(type: string, data: Buffer): Buffer {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, 'ascii');
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([len, typeBuf, data, crcBuf]);
}

function createTrayIcon(): Electron.NativeImage {
  const size = 16;
  const raw = Buffer.alloc((size * 4 + 1) * size);
  for (let y = 0; y < size; y++) {
    const rowStart = y * (size * 4 + 1);
    raw[rowStart] = 0; // filter byte: None
    for (let x = 0; x < size; x++) {
      const dx = Math.abs(x - 7.5);
      const dy = Math.abs(y - 7.5);
      const dist = dx + dy;
      const inOuterRing = dist >= 4.2 && dist <= 6.2;
      const inCenter = dx <= 1.2 && dy <= 1.2;
      const px = rowStart + 1 + x * 4;
      if (inOuterRing || inCenter) {
        raw[px] = 0;
        raw[px + 1] = 0;
        raw[px + 2] = 0;
        raw[px + 3] = 255;
      }
    }
  }

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // color type RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  const png = Buffer.concat([
    signature,
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', zlib.deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0))
  ]);

  const icon = nativeImage.createFromBuffer(png, { scaleFactor: 1.0 });
  if (process.platform === 'darwin') {
    icon.setTemplateImage(true);
  }
  return icon;
}

function showMainWindow(): void {
  if (!mainWindow || mainWindow.isDestroyed()) {
    createWindow();
    return;
  }
  if (mainWindow.isMinimized()) {
    mainWindow.restore();
  }
  mainWindow.show();
  mainWindow.focus();
}

function updateTrayMenu(): void {
  if (!tray) return;
  const menu = Menu.buildFromTemplate([
    {
      label: 'Open Freeborn Mesh',
      click: () => showMainWindow()
    },
    {
      label: trayStatusLabel,
      enabled: false
    },
    { type: 'separator' },
    {
      label: 'Quit',
      click: () => {
        app.quit();
      }
    }
  ]);
  tray.setToolTip(`Freeborn Mesh — ${trayStatusLabel}`);
  tray.setContextMenu(menu);
}

function setTrayStatus(report: StatusReport | null): void {
  const nextLabel = !report
    ? 'Daemon Offline'
    : report.relay_enabled === true
      ? 'Relay Mode'
      : 'Direct P2P';
  if (nextLabel !== trayStatusLabel) {
    trayStatusLabel = nextLabel;
    updateTrayMenu();
  }
}

function createTray(): void {
  if (tray) return;
  tray = new Tray(createTrayIcon());
  tray.on('click', () => {
    showMainWindow();
  });
  updateTrayMenu();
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
    const res = await fetchStatus(currentSocketPath);
    setTrayStatus(res.ok && res.data ? res.data : null);
    return res;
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
    const res = await setRelay(currentSocketPath, enabled);
    if (res.ok && typeof enabled === 'boolean') {
      trayStatusLabel = enabled ? 'Relay Mode' : 'Direct P2P';
      updateTrayMenu();
    }
    return res;
  });

  ipcMain.handle('mesh:send-message', async (_event, payload: unknown) => {
    return sendMessage(currentSocketPath, payload);
  });

  ipcMain.handle('mesh:check-for-updates', async () => {
    return checkForUpdates(app.getVersion());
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
    createTray();
    await ensureDaemonRunning({
      socketPath: currentSocketPath,
      userDataPath: app.getPath('userData'),
      isPackaged: app.isPackaged,
      resourcesPath: process.resourcesPath,
      appPath: app.getAppPath()
    });
    const initialStatus = await fetchStatus(currentSocketPath);
    setTrayStatus(initialStatus.ok && initialStatus.data ? initialStatus.data : null);
    createWindow();

    app.on('activate', () => {
      showMainWindow();
    });
  });

  app.on('before-quit', (event) => {
    if (quitCleanupDone) return;
    event.preventDefault();
    if (quitCleanupStarted) return;
    quitCleanupStarted = true;
    if (tray) {
      tray.destroy();
      tray = null;
    }
    void stopManagedDaemon().finally(() => {
      quitCleanupDone = true;
      app.quit();
    });
  });

  app.on('will-quit', () => {
    if (tray) {
      tray.destroy();
      tray = null;
    }
    void stopManagedDaemon();
  });

  app.on('window-all-closed', () => {
    if (process.platform !== 'darwin') {
      app.quit();
    }
  });
}
