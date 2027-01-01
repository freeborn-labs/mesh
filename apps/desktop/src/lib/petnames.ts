export const PETNAME_KEY = 'freeborn-mesh-petnames';

function normalizePeerKey(peerId: string): string {
  return peerId.trim().toLowerCase();
}

function normalizePetnameValue(value: string): string | null {
  const cleaned = value.trim();
  return cleaned.length > 0 ? cleaned : null;
}

function normalizePetnameMap(input: Record<string, unknown>): Record<string, string> {
  const result: Record<string, string> = {};
  for (const [key, value] of Object.entries(input)) {
    if (typeof value !== 'string') continue;
    const normalizedKey = normalizePeerKey(key);
    const normalizedValue = normalizePetnameValue(value);
    if (normalizedKey && normalizedValue) {
      result[normalizedKey] = normalizedValue;
    }
  }
  return result;
}

export function loadPetnames(): Record<string, string> {
  if (typeof localStorage === 'undefined') return {};
  try {
    const raw = localStorage.getItem(PETNAME_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    return normalizePetnameMap(parsed as Record<string, unknown>);
  } catch {
    return {};
  }
}

export function savePetnames(map: Record<string, string>): void {
  if (typeof localStorage === 'undefined') return;
  try {
    const normalized = normalizePetnameMap(map);
    localStorage.setItem(PETNAME_KEY, JSON.stringify(normalized));
  } catch {
    // Ignore storage errors
  }
}

export function getPetname(peerId: string): string | null {
  const key = normalizePeerKey(peerId);
  if (!key) return null;
  return loadPetnames()[key] ?? null;
}

export function setPetname(peerId: string, value: string): Record<string, string> {
  const map = loadPetnames();
  const key = normalizePeerKey(peerId);
  if (!key) return map;
  const cleaned = normalizePetnameValue(value);
  if (cleaned) {
    map[key] = cleaned;
  } else {
    delete map[key];
  }
  savePetnames(map);
  return map;
}
