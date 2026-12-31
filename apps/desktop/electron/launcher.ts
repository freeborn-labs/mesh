import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import type { LauncherMode } from './types';

export interface LauncherConfigFile {
  defaultMode: LauncherMode;
}

export interface LauncherDecision {
  mode: LauncherMode;
  forwardedArgs: string[];
  reason: 'flag-cli' | 'flag-gui' | 'desktop-launch' | 'env' | 'config' | 'default';
}

export function getLauncherConfigPath(): string {
  return path.join(os.homedir(), '.config', 'freeborn-mesh', 'launcher.json');
}

export function normalizeLauncherMode(value: unknown): LauncherMode | null {
  if (typeof value !== 'string') return null;
  const lower = value.trim().toLowerCase();
  if (lower === 'gui' || lower === 'cli') return lower;
  return null;
}

export function readLauncherMode(): LauncherMode {
  try {
    const raw = fs.readFileSync(getLauncherConfigPath(), 'utf8');
    const parsed = JSON.parse(raw) as Partial<LauncherConfigFile>;
    return normalizeLauncherMode(parsed.defaultMode) ?? 'gui';
  } catch {
    return 'gui';
  }
}

export function writeLauncherMode(mode: LauncherMode): { ok: true } | { ok: false; error: string } {
  const valid = normalizeLauncherMode(mode);
  if (!valid) {
    return { ok: false, error: 'Default launch mode must be "gui" or "cli".' };
  }
  const configPath = getLauncherConfigPath();
  const dir = path.dirname(configPath);
  try {
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
    const payload = `${JSON.stringify({ defaultMode: valid }, null, 2)}\n`;
    const tmpPath = `${configPath}.${process.pid}.tmp`;
    fs.writeFileSync(tmpPath, payload, { encoding: 'utf8', mode: 0o600 });
    fs.chmodSync(tmpPath, 0o600);
    fs.renameSync(tmpPath, configPath);
    fs.chmodSync(configPath, 0o600);
    return { ok: true };
  } catch (err) {
    return {
      ok: false,
      error: err instanceof Error ? err.message : 'Unable to save launcher configuration.'
    };
  }
}

function getUserArgs(argv: string[], isPackaged: boolean): string[] {
  // Packaged Electron: [binary, ...userArgs]; Unpackaged: [electron, appEntry, ...userArgs]
  const startIndex = isPackaged ? 1 : 2;
  return argv.slice(startIndex);
}

function stripElectronFlags(args: string[]): string[] {
  const result: string[] = [];
  for (const arg of args) {
    if (
      arg.startsWith('-psn_') ||
      arg.startsWith('--inspect') ||
      arg.startsWith('--remote-debugging-') ||
      arg.startsWith('--no-sandbox') ||
      arg.startsWith('--disable-gpu') ||
      arg.startsWith('--ozone-platform') ||
      arg.startsWith('--enable-logging') ||
      arg === '--'
    ) {
      continue;
    }
    result.push(arg);
  }
  return result;
}

export function decideLauncherMode(options: {
  argv: string[];
  isPackaged: boolean;
  env: NodeJS.ProcessEnv;
  stdinIsTty: boolean;
  stdoutIsTty: boolean;
  configMode: LauncherMode;
}): LauncherDecision {
  const userArgs = getUserArgs(options.argv, options.isPackaged);
  const cliFlagIdx = userArgs.indexOf('--cli');
  if (cliFlagIdx !== -1) {
    return {
      mode: 'cli',
      forwardedArgs: userArgs.slice(cliFlagIdx + 1),
      reason: 'flag-cli'
    };
  }

  if (userArgs.includes('--gui')) {
    return { mode: 'gui', forwardedArgs: [], reason: 'flag-gui' };
  }

  const hasPsnArg = userArgs.some((arg) => arg.startsWith('-psn_'));
  const isTerminalLaunch = options.stdinIsTty || options.stdoutIsTty;
  if (hasPsnArg || !isTerminalLaunch) {
    return { mode: 'gui', forwardedArgs: [], reason: 'desktop-launch' };
  }

  const envMode = normalizeLauncherMode(options.env.FREEBORN_MESH_DEFAULT_MODE);
  if (envMode) {
    return {
      mode: envMode,
      forwardedArgs: envMode === 'cli' ? stripElectronFlags(userArgs) : [],
      reason: 'env'
    };
  }

  const configMode = normalizeLauncherMode(options.configMode) ?? 'gui';
  return {
    mode: configMode,
    forwardedArgs: configMode === 'cli' ? stripElectronFlags(userArgs) : [],
    reason: configMode === 'cli' ? 'config' : 'default'
  };
}

function isExecutableFile(candidate: string): boolean {
  try {
    const stat = fs.statSync(candidate);
    if (!stat.isFile()) return false;
    fs.accessSync(candidate, fs.constants.X_OK);
    return true;
  } catch {
    return false;
  }
}

export function resolveCliBinary(env: NodeJS.ProcessEnv, resourcesPath?: string): string | null {
  const envOverride = env.FREEBORN_MESH_CLI?.trim();
  if (envOverride) {
    return isExecutableFile(envOverride) ? envOverride : null;
  }

  if (resourcesPath) {
    const bundled = path.join(resourcesPath, 'bin', 'freeborn-mesh');
    if (isExecutableFile(bundled)) {
      return bundled;
    }
  }

  const pathEnv = env.PATH ?? '';
  for (const dir of pathEnv.split(path.delimiter)) {
    if (!dir) continue;
    const candidate = path.join(dir, 'freeborn-mesh');
    if (isExecutableFile(candidate)) {
      return candidate;
    }
  }

  return null;
}

export function runCliDelegation(
  args: string[],
  env: NodeJS.ProcessEnv,
  resourcesPath?: string
): Promise<number> {
  const binary = resolveCliBinary(env, resourcesPath);
  if (!binary) {
    const hint = env.FREEBORN_MESH_CLI
      ? `FREEBORN_MESH_CLI is set to "${env.FREEBORN_MESH_CLI}" but it is not an executable file.`
      : 'Could not find the standalone "freeborn-mesh" binary in resources/bin or PATH.';
    process.stderr.write(`freeborn-mesh launcher: ${hint}\n`);
    return Promise.resolve(127);
  }

  return new Promise((resolve) => {
    const child = spawn(binary, args, {
      stdio: 'inherit',
      env
    });

    child.on('error', (err) => {
      process.stderr.write(`freeborn-mesh launcher: failed to execute ${binary}: ${err.message}\n`);
      resolve(126);
    });

    child.on('close', (code, signal) => {
      if (typeof code === 'number') {
        resolve(code);
      } else if (signal) {
        resolve(128);
      } else {
        resolve(0);
      }
    });
  });
}
