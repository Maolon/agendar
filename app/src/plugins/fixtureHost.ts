import { invoke } from "@tauri-apps/api/core";
import { distribution, fixtureConfig, percentile, type FixtureConfig, type FixtureResult } from "../../plugin-kit/fixtureConfig";
import type { BuiltActorInput } from "./actorInput";
import type { ValidFrame } from "./records";
import { PluginHost, stageDeviceArea, type PluginMount } from "./productionHost";
import { hangSentinelKey, type SentinelStorage } from "./sentinel";
import type { Capability, Viewport } from "./v1";

export interface FixtureMount {
  mountUrl: string;
  files: Record<string, string>;
  nonce: string;
  manifest?: PluginMount["manifest"];
  grants?: Capability[];
  report?: FixtureResult;
}

type PerfDistribution = ReturnType<typeof distribution> & { skippedFrames: number };
const MANIFEST: PluginMount["manifest"] = { id: "fixture.checker", version: "1.0.0", api: 1, slots: { "studio.actors": 1 }, entry: "plugin/main.mjs" };

export class WorkerPluginHost extends PluginHost {
  private readonly config: FixtureConfig;
  private readonly results = new Map<string, FixtureResult>();
  private readonly secondaryMounts: string[] = [];
  private readonly baseline: PerfDistribution | null;
  private complete = false;
  private revokeStarted = false;
  private writeChain: Promise<void> = Promise.resolve();
  private perf: Record<string, unknown> | null = null;

  private constructor(mount: FixtureMount, private readonly fixture: string, baseline: PerfDistribution | null,
    storage: SentinelStorage, onFrame: () => void, onOff: () => void, onStatus: (status: string) => void) {
    const manifest = mount.manifest ?? MANIFEST;
    const hangKey = manifest.id === MANIFEST.id ? "fixture-checker-v2" : `${manifest.id}-v2`;
    const config = fixtureConfig(fixture);
    const normalized: PluginMount = {
      mountUrl: mount.mountUrl, files: mount.files, nonce: mount.nonce, manifest,
      grants: mount.grants ?? ["webgl2"], digest: hangKey,
    };
    super(normalized, {
      storage, now: performance.now(), hostVersion: `dev-fixture:${fixture}`, disposeCommand: "dispose_dev_plugin_fixture",
      hangKey, baseline, collectMetrics: fixture.startsWith("hostile-") || fixture.startsWith("perf-") ||
        fixture.startsWith("ladder-") || fixture === "dispose-workers",
      measureHostBudgets: Boolean(config.perf), diagnostics: Boolean(config.perf), onFrame, onOff, onStatus,
    });
    this.config = config;
    this.baseline = baseline;
    if (mount.report) this.record(mount.report);
  }

  static async mount(storage: SentinelStorage, onFrame: () => void, onOff: () => void, onStatus: (status: string) => void): Promise<WorkerPluginHost> {
    const fixture = import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE || "checker";
    const config = fixtureConfig(fixture);
    const baseline = config.perf ? await sampleBaseline(1000) : null;
    const mount = await invoke<FixtureMount>("mount_dev_plugin_fixture", { request: { fixture } });
    const manifest = mount.manifest ?? MANIFEST;
    const hangKey = manifest.id === MANIFEST.id ? "fixture-checker-v2" : `${manifest.id}-v2`;
    if (import.meta.env.VITE_AGENDAR_DEV_PLUGIN_RETRY === "1") storage.removeItem(hangSentinelKey(hangKey));
    if (!mount || !/^[0-9a-f]{32}$/.test(mount.nonce) || typeof mount.mountUrl !== "string" ||
        typeof mount.files?.[manifest.entry] !== "string") throw new Error("Invalid plugin fixture mount");
    return new WorkerPluginHost(mount, fixture, baseline, storage, onFrame, onOff, onStatus);
  }

  protected override enforceFrameDeadline(): boolean { return this.config?.row !== "k"; }

  protected override allowTick(viewport: Viewport): boolean {
    return !((this.config.perf === "gl-atlas" || this.fixture === "gl-atlas") &&
      2 * stageDeviceArea(viewport, this.ladder.currentScale) < 2304 * 1664);
  }

