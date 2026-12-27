import { invoke } from "@tauri-apps/api/core";
import { ActorInputBuilder, ACTOR_VOCAB, type BuiltActorInput } from "./actorInput";
import { FallbackWatchdog } from "./fallback";
import { DegradeLadder, type LadderTransition } from "./ladder";
import type { FallbackReason } from "./notices";
import { closeFrame, validateGateRecord, type ValidFrame } from "./records";
import { CreditScheduler } from "./scheduler";
import { HangSentinel, hangSentinelKey, type SentinelStorage } from "./sentinel";
import type { Capability, GateToHost, HostToPlugin, Tick, Viewport } from "./v1";
import type { StudioSim } from "../studio/fsm";
import { REF_H, REF_W } from "../studio/projection";

export interface PluginMount {
  mountUrl: string;
  files: Record<string, string>;
  nonce: string;
  manifest: { id: string; version: string; api: 1; slots: { "studio.actors": 1 }; entry: string };
  grants: Capability[];
  digest: string;
  changed?: boolean;
}

export type PluginViewport = Viewport & { still?: boolean; lighting?: "day" | "night" };
export interface HostBaseline { p95: number }

interface HostOptions {
  storage: SentinelStorage;
  now: number;
  hostVersion: string;
  disposeCommand: string;
  hangKey?: string;
  baseline: HostBaseline | null;
  collectMetrics: boolean;
  measureHostBudgets: boolean;
  diagnostics: boolean;
  onFrame: () => void;
  onOff: () => void;
  onStatus: (status: string) => void;
  onFallback?: (reason: FallbackReason | null) => void;
}

const DEFAULT_VIEWPORT: Viewport = {
  cssW: 1200, cssH: 800, dpr: 1, stage: { s: 1, ox: 0, oy: 0 }, viewLeft: 0, viewRight: 1536,
};

export class PluginHost {
  protected readonly scheduler = new CreditScheduler();
  protected readonly ladder = new DegradeLadder();
  protected readonly builder = new ActorInputBuilder();
  protected readonly sentinel: HangSentinel;
  protected readonly watchdog: FallbackWatchdog;
  protected readonly mountOptions: HostOptions;
  protected readonly manifest: PluginMount["manifest"];
  protected readonly hangKey: string;
  protected readonly metrics: FrameMetrics | null;
  protected readonly recordCosts: number[] = [];
  private readonly detailed: RecordDiagnostics | null;
  private firstDrawMs = 0;
  private currentFrameReceivedTs = 0;
  private runningSince = 0;
  protected port: MessagePort | null = null;
  protected attached = false;
  protected helloSent = false;
  protected status = "mount";
  protected running = false;
  protected suspended = false;
  protected disposed = false;
  protected ticksSent = 0;
  protected deadline: ReturnType<typeof setInterval> | null = null;
  protected budgetTimer: ReturnType<typeof setInterval> | null = null;
  protected epoch = 1;
  protected viewport: Viewport | null = null;
  protected viewportKey = "";
  protected built: BuiltActorInput[] = [];
  protected painted: BuiltActorInput[] = [];
  protected paintedScale = 1;
  protected inFlight: { tick: Tick; built: BuiltActorInput[]; stageArea: number; scale: number } | null = null;
  private pendingAdvance: { sim: StudioSim; input: PluginViewport } | null = null;
  private paceTimer: ReturnType<typeof setTimeout> | null = null;
  private lastAdvanceAt = Number.NEGATIVE_INFINITY;
  protected declaredRigs = new Set<number>();
  protected declaredSockets = new Set<number>();
  protected declaredEvents = new Set<number>();
  protected lastStillSignature = "";
  readonly transitions: LadderTransition[] = [];

