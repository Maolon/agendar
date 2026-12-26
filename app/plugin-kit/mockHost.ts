import { ActorInputBuilder, ACTOR_VOCAB, type BuiltActorInput } from "../src/plugins/actorInput";
import { FallbackWatchdog } from "../src/plugins/fallback";
import { DegradeLadder, type LadderTransition } from "../src/plugins/ladder";
import type { ValidFrame } from "../src/plugins/records";
import { CreditScheduler } from "../src/plugins/scheduler";
import { HangSentinel, type SentinelStorage } from "../src/plugins/sentinel";
import type { Viewport } from "../src/plugins/v1";
import type { StudioSim } from "../src/studio/fsm";
import { MockGate, type BitmapFactory, type MockFault } from "./mockGate";

export interface MockPaint {
  epoch: number;
  scale: number;
  actorIds: readonly string[];
  record: ValidFrame;
}

export interface MockHostOptions {
  storage: SentinelStorage;
  digest?: string;
  bitmapFactory?: BitmapFactory;
  onFrame?: () => void;
  now?: number;
}

export type MockViewport = Viewport & { still?: boolean; lighting?: "day" | "night" };

export class MockPluginHost {
  private scheduler = new CreditScheduler();
  private ladder = new DegradeLadder();
  private readonly builder = new ActorInputBuilder();
  private readonly gate: MockGate;
  private readonly sentinel: HangSentinel;
  private readonly digest: string;
  private readonly watchdog: FallbackWatchdog;
  private readonly onFrame?: () => void;
  private epoch = 1;
  private viewportKey = "";
  private built: BuiltActorInput[] = [];
  private disposed = false;
  private lastStillSignature = "";
  private fault: MockFault | undefined;
  readonly transitions: LadderTransition[] = [];

  constructor(options: MockHostOptions) {
    this.gate = new MockGate(options.bitmapFactory);
    this.sentinel = new HangSentinel(options.storage);
    this.digest = options.digest ?? "mock-plugin-v1";
    this.onFrame = options.onFrame;
    this.watchdog = new FallbackWatchdog(options.now ?? 0);
    this.watchdog.ready(options.now ?? 0);
    if (this.sentinel.mount(this.digest, options.now ?? 0) === "found") {
      this.disposed = true;
      this.watchdog.fail();
    }
  }

  get currentEpoch(): number {
    return this.epoch;
  }

  get isOff(): boolean {
    return this.disposed || this.scheduler.isDead || this.ladder.isTeardown || this.watchdog.isOff;
  }

  failNext(fault: MockFault): void {
    this.fault = fault;
  }

  advance(now: number, sim: StudioSim, viewport: MockViewport): void {
    if (this.isOff) return;
    this.sentinel.healthy(now);
    const { still = false, lighting = "day", ...tickViewport } = viewport;
    const nextViewportKey = JSON.stringify(tickViewport);
    if (nextViewportKey !== this.viewportKey) {
      this.viewportKey = nextViewportKey;
      this.epoch += 1;
      this.scheduler.changeEpoch();
    }
    if (this.watchdog.check(now) === "teardown") {
      this.scheduler.dispose();
      return;
    }
    const transition = this.ladder.maybeReprobe(now, sim.actors.filter((a) => a.phase !== "hidden").length, this.epoch);
    if (transition) this.applyTransition(transition);
    this.scheduler.setPeriod(this.ladder.periodMs);
    if (this.ladder.isParked) {
      this.scheduler.setParked(true);
      return;
    }
    this.scheduler.setParked(false);
    const scale = viewport.dpr * viewport.stage.s * this.ladder.currentScale;
    this.built = this.builder.build(sim, {
      scale,
      still,
      declaredRigs: new Set(ACTOR_VOCAB.rigKeys.map((_, index) => index)),
    });
    if (still) {
      const signature = JSON.stringify(this.built.map((entry) => [entry.actorId, entry.input.clip, entry.input.feet]));
      if (signature === this.lastStillSignature) return;
      this.lastStillSignature = signature;
    }
    const tick = this.scheduler.nextTick(now, {
      epoch: this.epoch,
      viewport: tickViewport,
      lighting,
      still,
      slots: { "studio.actors": { actors: this.built.map((entry) => entry.input) } },
    });
    if (!tick) return;
    this.watchdog.expectFrame(now);
    const fault = this.fault;
    this.fault = undefined;
    const record = this.gate.frame(tick, this.built, fault);
    const accepted = this.scheduler.acceptFrame(record, now, {
      actorCount: this.built.length,
      stageDeviceArea: viewport.cssW * viewport.cssH * viewport.dpr * viewport.dpr,
    });
    if (accepted.status === "rejected") {
      this.watchdog.fail();
      return;
    }
    if (fault === "duplicate" || fault === "extra-credit") {
      const late = this.gate.frame(tick, this.built);
      this.scheduler.acceptFrame(late, now, {
        actorCount: this.built.length,
        stageDeviceArea: viewport.cssW * viewport.cssH * viewport.dpr * viewport.dpr,
      });
      this.watchdog.fail();
      return;
    }
    this.watchdog.frame(now);
    const change = this.ladder.observeLatency(now, accepted.latencyMs, this.built.length, this.epoch);
    if (change) this.applyTransition(change);
    this.onFrame?.();
  }

  paint(now: number): MockPaint | null {
    if (this.watchdog.isOff) return null;
    const record = this.scheduler.frameForPaint(now);
    if (!record) return null;
    const [viewport] = this.viewportKey ? [JSON.parse(this.viewportKey) as MockViewport] : [];
    const scale = viewport ? viewport.dpr * viewport.stage.s * this.ladder.currentScale : 1;
    return {
      epoch: this.epoch,
      scale,
      actorIds: this.built.map((entry) => entry.actorId),
      record,
    };
  }

  suspend(): void {
    this.scheduler.suspend();
    this.watchdog.pauseFrames();
  }

  resume(): void {
    this.scheduler.resume();
    this.watchdog.resumeFrames(0);
  }

  dispose(clean = true): void {
    this.scheduler.dispose();
    if (clean) this.sentinel.cleanDispose();
    this.watchdog.cleanDispose();
    this.disposed = true;
  }

  private applyTransition(transition: LadderTransition): void {
    this.transitions.push(transition);
    this.scheduler.setPeriod(this.ladder.periodMs);
    this.scheduler.setParked(transition.parked);
    if (transition.epochChanged) {
      this.epoch += 1;
      this.scheduler.changeEpoch();
    }
    if (transition.teardown) {
      this.scheduler.dispose();
      this.watchdog.fail();
    }
  }
}
