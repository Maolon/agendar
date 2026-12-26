export type WatchdogStatus = "running" | "sprites" | "teardown";

export class FallbackWatchdog {
  private readyAt: number | null = null;
  private lastFrameAt: number | null = null;
  private frameExpected = false;
  private framesPaused = false;
  private off = false;

  constructor(private readonly startedAt: number) {}

  ready(now: number): void {
    if (!this.off && this.readyAt === null) {
      this.readyAt = now;
      this.lastFrameAt = now;
    }
  }

  expectFrame(now: number): void {
    if (!this.off) {
      this.ready(now);
      this.frameExpected = true;
      this.lastFrameAt = now;
    }
  }

  frame(now: number): void {
    if (!this.off) {
      this.ready(now);
      this.frameExpected = false;
      this.lastFrameAt = now;
    }
  }

  pauseFrames(): void {
    this.framesPaused = true;
  }

  resumeFrames(now: number): void {
    if (this.framesPaused && this.frameExpected) this.lastFrameAt = now;
    this.framesPaused = false;
  }

  check(now: number, enforceFrameDeadline = true): WatchdogStatus {
    if (this.off) return "teardown";
    if (this.readyAt === null && now - this.startedAt >= 3000) return this.fail();
    if (enforceFrameDeadline && this.frameExpected && !this.framesPaused && this.lastFrameAt !== null) {
      if (now - this.lastFrameAt >= 3000) return this.fail();
      if (now - this.lastFrameAt >= 500) return "sprites";
    }
    return "running";
  }

  fail(): "teardown" {
    this.off = true;
    return "teardown";
  }

  cleanDispose(): void {
    this.off = true;
  }

  get isOff(): boolean {
    return this.off;
  }
}