  protected constructor(readonly mount: PluginMount, options: HostOptions) {
    this.mountOptions = options;
    this.manifest = mount.manifest;
    this.hangKey = options.hangKey ?? mount.digest;
    this.sentinel = new HangSentinel(options.storage);
    this.watchdog = new FallbackWatchdog(options.now);
    this.metrics = options.collectMetrics ? new FrameMetrics() : null;
    this.detailed = options.diagnostics ? new RecordDiagnostics() : null;
    if (this.sentinel.mount(this.hangKey, options.now) === "found") {
      this.disposed = true;
      this.scheduler.dispose();
      this.watchdog.fail();
      this.setStatus("hang");
      this.revoke(this.mount.mountUrl);
      this.mountOptions.onFallback?.("hang");
      this.mountOptions.onOff();
    } else {
      this.deadline = setInterval(() => {
        const now = performance.now();
        if (this.running) this.sentinel.healthy(now);
        if (this.watchdog.check(now, this.enforceFrameDeadline()) === "teardown") this.dispose(false, "deadline");
      }, 250);
    }
  }

  static async mountTheme(
    themeSlug: string,
    pluginId: string,
    storage: SentinelStorage,
    onFrame: () => void,
    onOff: () => void,
    onStatus: (status: string) => void,
    onFallback?: (reason: FallbackReason | null) => void,
  ): Promise<PluginHost> {
    const baseline = await sampleBaseline(1000);
    const mount = await invoke<PluginMount>("mount_theme_plugin", { request: { themeSlug, pluginId } });
    if (!validMount(mount, pluginId)) {
      await invoke("dispose_plugin_mount", { mountUrl: mount.mountUrl }).catch(() => undefined);
      throw new Error("Invalid theme plugin mount");
    }
    return new PluginHost(mount, {
      storage, now: performance.now(), hostVersion: "agendar-plugin-host/1", disposeCommand: "dispose_plugin_mount",
      baseline, collectMetrics: true, measureHostBudgets: true,
      diagnostics: import.meta.env.DEV && import.meta.env.VITE_AGENDAR_DEV_PLUGIN_DIAGNOSTICS === "1",
      onFrame, onOff, onStatus, onFallback,
    });
  }

  get currentEpoch(): number { return this.epoch; }
  get isOff(): boolean { return this.disposed || this.scheduler.isDead || this.ladder.isTeardown || this.watchdog.isOff; }

  performanceSnapshot() {
    return {
      ...this.detailed?.snapshot(this.runningSince),
      rafGap: this.metrics?.summary(),
      viewport: this.viewport,
      ladder: { level: this.ladder.currentLevel, scale: this.ladder.currentScale,
        periodMs: this.ladder.periodMs, parked: this.ladder.isParked },
      inFlight: this.inFlight ? { actors: this.inFlight.built.length,
        actorScale: this.inFlight.built[0]?.input.scale, stageArea: this.inFlight.stageArea,
        seq: this.inFlight.tick.seq, epoch: this.inFlight.tick.epoch } : null,
    };
  }

  clearHangMark(): void {
    this.mountOptions.storage.removeItem(hangSentinelKey(this.hangKey));
    this.sentinel.cleanDispose();
  }

  attachPort(port: MessagePort): void {
    if (this.attached || this.isOff) {
      port.close();
      return;
    }
    this.attached = true;
    this.setStatus("mounted");
    this.port = port;
    port.onmessage = (event) => this.receiveMeasured(event.data);
  }

  advance(now: number, sim: StudioSim, input: PluginViewport): void {
    this.lastAdvanceAt = performance.now();
    this.pendingAdvance = { sim, input };
    this.advancePending(now);
  }