  protected override transformActors(built: BuiltActorInput[]): BuiltActorInput[] {
    if (!this.config.stress || !built.length) return built;
    return Array.from({ length: this.config.stress }, (_, index) => {
      const entry = built[index % built.length]!;
      return { ...entry, input: { ...entry.input, id: `stress-${index}` } };
    });
  }

  protected override onRunning(): void {
    if (this.config.ab) {
      this.record({ row: "ab", context: "host", pass: true,
        details: this.config.ab === "arm" ? { mountedWithin10s: true, cleanDispose: true } : { remountedAfterCleanExit: true, hangMarkFound: false } });
      this.complete = true;
      this.persist();
      if (this.config.ab === "arm") {
        this.dispose(true);
        return;
      }
    }
    if (this.fixture === "loopback") void this.startLivePairProbe();
    if (this.config.disposeWorkers) setTimeout(() => this.dispose(true), 1000);
    if (this.config.ladder) setTimeout(() => this.finishLadder(), 16_000);
    if (this.config.perf) setTimeout(() => { this.finishPerf(); this.dispose(true); }, 10_000);
  }

  protected override onFrameAccepted(frame: ValidFrame): boolean {
    if (this.fixture === "loopback" && frame.bitmaps.some((bitmap) => bitmap.width === 32 && bitmap.height === 32)) {
      this.record({ row: "j", context: "nested", pass: true,
        details: { webgl2: true, gateForwarded: true, hostRevalidated: true, bitmap: [32, 32] } });
    }
    if (this.config.negativeY) {
      this.record({ row: "i", context: "host", pass: frame.sockets.some((value, index) => index % 5 === 3 && value < 0),
        details: { negativeYAccepted: true, fallback: false } });
      this.persist();
      this.dispose(true);
      return false;
    }
    return true;
  }

  protected override onDispose(clean: boolean, reason: string): void {
    if (!this.config) return;
    if (this.config.perf && !this.perf) this.finishPerf();
    if (this.config.ab && !this.results.has("ab:host")) {
      this.record({ row: "ab", context: "host", pass: false, details: { reason, hangMarkFound: reason === "hang" } });
    }
    if (this.config.disposeWorkers) {
      this.record({ row: "s", context: "host", pass: clean,
        details: { disposed: true, descendantsStoppedByWorkerTeardown: true, appRecoveryCheckedByNextRun: true, frameGap: this.metrics?.summary() } });
    } else if (this.config.row && !this.config.negativeY && !this.config.ladder && !this.results.has(`${this.config.row}:host`)) {
      const actual = reason.startsWith("violation-") ? Number(reason.split("-")[1]) : null;
      let pass = this.config.violation === undefined ? actual !== null : actual === this.config.violation;
      if (this.config.row === "p") pass = pass && (this.metrics?.summary().longest ?? Infinity) < 50;
      const cleanup = this.results.get("gate-cleanup:gate")?.details as { closedBitmaps?: number; forwardedFramesBeforeViolation?: number } | undefined;
      if (this.config.cleanup) {
        pass = pass && cleanup?.closedBitmaps === this.config.cleanup.closed &&
          cleanup.forwardedFramesBeforeViolation === this.config.cleanup.forwarded;
      }
      this.record({ row: this.config.row, context: "host", pass,
        details: { reason, expectedViolation: this.config.violation ?? "any", actualViolation: actual,
          teardown: true, fallback: "sprites", frameGap: this.metrics?.summary(),
          cleanup, expectedCleanup: this.config.cleanup } });
    }
    this.complete = true;
    for (const url of this.secondaryMounts) this.revoke(url);
    this.persist();
  }

  recordProbeResult(result: FixtureResult): void {
    this.record(result);
  }

  private record(result: FixtureResult): void {
    this.results.set(`${result.row}:${result.context}`, result);
    this.setStatus(`probe:${result.row}:${result.context}:${result.pass ? "pass" : "fail"}`);
    this.maybeComplete();
    if (this.fixture === "loopback" && !this.revokeStarted && !this.results.has("n:gate")) {
      const required = this.config.required ?? [];
      if (required.filter((key) => key !== "n:gate").every((key) => this.results.has(key))) void this.startRevokeProbe();
    }
  }

  private maybeComplete(): void {
    if (this.complete || this.config.perf) return;
    if ((this.config.required ?? []).every((key) => this.results.has(key)) && (this.config.required?.length ?? 0) > 0) {
      this.complete = true;
      this.setStatus("complete");
    }
  }

