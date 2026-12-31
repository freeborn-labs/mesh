/**
 * Smart multi-format pairing parser & Bech32m (fb1...) Peer ID codec.
 * Note: PAKE code generation/parsing is strictly UI format handling;
 * real cryptographic PAKE (SPAKE2/CPace) must run inside freeborn-meshd.
 */

const BECH32_CHARSET = 'qpzry9x8gf2tvdw0s3jn54khce6mua7l';
const BECH32M_CONST = 0x2bc830a3;
const HRP = 'fb';

const GENERATOR = [0x3b6a57b2, 0x26508e6d, 0x1ea119fa, 0x3d4233dd, 0x2a1462b3];

function polymod(values: number[]): number {
  let chk = 1;
  for (const v of values) {
    const b = chk >>> 25;
    chk = ((chk & 0x1ffffff) << 5) ^ v;
    for (let i = 0; i < 5; i++) {
      if ((b >>> i) & 1) chk ^= GENERATOR[i];
    }
  }
  return chk;
}

function hrpExpand(hrp: string): number[] {
  const ret: number[] = [];
  for (let i = 0; i < hrp.length; i++) ret.push(hrp.charCodeAt(i) >>> 5);
  ret.push(0);
  for (let i = 0; i < hrp.length; i++) ret.push(hrp.charCodeAt(i) & 31);
  return ret;
}

function convertBits(data: number[], fromBits: number, toBits: number, pad: boolean): number[] | null {
  let acc = 0;
  let bits = 0;
  const ret: number[] = [];
  const maxv = (1 << toBits) - 1;
  for (const value of data) {
    if (value < 0 || value >>> fromBits !== 0) return null;
    acc = (acc << fromBits) | value;
    bits += fromBits;
    while (bits >= toBits) {
      bits -= toBits;
      ret.push((acc >>> bits) & maxv);
    }
  }
  if (pad) {
    if (bits > 0) ret.push((acc << (toBits - bits)) & maxv);
  } else if (bits >= fromBits || ((acc << (toBits - bits)) & maxv) !== 0) {
    return null;
  }
  return ret;
}

export function encodeBech32mPeerId(hex: string): string | null {
  const clean = hex.trim().toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(clean)) return null;
  const bytes: number[] = [];
  for (let i = 0; i < 64; i += 2) {
    bytes.push(parseInt(clean.slice(i, i + 2), 16));
  }
  const words = convertBits(bytes, 8, 5, true);
  if (!words) return null;
  const combined = [...hrpExpand(HRP), ...words, 0, 0, 0, 0, 0, 0];
  const mod = polymod(combined) ^ BECH32M_CONST;
  const checksum: number[] = [];
  for (let i = 0; i < 6; i++) {
    checksum.push((mod >>> (5 * (5 - i))) & 31);
  }
  return `${HRP}1${[...words, ...checksum].map((w) => BECH32_CHARSET[w]).join('')}`;
}

export function decodeBech32mPeerId(input: string): { ok: true; hex: string } | { ok: false; error: string } {
  const clean = input.trim().toLowerCase();
  const sep = clean.lastIndexOf('1');
  if (sep < 1 || sep + 7 > clean.length) {
    return { ok: false, error: 'Malformed fb1 Peer ID.' };
  }
  const hrp = clean.slice(0, sep);
  if (hrp !== HRP) {
    return { ok: false, error: `Expected prefix "${HRP}1".` };
  }
  const dataPart = clean.slice(sep + 1);
  const data: number[] = [];
  for (let i = 0; i < dataPart.length; i++) {
    const idx = BECH32_CHARSET.indexOf(dataPart[i]);
    if (idx === -1) return { ok: false, error: 'Invalid character in Peer ID.' };
    data.push(idx);
  }
  if (polymod([...hrpExpand(hrp), ...data]) !== BECH32M_CONST) {
    return { ok: false, error: 'Invalid Peer ID checksum.' };
  }
  const payload = data.slice(0, -6);
  const bytes = convertBits(payload, 5, 8, false);
  if (!bytes || bytes.length !== 32) {
    return { ok: false, error: 'Peer ID must decode to 32 bytes.' };
  }
  const hex = bytes.map((b) => b.toString(16).padStart(2, '0')).join('');
  return { ok: true, hex };
}

export type PairingInputResult =
  | { kind: 'empty'; valid: false; badge: null; error: null }
  | { kind: 'pake'; valid: true; badge: 'PAKE Code'; code: string; error: null }
  | {
      kind: 'invite';
      valid: true;
      badge: 'Invite Link';
      peerId: string;
      alias: string | null;
      error: null;
    }
  | { kind: 'bech32'; valid: true; badge: 'Peer ID ✓'; peerId: string; error: null }
  | { kind: 'hex'; valid: true; badge: '64 hex ✓'; peerId: string; error: null }
  | { kind: 'invalid'; valid: false; badge: null; error: string };

const PAKE_WORD_RE = /^\d{1,2}-[a-z]+-[a-z]+$/i;
const PAKE_DIGITS_RE = /^\d{3}-\d{3}$/;
const HEX64_RE = /^[0-9a-f]{64}$/;