  private advancePending(now: number, fromTimer = false): void {
    const pending = this.pendingAdvance;
    if (!pending || this.isOff || (fromTimer && now - this.lastAdvanceAt > 50)) return;
    const { sim, input } = pending;
    const { still = false, lighting = "day", ...viewport } = input;
    this.viewport = viewport;
    if (!this.running) return;
    this.sentinel.healthy(now);
    const nextViewportKey = JSON.stringify(viewport);
    if (nextViewportKey !== this.viewportKey) {
      this.viewportKey = nextViewportKey;
      this.epoch += 1;
      this.scheduler.changeEpoch();
    }
    if (this.watchdog.check(now, this.enforceFrameDeadline()) === "teardown") {
      this.dispose(false, "deadline");
      return;
    }
    const transition = this.ladder.maybeReprobe(now, sim.actors.filter((actor) => actor.phase !== "hidden").length, this.epoch);
    if (transition) this.applyTransition(transition);
    this.scheduler.setPeriod(this.ladder.periodMs);
    this.scheduler.setParked(this.ladder.isParked);
    if (this.ladder.isParked || !this.allowTick(viewport)) return;
    const scale = viewport.dpr * viewport.stage.s * this.ladder.currentScale;
    this.built = this.transformActors(this.builder.build(sim, { scale, still, declaredRigs: this.declaredRigs }));
    if (still) {
      const signature = JSON.stringify(this.built.map((entry) => [entry.actorId, entry.input.clip, entry.input.feet]));
      if (signature === this.lastStillSignature) return;
      this.lastStillSignature = signature;
    }
    const tick = this.scheduler.nextTick(now, { epoch: this.epoch, viewport, lighting, still,
      slots: { "studio.actors": { actors: this.built.map((entry) => entry.input) } } });
    if (!tick) {
      this.scheduleTick();
      return;
    }
    this.cancelScheduledTick();
    this.inFlight = { tick, built: this.built, stageArea: stageDeviceArea(viewport, this.ladder.currentScale), scale };
    this.watchdog.expectFrame(now);
    this.ticksSent += 1;
    this.send(tick);
  }

  private scheduleTick(): void {
    const pending = this.pendingAdvance;
    if (this.paceTimer !== null || !pending || !this.running || this.suspended || this.isOff ||
        pending.input.still || !this.allowTick(pending.input)) return;
    const now = performance.now();
    if (now - this.lastAdvanceAt > 50) {
      this.cancelScheduledTick();
      return;
    }
    const delay = this.scheduler.nextTickDelay(now);
    if (delay === null) return;
    if (delay <= 0) {
      this.advancePending(performance.now());
      return;
    }
    this.paceTimer = setTimeout(() => {
      this.paceTimer = null;
      this.advancePending(performance.now(), true);
    }, Math.max(1, delay - 4));
  }

  private cancelScheduledTick(): void {
    if (this.paceTimer !== null) clearTimeout(this.paceTimer);
    this.paceTimer = null;
  }

  paint(now: number) {
    if (this.watchdog.isOff) return null;
    const record = this.scheduler.frameForPaint(now);
    if (!record) return null;
    const scale = this.paintedScale;
    this.detailed?.paint(record.seq, performance.timeOrigin + performance.now());
    return { epoch: this.epoch, scale, actorIds: this.painted.map((entry) => entry.actorId), record };
  }

  suspend(): void {
    if (this.suspended || this.disposed) return;
    this.suspended = true;
    this.cancelScheduledTick();
    this.watchdog.pauseFrames();
    this.scheduler.suspend();
    this.send({ t: "suspend" });
  }

  resume(): void {
    if (!this.suspended || this.disposed) return;
    this.suspended = false;
    this.scheduler.resume();
    this.watchdog.resumeFrames(performance.now());
    this.send({ t: "resume" });
    if (this.inFlight) this.send(this.inFlight.tick);
    this.scheduleTick();
  }

  cleanShutdown(): void { this.dispose(true, "quit"); }

