import { spawn, type ChildProcess } from 'node:child_process';
import fsSync from 'node:fs';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fetchStatus } from './ipc-client';

let managedDaemon: ChildProcess | null = null;
let stopPromise: Promise<void> | null = null;

function daemonBinaryNames(platform: NodeJS.Platform = process.platform): string[] {
  return platform === 'win32' ? ['freeborn-meshd.exe', 'freeborn-meshd'] : ['freeborn-meshd'];
}

function isExecutableFile(candidate: string): boolean {
  try {
    const stat = fsSync.statSync(candidate);
    if (!stat.isFile()) return false;
    if (process.platform !== 'win32') {
      fsSync.accessSync(candidate, fsSync.constants.X_OK);
    }
    return true;
  } catch {
    return false;
  }
}

export function findDaemonBinary(options: {
  isPackaged: boolean;
  resourcesPath: string;
  appPath: string;
  env?: NodeJS.ProcessEnv;
  platform?: NodeJS.Platform;
}): string | null {
  const env = options.env ?? process.env;
  const platform = options.platform ?? process.platform;
  const names = daemonBinaryNames(platform);
  const candidates: string[] = [];

  const envOverride = env.FREEBORN_MESH_DAEMON?.trim();
  if (envOverride) {
    candidates.push(envOverride);
  }

  // Packaged layout: sidecar bundled under resourcesPath or resourcesPath/bin.
  for (const name of names) {
    candidates.push(path.join(options.resourcesPath, 'bin', name));
    candidates.push(path.join(options.resourcesPath, name));
  }

  // Dev fallback paths when running unpackaged from the monorepo.
  if (!options.isPackaged) {
    for (const name of names) {
      candidates.push(path.join(options.appPath, '../../target/release', name));
      candidates.push(path.join(options.appPath, '../../target/debug', name));
    }
  }

  for (const candidate of candidates) {
    if (isExecutableFile(candidate)) {
      return candidate;
    }
  }

  return null;
}

export async function ensureDaemonRunning(options: {
  socketPath: string;
  userDataPath: string;
  isPackaged: boolean;
  resourcesPath: string;
  appPath: string;
  env?: NodeJS.ProcessEnv;
}): Promise<{ started: boolean; binary: string | null }> {
  const probe = await fetchStatus(options.socketPath);
  if (probe.ok) {
    return { started: false, binary: null };
  }

  const env = options.env ?? process.env;
  const binary = findDaemonBinary({
    isPackaged: options.isPackaged,
    resourcesPath: options.resourcesPath,
    appPath: options.appPath,
    env
  });
  if (!binary) {
    return { started: false, binary: null };
  }

  const stateDir = path.join(options.userDataPath, 'daemon');
  await fs.mkdir(stateDir, { recursive: true, mode: 0o700 });
  const statePath = env.FREEBORN_MESH_STATE?.trim() || path.join(stateDir, 'state.json');

  let exited = false;
  const child = spawn(binary, [], {
    env: {
      ...env,
      FREEBORN_MESH_SOCKET: options.socketPath,
      FREEBORN_MESH_STATE: statePath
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
    if (exited) {
      return { started: false, binary };
    }
    try {
      const stat = await fs.stat(options.socketPath);
      if (stat.isSocket()) {
        return { started: true, binary };
      }
    } catch {
      // wait for daemon socket
    }
    await new Promise((r) => setTimeout(r, 100));
  }

  return { started: !exited, binary };
}

export function stopManagedDaemon(timeoutMs = 2000): Promise<void> {
  if (stopPromise) {
    return stopPromise;
  }

  const daemon = managedDaemon;
  managedDaemon = null;
  if (!daemon || daemon.exitCode !== null || daemon.killed) {
    return Promise.resolve();
  }

  stopPromise = new Promise<void>((resolve) => {
    let finished = false;
    const done = () => {
      if (finished) return;
      finished = true;
      clearTimeout(forceKillTimer);
      stopPromise = null;
      resolve();
    };

    const forceKillTimer = setTimeout(() => {
      if (daemon.exitCode === null) {
        try {
          daemon.kill('SIGKILL');
        } catch {
          // process already exited
        }
      }
      done();
    }, timeoutMs);
    forceKillTimer.unref();

    daemon.once('exit', done);

    try {
      daemon.kill('SIGTERM');
    } catch {
      done();
    }
  });

  return stopPromise;
}
