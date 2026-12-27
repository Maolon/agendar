export const LOCAL_KEYS = {
  channelFilter: "agendar.threads.channelFilter",
  allThreadsFilter: "agendar.threads.allFilter",
  lastPage: "agendar.nav.lastPage",
  projectPages: "agendar.nav.projectPages",
} as const;

export type LocalKey = (typeof LOCAL_KEYS)[keyof typeof LOCAL_KEYS];

function storage(): Storage | null {
  try {
    return typeof window !== "undefined" ? window.localStorage : null;
  } catch {
    return null;
  }
}

export function readText(key: LocalKey): string | null {
  try {
    return storage()?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

export function writeText(key: LocalKey, value: string | null): void {
  try {
    const store = storage();
    if (value === null) store?.removeItem(key);
    else store?.setItem(key, value);
  } catch {
  }
}

export function readJson(key: LocalKey): unknown {
  const raw = readText(key);
  if (raw === null) return null;
  try {
    return JSON.parse(raw) as unknown;
  } catch {
    return null;
  }
}

export function writeJson(key: LocalKey, value: unknown): void {
  writeText(key, value === null || value === undefined ? null : JSON.stringify(value));
}

export function readChoice<T extends string>(key: LocalKey, allowed: readonly T[], fallback: T): T {
  const value = readText(key);
  return value !== null && (allowed as readonly string[]).includes(value) ? (value as T) : fallback;
}

export function clearLocalStore(): void {
  for (const key of Object.values(LOCAL_KEYS)) writeText(key, null);
}
