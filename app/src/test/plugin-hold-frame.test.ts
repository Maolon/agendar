import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { MockGate, type BitmapFactory } from "../../plugin-kit/mockGate";
import type { BuiltActorInput } from "../plugins/actorInput";
import { PluginHost, type PluginMount, type PluginViewport } from "../plugins/productionHost";
import { CreditScheduler } from "../plugins/scheduler";
import type { SentinelStorage } from "../plugins/sentinel";
import type { StudioSim } from "../studio/fsm";
import type { Tick } from "../plugins/v1";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const bitmapFactory: BitmapFactory = () => ({ width: 96, height: 128, close: vi.fn() });
const actors = [{ actorId: "actor", input: {} as never }] satisfies BuiltActorInput[];
const context = { actorCount: 1, stageDeviceArea: 10_000_000 };
const input: Omit<Tick, "t" | "seq" | "timeMs" | "dtMs"> = {
  epoch: 1,
  viewport: { cssW: 1200, cssH: 800, dpr: 1, stage: { s: 1, ox: 0, oy: 0 }, viewLeft: 0, viewRight: 1536 },
  lighting: "day",
  still: false,
  slots: { "studio.actors": { actors: [] } },
};

describe("scheduler holds the last frame while the mount is alive", () => {
  it("keeps the on-screen frame through a stall longer than 0.5 s", () => {
    const scheduler = new CreditScheduler();
    const gate = new MockGate(bitmapFactory);
    const record = gate.frame(scheduler.nextTick(0, input)!, actors);
    scheduler.acceptFrame(record, 10, context);
    expect(scheduler.frameForPaint(531)).toBe(record);
    expect(scheduler.frameForPaint(2_900)).toBe(record);
    for (const bitmap of record.bitmaps) expect(bitmap.close).not.toHaveBeenCalled();
  });

  it("keeps the previous frame through an epoch change until the new epoch's frame arrives", () => {
    const scheduler = new CreditScheduler();
    const gate = new MockGate(bitmapFactory);
    const shown = gate.frame(scheduler.nextTick(0, input)!, actors);
    scheduler.acceptFrame(shown, 10, context);
    const inFlight = gate.frame(scheduler.nextTick(20, input)!, actors);
    scheduler.changeEpoch();
    expect(scheduler.frameForPaint(21)).toBe(shown);
    scheduler.acceptFrame(inFlight, 30, context);
    for (const bitmap of inFlight.bitmaps) expect(bitmap.close).toHaveBeenCalledTimes(1);
    expect(scheduler.frameForPaint(31)).toBe(shown);
    const next = gate.frame(scheduler.nextTick(40, { ...input, epoch: 2 })!, actors);
    scheduler.acceptFrame(next, 50, context);
    expect(scheduler.frameForPaint(51)).toBe(next);
    for (const bitmap of shown.bitmaps) expect(bitmap.close).toHaveBeenCalledTimes(1);
  });

  it("still drops to sprites when parked, suspended or disposed", () => {
    for (const action of ["park", "suspend", "dispose"] as const) {
      const scheduler = new CreditScheduler();
      const gate = new MockGate(bitmapFactory);
      const record = gate.frame(scheduler.nextTick(0, input)!, actors);
      scheduler.acceptFrame(record, 10, context);
      if (action === "park") scheduler.setParked(true);
      if (action === "suspend") scheduler.suspend();
      if (action === "dispose") scheduler.dispose();
      expect(scheduler.frameForPaint(11)).toBeNull();
      for (const bitmap of record.bitmaps) expect(bitmap.close).toHaveBeenCalledTimes(1);
    }
  });
});

const digest = "d".repeat(64);
const mount: PluginMount = {
  mountUrl: `agendar-plugin://localhost/${"a".repeat(32)}/runner.html`,
  nonce: "b".repeat(32),
  files: { "plugin/main.mjs": `agendar-plugin://localhost/${"a".repeat(32)}/${"c".repeat(32)}` },
  manifest: { id: "example.engine", version: "1.0.0", api: 1, slots: { "studio.actors": 1 }, entry: "plugin/main.mjs" },
  grants: [], digest,
};
class Port {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  sent: unknown[] = [];
  postMessage(message: unknown): void { this.sent.push(message); }
  close(): void {}
  receive(message: unknown): void { this.onmessage?.({ data: message }); }
}
const store = (): SentinelStorage => {
  const values = new Map<string, string>();
  return { getItem: (key) => values.get(key) ?? null, setItem: (key, value) => { values.set(key, value); }, removeItem: (key) => { values.delete(key); } };
};
const viewport: PluginViewport = { cssW: 1200, cssH: 800, dpr: 1, stage: { s: 1, ox: 0, oy: 0 }, viewLeft: 0, viewRight: 1536 };
const emptySim = { actors: [], timeMs: 0 } as unknown as StudioSim;
const ticks = (port: Port) => port.sent.filter((message): message is Tick => (message as Tick).t === "tick");

describe("production host paints the held frame at its own scale", () => {
  let now = 0;
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("requestAnimationFrame", undefined);
    vi.spyOn(performance, "now").mockImplementation(() => now);
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (command) => command === "mount_theme_plugin" ? structuredClone(mount) : undefined);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  async function running() {
    now = 0;
    const host = await PluginHost.mountTheme("example", "example.engine", store(), vi.fn(), vi.fn(), vi.fn(), vi.fn());
    const port = new Port();
    const gate = new MockGate(bitmapFactory);
    host.attachPort(port as unknown as MessagePort);
    port.receive({ t: "gate-ready" });
    port.receive({ t: "ready", api: 1, slots: new Uint8Array([1]) });
    port.receive({ t: "inited", slot: 0, rigs: new Uint32Array([0]), sockets: new Uint32Array([0]), events: new Uint32Array([0]) });
    host.advance(now, emptySim, viewport);
    const first = gate.frame(ticks(port)[0]!, []);
    now = 9;
    port.receive(first);
    expect(host.paint(10)?.record).toBe(first);
    return { host, port, gate, first };
  }

  it("keeps painting the last frame through a 0.6 s display stall", async () => {
    const { host, first } = await running();
    now = 620;
    expect(host.paint(now)?.record).toBe(first);
    host.dispose(true);
  });

  it("keeps painting the previous frame, at the scale it was drawn at, across a resize", async () => {
    const { host, first } = await running();
    now = 30;
    host.advance(now, emptySim, { ...viewport, dpr: 2 });
    const painted = host.paint(now);
    expect(painted?.record).toBe(first);
    expect(painted?.scale).toBe(1);
    host.dispose(true);
  });
});