  dispose(clean = true, reason = "clean"): void {
    if (this.disposed) return;
    this.onDispose(clean, reason);
    this.disposed = true;
    const diagnosticStatus = !clean && this.detailed ? `${reason}:${JSON.stringify(this.performanceSnapshot())}` : reason;
    this.setStatus(clean ? "off" : diagnosticStatus);
    if (this.deadline) clearInterval(this.deadline);
    if (this.budgetTimer) clearInterval(this.budgetTimer);
    this.cancelScheduledTick();
    this.deadline = null;
    this.budgetTimer = null;
    this.metrics?.stop();
    this.running = false;
    this.scheduler.dispose();
    this.send({ t: "dispose" });
    this.port?.close();
    this.port = null;
    if (clean) this.sentinel.cleanDispose();
    this.watchdog.cleanDispose();
    this.revoke(this.mount.mountUrl);
    if (!clean) {
      const fallback: FallbackReason = reason === "hang" ? "hang" : reason === "deadline" ? "deadline" :
        reason.startsWith("error") ? "fatal" : "violation";
      this.mountOptions.onFallback?.(fallback);
    }
    this.mountOptions.onOff();
  }

  protected enforceFrameDeadline(): boolean { return true; }
  protected transformActors(built: BuiltActorInput[]): BuiltActorInput[] { return built; }
  protected allowTick(_viewport: Viewport): boolean { return true; }
  protected onRunning(): void {}
  protected onFrameAccepted(_frame: ValidFrame): boolean { return true; }
  protected onDispose(_clean: boolean, _reason: string): void {}
  protected persist(): void {}

  protected setStatus(status: string): void {
    this.status = status;
    this.mountOptions.onStatus(status);
    this.persist();
  }

  protected send(message: HostToPlugin): void {
    if (!this.helloSent && message.t !== "hello") return;
    if (message.t === "tick") this.detailed?.tick(message.seq, performance.timeOrigin + performance.now());
    this.post(message);
  }

  protected post(message: unknown): void { this.port?.postMessage(message); }

  protected revoke(mountUrl: string, command = this.mountOptions.disposeCommand): void {
    void invoke(command, { mountUrl }).catch(() => undefined);
  }

  private receiveMeasured(value: unknown): void {
    const started = performance.now();
    this.currentFrameReceivedTs = performance.timeOrigin + started;
    const kind = (value as { t?: string })?.t ?? "invalid";
    this.firstDrawMs = 0;
    try {
      this.receive(value);
    } finally {
      const elapsed = performance.now() - started;
      if (kind === "frame") {
        this.recordCosts.push(elapsed);
        this.detailed?.record(kind, elapsed, this.scheduler.lastValidationMs,
          this.scheduler.lastClosePreviousMs, this.firstDrawMs);
      } else {
        this.detailed?.kind(kind);
      }
      if (kind === "frame") this.scheduleTick();
    }
  }