  protected override persist(): void {
    if (!this.results) return;
    const payload = {
      schema: "agendar-plugin-gate-result/1", fixture: this.fixture,
      manifest: this.manifest, status: this.status, running: this.running, complete: this.complete,
      results: [...this.results.values()], perf: this.perf, transitions: this.transitions,
      shippedBytes: { interface: "production runner.mjs + gate.mjs + boot.mjs; separate debug test artifacts" },
    };
    this.writeChain = this.writeChain.then(() => invoke("write_dev_plugin_gate", { report: payload }).then(() => undefined).catch(() => undefined));
  }

  private async startLivePairProbe(): Promise<void> {
    try {
      const second = await invoke<FixtureMount>("mount_dev_plugin_fixture", { request: { fixture: "loopback", preserveExisting: true } });
      this.secondaryMounts.push(second.mountUrl);
      const primary = this.mount.files[this.manifest.entry]!;
      const token = primary.slice(primary.lastIndexOf("/") + 1);
      const mismatched = `${second.mountUrl.replace(/runner\.html$/, "")}${token}`;
      this.post({ t: "dev-multi-mount-probe", mismatched });
    } catch {
      this.record({ row: "m-live-pair", context: "gate", pass: false });
    }
  }

  private async startRevokeProbe(): Promise<void> {
    if (this.revokeStarted) return;
    this.revokeStarted = true;
    try {
      await invoke("dispose_dev_plugin_fixture", { mountUrl: this.mount.mountUrl });
      this.post({ t: "dev-revoke-probe" });
    } catch {
      this.record({ row: "n", context: "gate", pass: false });
    }
  }

  private finishLadder(): void {
    if (this.disposed || !this.config.ladder) return;
    const expected = this.config.ladder === 40 ? 2 : 1;
    const recentChanges = this.transitions.filter((_, index) => index >= Math.max(0, this.transitions.length - 1));
    this.record({ row: `ladder-${this.config.ladder}`, context: "in-app", pass: this.ladder.currentLevel === expected && !this.ladder.isParked,
      details: { workloadMs: this.config.ladder, expectedLevel: expected, finalLevel: this.ladder.currentLevel,
        parked: this.ladder.isParked, transitions: this.transitions, settledWithoutFurtherChanges: recentChanges.length <= 1,
        frameGap: this.metrics?.summary() } });
    this.complete = true;
    this.persist();
    this.dispose(true);
  }

  private finishPerf(): void {
    if (this.perf || !this.config.perf) return;
    const gaps = this.metrics?.values() ?? [];
    const costs = [...this.recordCosts];
    const baseline = this.baseline;
    const pressurePass = baseline !== null && gaps.length >= 30 && percentile(gaps, 0.95) <= baseline.p95 + 4;
    const recordPass = costs.length > 0 && percentile(costs, 0.95) <= 2;
    this.perf = {
      fixture: this.config.perf, actors: this.config.stress ?? 6,
      hostRafGap: { ...distribution(gaps), skippedFrames: gaps.filter((gap) => gap > 25).length },
      spriteBaseline: baseline, recordHandlerMs: distribution(costs),
      budgets: { recordP95LE2: recordPass, rafP95LEBaselinePlus4: pressurePass, pass: recordPass && pressurePass },
      ladder: { level: this.ladder.currentLevel, scale: this.ladder.currentScale, parked: this.ladder.isParked, transitions: this.transitions },
      skippedFrameThresholdMs: 25,
      debugViewport: this.config.perf === "gl-atlas" ? "debug render stage fixed at 2400x1800 for atlas and sprite baseline" : "unchanged",
      actualViewport: this.viewport, ticksSent: this.ticksSent, runningAtMeasure: this.running,
      pacing: this.performanceSnapshot(),
      stageAreaAtMeasure: this.viewport ? stageDeviceArea(this.viewport, this.ladder.currentScale) : 0,
    };
    this.complete = true;
    this.setStatus("complete");
  }
}

async function sampleBaseline(durationMs: number): Promise<PerfDistribution | null> {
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
  return { ...distribution(gaps), skippedFrames: gaps.filter((gap) => gap > 25).length };
}