export function parsePairingInput(raw: string): PairingInputResult {
  const trimmed = raw.trim();
  if (!trimmed) {
    return { kind: 'empty', valid: false, badge: null, error: null };
  }

  // 1. Invite link: freeborn://pair/<id>?name=<alias>
  if (trimmed.toLowerCase().startsWith('freeborn://')) {
    try {
      const url = new URL(trimmed);
      if (url.hostname.toLowerCase() !== 'pair') {
        return { kind: 'invalid', valid: false, badge: null, error: 'Invite link must use freeborn://pair/<id>.' };
      }
      const idPart = decodeURIComponent(url.pathname.replace(/^\/+/, '').split('/')[0] ?? '').trim();
      const alias = url.searchParams.get('name')?.trim() || null;
      if (idPart.toLowerCase().startsWith('fb1')) {
        const decoded = decodeBech32mPeerId(idPart);
        if (!decoded.ok) {
          return { kind: 'invalid', valid: false, badge: null, error: decoded.error };
        }
        return { kind: 'invite', valid: true, badge: 'Invite Link', peerId: decoded.hex, alias, error: null };
      }
      const lower = idPart.toLowerCase();
      if (HEX64_RE.test(lower)) {
        return { kind: 'invite', valid: true, badge: 'Invite Link', peerId: lower, alias, error: null };
      }
      return { kind: 'invalid', valid: false, badge: null, error: 'Invite link contains an invalid Peer ID.' };
    } catch {
      return { kind: 'invalid', valid: false, badge: null, error: 'Malformed invite link.' };
    }
  }

  // 2. Checksummed Peer ID (fb1...)
  if (trimmed.toLowerCase().startsWith('fb1')) {
    const decoded = decodeBech32mPeerId(trimmed);
    if (!decoded.ok) {
      return { kind: 'invalid', valid: false, badge: null, error: decoded.error };
    }
    return { kind: 'bech32', valid: true, badge: 'Peer ID ✓', peerId: decoded.hex, error: null };
  }

  // 3. PAKE Code (e.g. 7-amber-lynx or 482-917)
  if (PAKE_WORD_RE.test(trimmed) || PAKE_DIGITS_RE.test(trimmed)) {
    return { kind: 'pake', valid: true, badge: 'PAKE Code', code: trimmed.toLowerCase(), error: null };
  }

  // 4. Legacy 64-character lowercase hex
  const lower = trimmed.toLowerCase();
  if (HEX64_RE.test(lower)) {
    return { kind: 'hex', valid: true, badge: '64 hex ✓', peerId: lower, error: null };
  }

  // Partial hex hint
  if (/^[0-9a-f]+$/i.test(trimmed) && trimmed.length < 64) {
    return { kind: 'invalid', valid: false, badge: null, error: `Hex Peer ID needs 64 characters (${trimmed.length}/64).` };
  }

  return {
    kind: 'invalid',
    valid: false,
    badge: null,
    error: 'Enter a PAKE code, freeborn:// invite link, fb1... Peer ID, or 64-char hex.'
  };
}

export function formatShortPeerId(hex: string): string {
  const b32 = encodeBech32mPeerId(hex);
  if (b32) {
    return `${b32.slice(0, 8)}…${b32.slice(-5)}`;
  }
  if (hex.length <= 16) return hex;
  return `${hex.slice(0, 8)}…${hex.slice(-8)}`;
}

const PAKE_ADJECTIVES = ['amber', 'birch', 'cedar', 'crisp', 'frost', 'linen', 'north', 'slate'];
const PAKE_NOUNS = ['brook', 'fjord', 'heron', 'larch', 'lynx', 'pine', 'ridge', 'stone'];

export function generatePakeCode(): string {
  const buf = new Uint8Array(3);
  if (typeof crypto !== 'undefined' && crypto.getRandomValues) {
    crypto.getRandomValues(buf);
  } else {
    buf[0] = 7;
    buf[1] = 2;
    buf[2] = 4;
  }
  const num = (buf[0] % 9) + 1;
  const adj = PAKE_ADJECTIVES[buf[1] % PAKE_ADJECTIVES.length];
  const noun = PAKE_NOUNS[buf[2] % PAKE_NOUNS.length];
  return `${num}-${adj}-${noun}`;
}

export function buildInviteUri(peerId: string, name: string): string {
  const encoded = encodeBech32mPeerId(peerId) ?? peerId;
  const cleanName = name.trim();
  return cleanName
    ? `freeborn://pair/${encoded}?name=${encodeURIComponent(cleanName)}`
    : `freeborn://pair/${encoded}`;
}

/**
 * Deterministic 21x21 high-contrast visual matrix with standard finder patterns
 * for offline preview rendering inside the Share modal (zero external requests).
 */
export function buildQrMatrix(text: string): boolean[][] {
  const size = 21;
  const grid: boolean[][] = Array.from({ length: size }, () => Array(size).fill(false));

  const drawFinder = (r0: number, c0: number) => {
    for (let r = 0; r < 7; r++) {
      for (let c = 0; c < 7; c++) {
        const edge = r === 0 || r === 6 || c === 0 || c === 6;
        const inner = r >= 2 && r <= 4 && c >= 2 && c <= 4;
        grid[r0 + r][c0 + c] = edge || inner;
      }
    }
  };

  drawFinder(0, 0);
  drawFinder(0, size - 7);
  drawFinder(size - 7, 0);

  let hash = 2166136261;
  for (let i = 0; i < text.length; i++) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }

  for (let r = 0; r < size; r++) {
    for (let c = 0; c < size; c++) {
      const inTopLeft = r < 8 && c < 8;
      const inTopRight = r < 8 && c >= size - 8;
      const inBottomLeft = r >= size - 8 && c < 8;
      if (inTopLeft || inTopRight || inBottomLeft) continue;
      if (r === 6 || c === 6) {
        grid[r][c] = (r + c) % 2 === 0;
        continue;
      }
      hash ^= (r * 31 + c * 17) & 0xff;
      hash = Math.imul(hash, 16777619);
      grid[r][c] = (hash >>> 0) % 2 === 0;
    }
  }
  return grid;
}
