import type { IpcResult, UpdateCheckResult } from './types';

export const UPDATE_MANIFEST_URL = 'https://downloads.freeborn.dev/mesh/latest.json';
export const UPDATE_FETCH_TIMEOUT_MS = 8000;
export const MAX_MANIFEST_BYTES = 65536;

// Replace with the release signing minisign public key before enabling trusted downloads.
export const PINNED_MINISIGN_PUBLIC_KEY =
  'PLACEHOLDER_MINISIGN_PUBLIC_KEY_REPLACE_BEFORE_RELEASE';

export const MINISIGN_VERIFICATION_NOTICE =
  'Automatic downloads and execution are disabled. Before trusting or installing any release artifact, verify its SHA-256 checksum and signature with the pinned minisign public key.';

const SEMVER_REGEX = /^v?(\d+)\.(\d+)\.(\d+)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

function parseSemverTuple(version: string): [number, number, number] | null {
  const match = SEMVER_REGEX.exec(version.trim());
  if (!match) return null;
  return [Number.parseInt(match[1], 10), Number.parseInt(match[2], 10), Number.parseInt(match[3], 10)];
}

export function normalizeVersion(version: string): string | null {
  const trimmed = version.trim();
  if (!SEMVER_REGEX.test(trimmed)) return null;
  return trimmed.startsWith('v') ? trimmed.slice(1) : trimmed;
}

export function compareSemver(a: string, b: string): number | null {
  const pa = parseSemverTuple(a);
  const pb = parseSemverTuple(b);
  if (!pa || !pb) return null;
  for (let i = 0; i < 3; i++) {
    if (pa[i] > pb[i]) return 1;
    if (pa[i] < pb[i]) return -1;
  }
  return 0;
}

function asOptionalHttpsUrl(value: unknown): string | null {
  if (typeof value !== 'string' || !value.trim()) return null;
  try {
    const parsed = new URL(value.trim());
    if (parsed.protocol !== 'https:') return null;
    return parsed.href;
  } catch {
    return null;
  }
}

export interface ParsedUpdateManifest {
  version: string;
  publishedAt: string | null;
  notesUrl: string | null;
  checksumsUrl: string | null;
  signatureUrl: string | null;
}

export function parseAndValidateManifest(rawText: string): ParsedUpdateManifest | null {
  let obj: unknown;
  try {
    obj = JSON.parse(rawText);
  } catch {
    return null;
  }
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) {
    return null;
  }
  const record = obj as Record<string, unknown>;
  if (typeof record.version !== 'string') {
    return null;
  }
  const version = normalizeVersion(record.version);
  if (!version) {
    return null;
  }

  return {
    version,
    publishedAt: typeof record.published_at === 'string' ? record.published_at.trim() || null : null,
    notesUrl: asOptionalHttpsUrl(record.notes_url),
    checksumsUrl: asOptionalHttpsUrl(record.checksums_url),
    signatureUrl: asOptionalHttpsUrl(record.signature_url)
  };
}

export async function checkForUpdates(
  currentVersion: string,
  options?: { manifestUrl?: string; timeoutMs?: number }
): Promise<IpcResult<UpdateCheckResult>> {
  const manifestUrl = options?.manifestUrl ?? UPDATE_MANIFEST_URL;
  const timeoutMs = options?.timeoutMs ?? UPDATE_FETCH_TIMEOUT_MS;

  let parsedUrl: URL;
  try {
    parsedUrl = new URL(manifestUrl);
    if (parsedUrl.protocol !== 'https:') {
      return { ok: false, error: 'Update manifest URL must use HTTPS.' };
    }
  } catch {
    return { ok: false, error: 'Invalid update manifest URL.' };
  }

  const normalizedCurrent = normalizeVersion(currentVersion) ?? currentVersion.trim();
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);

  try {
    const response = await fetch(parsedUrl.href, {
      method: 'GET',
      cache: 'no-store',
      headers: { Accept: 'application/json' },
      signal: controller.signal
    });

    if (!response.ok) {
      return {
        ok: false,
        error: `Update check failed with HTTP ${response.status}.`
      };
    }

    const contentLengthHeader = response.headers.get('content-length');
    if (contentLengthHeader) {
      const len = Number.parseInt(contentLengthHeader, 10);
      if (Number.isFinite(len) && len > MAX_MANIFEST_BYTES) {
        return { ok: false, error: 'Update manifest exceeded maximum allowed size.' };
      }
    }

    const text = await response.text();
    if (Buffer.byteLength(text, 'utf8') > MAX_MANIFEST_BYTES) {
      return { ok: false, error: 'Update manifest exceeded maximum allowed size.' };
    }

    const manifest = parseAndValidateManifest(text);
    if (!manifest) {
      return { ok: false, error: 'Update manifest format or version is invalid.' };
    }

    const cmp = compareSemver(manifest.version, normalizedCurrent);
    const updateAvailable = cmp !== null ? cmp > 0 : manifest.version !== normalizedCurrent;

    return {
      ok: true,
      data: {
        currentVersion: normalizedCurrent,
        latestVersion: manifest.version,
        updateAvailable,
        publishedAt: manifest.publishedAt,
        notesUrl: manifest.notesUrl,
        checksumsUrl: manifest.checksumsUrl,
        signatureUrl: manifest.signatureUrl,
        manifestUrl: parsedUrl.href,
        minisignKeyPinned: !PINNED_MINISIGN_PUBLIC_KEY.includes('PLACEHOLDER'),
        minisignKeyHint: PINNED_MINISIGN_PUBLIC_KEY,
        verificationNotice: MINISIGN_VERIFICATION_NOTICE,
        checkedAt: new Date().toISOString()
      }
    };
  } catch (err) {
    if (err instanceof Error && err.name === 'AbortError') {
      return { ok: false, error: `Update check timed out after ${timeoutMs}ms.` };
    }
    const message = err instanceof Error ? err.message : 'Unable to reach update server.';
    return { ok: false, error: message };
  } finally {
    clearTimeout(timer);
  }
}