  private receive(value: unknown): void {
    if (this.disposed) {
      closeFrame(value as ValidFrame);
      return;
    }
    const now = performance.now();
    const message = value as GateToHost;
    if (!message || typeof message !== "object" || typeof message.t !== "string") {
      this.dispose(false, "violation-1");
      return;
    }
    if (message.t !== "frame") {
      const shape = validateGateRecord(message, {
        actorCount: 0, stageDeviceArea: 1, expectedApi: this.manifest.api,
        expectedReadySlots: Object.values(this.manifest.slots), initSlotCount: 1,
        vocabularySizes: { rigs: ACTOR_VOCAB.rigKeys.length, sockets: ACTOR_VOCAB.socketNames.length, events: ACTOR_VOCAB.eventNames.length },
      });
      if (!shape.ok) {
        this.dispose(false, "violation-1");
        return;
      }
    }
    switch (message.t) {
      case "gate-ready":
        if (this.helloSent) return this.dispose(false, "violation-3");
        this.helloSent = true;
        this.setStatus("gate");
        this.send({
          t: "hello", nonce: this.mount.nonce, api: [1], slots: { "studio.actors": [1] },
          host: { version: this.mountOptions.hostVersion, platform: "macos" }, manifest: this.manifest,
          grants: this.mount.grants, files: this.mount.files,
        });
        return;
      case "ready":
        this.setStatus("ready");
        this.watchdog.ready(now);
        this.sendInit("studio.actors");
        return;
      case "inited":
        this.declaredRigs = bitset(message.rigs);
        this.declaredSockets = bitset(message.sockets);
        this.declaredEvents = bitset(message.events);
        this.running = true;
        this.runningSince = now;
        this.setStatus("running");
        this.metrics?.reset();
        this.recordCosts.length = 0;
        if (this.mountOptions.measureHostBudgets && this.mountOptions.baseline) {
          this.budgetTimer = setInterval(() => this.checkHostBudgets(), 1000);
        }
        this.mountOptions.onFallback?.(null);
        this.onRunning();
        this.mountOptions.onFrame();
        return;
      case "frame": {
        const flight = this.inFlight;
        if (!flight || flight.tick.seq !== message.seq || flight.tick.epoch !== message.epoch) {
          closeFrame(message);
          this.dispose(false, "violation-5");
          return;
        }
        const accepted = this.scheduler.acceptFrame(message, now, { actorCount: flight.built.length, stageDeviceArea: flight.stageArea,
          allowedSockets: this.declaredSockets, allowedEvents: this.declaredEvents });
        if (accepted.status === "rejected") {
          this.dispose(false, `violation-${accepted.code}`);
          return;
        }
        this.inFlight = null;
        if (this.suspended || flight.tick.epoch !== this.epoch) {
          if (!this.suspended) this.watchdog.frame(now);
          this.mountOptions.onFrame();
          return;
        }
        this.painted = flight.built;
        this.paintedScale = flight.scale;
        this.watchdog.frame(now);
        if (!this.onFrameAccepted(accepted.frame)) return;
        this.detailed?.frame(accepted.frame, flight.built.length, this.currentFrameReceivedTs);
        const change = this.ladder.observeLatency(now, accepted.latencyMs, flight.built.length, this.epoch);
        if (change) this.applyTransition(change, "plugin-latency");
        const drawStarted = performance.now();
        this.mountOptions.onFrame();
        this.firstDrawMs = performance.now() - drawStarted;
        return;
      }
      case "error":
        if (message.fatal) this.dispose(false, `error-${message.code}`);
        return;
      case "violation":
        this.dispose(false, `violation-${message.code}`);
        return;
      case "dead":
        this.dispose(false, "dead");
        return;
    }
  }

  private sendInit(slot: "studio.actors"): void {
    this.send({ t: "init", slot, major: 1, viewport: this.viewport ?? DEFAULT_VIEWPORT,
      budget: { periodMs: this.ladder.periodMs }, rigKeys: [...ACTOR_VOCAB.rigKeys],
      socketNames: [...ACTOR_VOCAB.socketNames], eventNames: [...ACTOR_VOCAB.eventNames], propNames: [] });
  }

  private applyTransition(transition: LadderTransition, teardownReason = "ladder"): void {
    this.transitions.push(transition);
    this.scheduler.setPeriod(this.ladder.periodMs);
    this.scheduler.setParked(transition.parked);
    this.send({ t: "degrade", level: transition.level, scale: transition.scale });
    if (transition.parked) this.mountOptions.onFallback?.("parked");
    if (transition.reprobe) this.mountOptions.onFallback?.(null);
    if (transition.epochChanged) {
      this.epoch += 1;
      this.scheduler.changeEpoch();
    }
    if (transition.teardown) this.dispose(false, teardownReason);
  }

