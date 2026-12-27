import type { DegradeLevel, DegradeScale } from "./v1";

export const LEVEL_PERIODS_MS = [1000 / 60, 1000 / 30, 1000 / 15] as const;
export const RESOLUTION_RUNG: readonly DegradeScale[] = [1, 0.75, 0.5];

export interface LadderTransition {
  level: DegradeLevel;
  scale: DegradeScale;
  epochChanged: boolean;
  parked: boolean;
  teardown: boolean;
  reprobe: boolean;
}

export class DegradeLadder {
  private level: DegradeLevel = 0;
  private scale: DegradeScale = 1;
  private samples: { at: number; value: number }[] = [];
  private levelTwoOverSince: number | null = null;
  private hostCostOverSince: number | null = null;
  private pressureOverSince: number | null = null;
  private parked = false;
  private teardown = false;
  private probing = false;
  private probes = 0;
  private actorCount = 0;
  private epoch = 1;
  private parkedActorCount = 0;
  private parkedEpoch = 1;
  private lastProbeAt = 0;

  get periodMs(): number {
    return LEVEL_PERIODS_MS[this.level];
  }

  get currentLevel(): DegradeLevel {
    return this.level;
  }

  get currentScale(): DegradeScale {
    return this.scale;
  }

  get isParked(): boolean {
    return this.parked;
  }

  get isTeardown(): boolean {
    return this.teardown;
  }

  get probeCount(): number {
    return this.probes;
  }

  observeLatency(now: number, latencyMs: number, actorCount = this.actorCount, epoch = this.epoch): LadderTransition | null {
    this.actorCount = actorCount;
    this.epoch = epoch;
    if (this.parked || this.teardown || !Number.isFinite(latencyMs) || latencyMs < 0) return null;
    this.samples.push({ at: now, value: latencyMs });
    this.samples = this.samples.filter((sample) => now - sample.at <= 10_000);
    if (this.samples.length === 0 || now - this.samples[0]!.at < 3000) return null;

    if (p95(this.samples) > this.periodMs) {
      if (this.level < 2) return this.changeLevel((this.level + 1) as DegradeLevel);
      if (this.levelTwoOverSince === null) this.levelTwoOverSince = now - 3000;
      if (now - this.levelTwoOverSince >= 10_000) return this.park(now);
      return null;
    }
    this.levelTwoOverSince = null;
    if (this.level === 0 || now - this.samples[0]!.at < 10_000) return null;
    const fasterPeriod = LEVEL_PERIODS_MS[this.level - 1]!;
    if (p95(this.samples) < fasterPeriod * 0.7) {
      return this.changeLevel((this.level - 1) as DegradeLevel);
    }
    return null;
  }

  observeHostCost(now: number, p95Ms: number): LadderTransition | null {
    if (this.teardown || this.parked) return null;
    if (Number.isFinite(p95Ms) && p95Ms > 2) {
      this.hostCostOverSince ??= now;
      if (now - this.hostCostOverSince >= 5000) {
        this.teardown = true;
        return this.transition(false, false, true, false);
      }
    } else {
      this.hostCostOverSince = null;
    }
    return null;
  }

  observeHostPressure(
    now: number,
    pluginP95Ms: number,
    baselineP95Ms: number,
    actorCount = this.actorCount,
    epoch = this.epoch,
  ): LadderTransition | null {
    this.actorCount = actorCount;
    this.epoch = epoch;
    if (this.parked || this.teardown) return null;
    if (!Number.isFinite(pluginP95Ms) || !Number.isFinite(baselineP95Ms)) return null;
    if (pluginP95Ms <= baselineP95Ms + 4) {
      this.pressureOverSince = null;
      return null;
    }
    this.pressureOverSince ??= now;
    const rung = RESOLUTION_RUNG.indexOf(this.scale);
    if (rung < RESOLUTION_RUNG.length - 1) {
      this.scale = RESOLUTION_RUNG[rung + 1]!;
      this.pressureOverSince = null;
      this.levelTwoOverSince = null;
      return this.transition(true, false, false, false);
    }
    if (now - this.pressureOverSince >= 5000) return this.park(now);
    return null;
  }

  maybeReprobe(now: number, actorCount: number, epoch: number): LadderTransition | null {
    if (!this.parked || this.teardown) return null;
    const actorDrop = actorCount <= this.parkedActorCount * 0.75;
    if ((!actorDrop && epoch === this.parkedEpoch) || now - this.lastProbeAt < 60_000 || this.probes >= 5) {
      return null;
    }
    this.parked = false;
    this.probing = true;
    this.probes += 1;
    this.lastProbeAt = now;
    this.actorCount = actorCount;
    this.epoch = epoch;
    this.samples = [];
    this.levelTwoOverSince = null;
    this.pressureOverSince = null;
    return this.transition(false, false, false, true);
  }

  private changeLevel(level: DegradeLevel): LadderTransition {
    this.level = level;
    this.samples = [];
    this.levelTwoOverSince = null;
    this.probing = false;
    return this.transition(false, false, false, false);
  }

  private park(now: number): LadderTransition {
    if (this.probing && this.probes >= 5) {
      this.teardown = true;
      this.parked = false;
      return this.transition(false, false, true, false);
    }
    this.parked = true;
    this.probing = false;
    this.parkedActorCount = this.actorCount;
    this.parkedEpoch = this.epoch;
    this.lastProbeAt = now;
    this.samples = [];
    this.levelTwoOverSince = null;
    this.pressureOverSince = null;
    return this.transition(false, true, false, false);
  }

  private transition(
    epochChanged: boolean,
    parked: boolean,
    teardown: boolean,
    reprobe: boolean,
  ): LadderTransition {
    return {
      level: this.level,
      scale: this.scale,
      epochChanged,
      parked: parked || this.parked,
      teardown: teardown || this.teardown,
      reprobe,
    };
  }
}

function p95(samples: readonly { value: number }[]): number {
  const values = samples.map((sample) => sample.value).sort((a, b) => a - b);
  return values[Math.max(0, Math.ceil(values.length * 0.95) - 1)]!;
}
