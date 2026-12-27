import type { Tick } from "./v1";
import { closeFrame, validateGateRecord, type RecordContext, type ValidFrame } from "./records";

export type FrameAccept =
  | { status: "accepted"; frame: ValidFrame; latencyMs: number }
  | { status: "rejected"; code: number };

export class CreditScheduler {
  private periodMs = 1000 / 60;
  private lastSentAt: number | null = null;
  private outstanding: { seq: number; epoch: number; sentAt: number } | null = null;
  private sequence = 0;
  private latest: { frame: ValidFrame; receivedAt: number } | null = null;
  private suspended = false;
  private dropOutstanding = false;
  private parked = false;
  private dead = false;
  lastValidationMs = 0;
  lastClosePreviousMs = 0;

  setPeriod(periodMs: number): void {
    this.periodMs = periodMs;
  }

  nextTickDelay(now: number): number | null {
    if (this.dead || this.suspended || this.parked || this.outstanding) return null;
    return this.lastSentAt === null ? 0 : Math.max(0, this.periodMs - (now - this.lastSentAt));
  }

  nextTick(
    now: number,
    input: Omit<Tick, "t" | "seq" | "timeMs" | "dtMs">,
  ): Tick | null {
    const delay = this.nextTickDelay(now);
    if (delay === null || delay > 0) return null;
    const seq = this.sequence + 1;
    this.sequence = seq;
    const dtMs = this.lastSentAt === null ? 0 : Math.max(0, now - this.lastSentAt);
    this.lastSentAt = now;
    this.outstanding = { seq, epoch: input.epoch, sentAt: now };
    return { t: "tick", seq, timeMs: now, dtMs, ...input };
  }

  acceptFrame(
    value: unknown,
    now: number,
    context: Omit<RecordContext, "outstanding">,
  ): FrameAccept {
    if (this.dead || this.parked) {
      closeFrame(value as ValidFrame);
      return { status: "rejected", code: 3 };
    }
    const outstanding = this.outstanding;
    if (!outstanding) {
      closeFrame(value as ValidFrame);
      this.dead = true;
      this.closeLatest();
      return { status: "rejected", code: 5 };
    }
    this.lastValidationMs = 0;
    this.lastClosePreviousMs = 0;
    const validationStarted = performance.now();
    const result = validateGateRecord(value, { ...context, outstanding });
    this.lastValidationMs = performance.now() - validationStarted;
    if (!result.ok || result.record.t !== "frame") {
      this.dead = true;
      this.outstanding = null;
      this.closeLatest();
      return { status: "rejected", code: result.ok ? 1 : result.code };
    }
    this.outstanding = null;
    const drop = this.suspended || this.dropOutstanding;
    this.dropOutstanding = false;
    if (drop) {
      closeFrame(result.record);
    } else {
      const closeStarted = performance.now();
      this.closeLatest();
      this.lastClosePreviousMs = performance.now() - closeStarted;
      this.latest = { frame: result.record, receivedAt: now };
    }
    return { status: "accepted", frame: result.record, latencyMs: Math.max(0, now - outstanding.sentAt) };
  }

  frameForPaint(_now: number): ValidFrame | null {
    if (this.dead || this.suspended || this.parked) return null;
    return this.latest?.frame ?? null;
  }

  setParked(parked: boolean): void {
    this.parked = parked;
    if (parked) this.closeLatest();
  }

  suspend(): void {
    this.suspended = true;
    this.dropOutstanding = this.outstanding !== null;
    this.closeLatest();
  }

  resume(): void {
    if (!this.dead) this.suspended = false;
  }

  changeEpoch(): void {
    this.dropOutstanding = this.outstanding !== null;
  }

  dispose(): void {
    this.dead = true;
    this.outstanding = null;
    this.dropOutstanding = false;
    this.closeLatest();
  }

  get isDead(): boolean {
    return this.dead;
  }

  private closeLatest(): void {
    if (this.latest) closeFrame(this.latest.frame);
    this.latest = null;
  }
}