  private checkHostBudgets(): void {
    const baseline = this.mountOptions.baseline;
    if (!baseline || this.disposed) return;
    const now = performance.now();
    const cost = percentile(this.recordCosts, 0.95);
    const pressure = percentile(this.metrics?.values() ?? [], 0.95);
    const actors = this.built.length;
    const costChange = this.ladder.observeHostCost(now, cost);
    const pressureChange = this.ladder.observeHostPressure(now, pressure, baseline.p95, actors, this.epoch);
    if (costChange) this.applyTransition(costChange, "host-cost");
    if (pressureChange) this.applyTransition(pressureChange, "host-pressure");
    if (this.detailed && !this.disposed) this.setStatus(`metrics:${JSON.stringify(this.performanceSnapshot())}`);
  }
}

function validMount(mount: PluginMount, pluginId: string): boolean {
  return Boolean(mount && mount.manifest?.id === pluginId && /^[0-9a-f]{32}$/.test(mount.nonce) && /^[0-9a-f]{64}$/.test(mount.digest) &&
    typeof mount.mountUrl === "string" && typeof mount.files?.[mount.manifest?.entry] === "string" &&
    mount.manifest?.slots?.["studio.actors"] === 1 && Object.keys(mount.manifest.slots).length === 1 &&
    Array.isArray(mount.grants) && mount.grants.every((grant) => grant === "webgl2" || grant === "wasm"));
}

export function stageDeviceArea(viewport: Viewport, degradeScale: number): number {
  const scale = viewport.dpr * viewport.stage.s * degradeScale;
  return REF_W * REF_H * scale * scale;
}

export function percentile(values: readonly number[], quantile: number): number {
  if (!values.length) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.max(0, Math.min(sorted.length - 1, Math.ceil(sorted.length * quantile) - 1))]!;
}

async function sampleBaseline(durationMs: number): Promise<HostBaseline | null> {
  if (typeof requestAnimationFrame !== "function") return null;
  const gaps: number[] = [];
  let last: number | null = null;
  const started = performance.now();
  await new Promise<void>((resolve) => {
    const frame = (now: number) => {
      if (last !== null) gaps.push(now - last);
      last = now;
      if (now - started >= durationMs) resolve();
      else requestAnimationFrame(frame);
    };
    requestAnimationFrame(frame);
  });
  return { p95: percentile(gaps, 0.95) };
}

class FrameMetrics {
  private gaps: number[] = [];
  private last: number | null = null;
  private raf: number | null = null;
  private active = true;

  constructor() {
    if (typeof requestAnimationFrame === "function") this.raf = requestAnimationFrame(this.frame);
  }

  private readonly frame = (now: number): void => {
    if (!this.active) return;
    if (this.last !== null) this.gaps.push(now - this.last);
    this.last = now;
    this.raf = requestAnimationFrame(this.frame);
  };

  values(): number[] { return [...this.gaps]; }
  reset(): void { this.gaps = []; this.last = null; }
  summary() {
    const gaps = this.values();
    return { samples: gaps.length, p50: percentile(gaps, 0.5), p95: percentile(gaps, 0.95), p99: percentile(gaps, 0.99),
      longest: gaps.length ? Math.max(...gaps) : 0, skippedFrames: gaps.filter((gap) => gap > 25).length };
  }
  stop(): void { this.active = false; if (this.raf !== null && typeof cancelAnimationFrame === "function") cancelAnimationFrame(this.raf); }
}

interface TimingSample { receive: number; validate: number; closePrevious: number; firstDraw: number }
interface DiagnosticFrame {
  seq: number; tickSentTs: number | null; frameReceivedTs: number; paintedTs: number | null;
  cpuMs: number | null; handlerMs: number | null;
}

class RecordDiagnostics {
  private readonly samples: TimingSample[] = [];
  private readonly sent = new Map<number, number>();
  private readonly frames: DiagnosticFrame[] = [];
  private pendingFrame: DiagnosticFrame | null = null;
  private readonly kinds = new Map<string, number>();
  private actors = 0;
  private bitmaps: { width: number; height: number; area: number }[] = [];
  private largestBitmap: { width: number; height: number; area: number } | null = null;

