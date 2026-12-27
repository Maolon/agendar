export interface SentinelStorage {
  getItem: (key: string) => string | null;
  setItem: (key: string, value: string) => void;
  removeItem: (key: string) => void;
}

export type SentinelMount = "armed" | "found";

export class HangSentinel {
  private digest: string | null = null;
  private armedAt = 0;

  constructor(private readonly storage: SentinelStorage) {}

  mount(digest: string, now: number): SentinelMount {
    this.digest = digest;
    if (this.storage.getItem(hangSentinelKey(digest)) !== null) return "found";
    this.arm(digest, now);
    return "armed";
  }

  tryAgain(now: number): void {
    if (this.digest) this.storage.removeItem(hangSentinelKey(this.digest));
    if (this.digest) this.arm(this.digest, now);
  }

  healthy(now: number): void {
    if (this.digest && now - this.armedAt >= 10_000) this.clear();
  }

  cleanDispose(): void {
    this.clear();
  }

  cleanShutdown(): void {
    this.clear();
  }

  private arm(digest: string, now: number): void {
    this.digest = digest;
    this.armedAt = now;
    this.storage.setItem(hangSentinelKey(digest), "1");
  }

  private clear(): void {
    if (this.digest) this.storage.removeItem(hangSentinelKey(this.digest));
    this.digest = null;
  }
}

export function hangSentinelKey(digest: string): string {
  return `agendar.plugin-hang.v1:${digest}`;
}