  kind(kind: string): void { this.kinds.set(kind, (this.kinds.get(kind) ?? 0) + 1); }

  tick(seq: number, sentAt: number): void { this.sent.set(seq, sentAt); }

  frame(frame: ValidFrame, actors: number, receivedAt: number): void {
    this.actors = actors;
    const present = frame.stats.length === 4 ? frame.stats[3]! : 0;
    this.pendingFrame = { seq: frame.seq, tickSentTs: this.sent.get(frame.seq) ?? null,
      frameReceivedTs: receivedAt, paintedTs: null, cpuMs: (present & 1) ? frame.stats[0]! : null, handlerMs: null };
    this.bitmaps = frame.bitmaps.map((bitmap) => ({ width: bitmap.width, height: bitmap.height, area: bitmap.width * bitmap.height }));
    for (const bitmap of this.bitmaps) {
      if (!this.largestBitmap || bitmap.area > this.largestBitmap.area) this.largestBitmap = bitmap;
    }
  }

  record(kind: string, receive: number, validate: number, closePrevious: number, firstDraw: number): void {
    this.kind(kind);
    this.samples.push({ receive, validate, closePrevious, firstDraw });
    if (this.pendingFrame) {
      this.pendingFrame.handlerMs = receive;
      this.frames.push(this.pendingFrame);
      this.pendingFrame = null;
    }
  }

  paint(seq: number, paintedAt: number): void {
    const row = this.frames.findLast((frame) => frame.seq === seq);
    if (row && row.paintedTs === null) row.paintedTs = paintedAt;
  }

  snapshot(runningSince: number) {
    const elapsedMs = runningSince > 0 ? Math.max(1, performance.now() - runningSince) : 0;
    const values = (key: keyof TimingSample) => timing(this.samples.map((sample) => sample[key]));
    const tickIntervals = this.frames.slice(1).flatMap((frame, index) => {
      const previous = this.frames[index]!.tickSentTs;
      return frame.tickSentTs !== null && previous !== null ? [frame.tickSentTs - previous] : [];
    });
    const latencies = this.frames.flatMap((frame) => frame.tickSentTs === null ? [] : [frame.frameReceivedTs - frame.tickSentTs]);
    const paintDelays = this.frames.flatMap((frame) => frame.paintedTs === null ? [] : [frame.paintedTs - frame.frameReceivedTs]);
    return {
      actors: this.actors,
      frameRecords: this.samples.length,
      elapsedMs,
      recordsPerSecond: elapsedMs > 0 ? this.samples.length * 1000 / elapsedMs : 0,
      recordKinds: Object.fromEntries(this.kinds),
      bitmapSizesPerFrame: this.bitmaps,
      largestBitmap: this.largestBitmap,
      receiveMs: values("receive"),
      validateMs: values("validate"),
      closePreviousBitmapMs: values("closePrevious"),
      firstDrawMs: values("firstDraw"),
      otherReceiveMs: timing(this.samples.map((sample) => Math.max(0, sample.receive - sample.validate - sample.closePrevious - sample.firstDraw))),
      tickToFrameMs: timing(latencies),
      tickIntervalMs: timing(tickIntervals),
      minTickIntervalMs: tickIntervals.length ? Math.min(...tickIntervals) : 0,
      frameToPaintMs: timing(paintDelays),
      frameTimings: this.frames,
    };
  }
}

function timing(values: readonly number[]) {
  return {
    samples: values.length,
    p50: percentile(values, 0.5),
    p95: percentile(values, 0.95),
    p99: percentile(values, 0.99),
    longest: values.length ? Math.max(...values) : 0,
  };
}

function bitset(words: Uint32Array): Set<number> {
  const out = new Set<number>();
  for (let word = 0; word < words.length; word += 1) {
    for (let bit = 0; bit < 32; bit += 1) if ((words[word]! & (1 << bit)) !== 0) out.add(word * 32 + bit);
  }
  return out;
}
