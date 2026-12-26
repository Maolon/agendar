import vm from "node:vm";
import { vi } from "vitest";
import gateSource from "../plugins/gate.ts?raw";

export interface FakeBitmap {
  width: number;
  height: number;
  close: ReturnType<typeof vi.fn>;
}

export function bitmap(width = 96, height = 128): FakeBitmap {
  return { width, height, close: vi.fn() };
}

export class FakePort {
  records: { data: any; transfer?: unknown[] }[] = [];
  onmessage: ((event: { data: any }) => void) | null = null;
  postMessage(data: any, transfer?: unknown[]): void {
    this.records.push({ data, transfer });
  }
  receive(data: any): void {
    this.onmessage?.({ data });
  }
  recordsOf(type: string): any[] {
    return this.records.filter((record) => record.data.t === type).map((record) => record.data);
  }
}

export class FakeWorker {
  static instances: FakeWorker[] = [];
  onmessage: ((event: { data: any }) => void) | null = null;
  onerror: (() => void) | null = null;
  sent: any[] = [];
  terminated = false;
  constructor(readonly url: string, readonly options?: { type?: string }) {
    FakeWorker.instances.push(this);
  }
  postMessage(message: unknown): void {
    this.sent.push(message);
  }
  terminate(): void {
    this.terminated = true;
  }
  receive(message: unknown): void {
    this.onmessage?.({ data: message });
  }
}

export interface GateHarness {
  port: FakePort;
  worker: () => FakeWorker;
  ready: () => void;
  init: (socket?: number[], event?: number[]) => void;
  tick: (epoch?: number, actorCount?: number, actorScale?: number) => any;
  frame: (overrides?: Record<string, unknown>) => any;
  receive: (message: any) => void;
  setNow: (value: number) => void;
  advanceTime: (milliseconds: number) => void;
}

export function gateHarness(): GateHarness {
  FakeWorker.instances = [];
  let now = 0;
  let sequence = 0;
  let nextTimer = 1;
  const timers = new Map<number, { at: number; callback: () => void }>();
  const advanceTime = (milliseconds: number) => {
    now += milliseconds;
    for (const [id, timer] of [...timers]) {
      if (timer.at <= now) {
        timers.delete(id);
        timer.callback();
      }
    }
  };
  const port = new FakePort();
  const context: Record<string, unknown> = {
    self: {},
    console,
    TextEncoder,
    Blob,
    Worker: FakeWorker,
    __AGENDAR_BOOT_SOURCE__: "Ym9vdA==",
    atob: () => "boot",
    URL: {
      createObjectURL: vi.fn(() => "blob:gate"),
      revokeObjectURL: vi.fn(),
    },
    Date: class extends Date {
      static override now(): number { return now; }
    },
    setTimeout: (callback: () => void, delay = 0) => {
      const id = nextTimer++;
      timers.set(id, { at: now + delay, callback });
      return id;
    },
    clearTimeout: (id: number) => { timers.delete(id); },
  };
  vm.runInNewContext(gateSource, context);
  const nonce = "a".repeat(32);
  const prefix = `agendar-plugin://localhost/${"b".repeat(32)}/`;
  const self = context.self as { onmessage: (event: unknown) => void };
  self.onmessage({ data: { t: "mount", nonce, mountUrl: prefix }, ports: [port] });
  const hello = {
    t: "hello", nonce, api: [1], slots: { "studio.actors": [1] },
    host: { version: "test", platform: "macos" },
    manifest: { id: "fixture.checker", version: "1.0.0", api: 1, slots: { "studio.actors": 1 }, entry: "plugin/main.mjs" },
    grants: ["webgl2"], files: { "plugin/main.mjs": `${prefix}${"c".repeat(32)}` },
  };
  const worker = () => {
    const value = FakeWorker.instances[0];
    if (!value) throw new Error("Plugin worker was not started");
    return value;
  };
  const readyMessage = () => ({
    t: "ready", nonce, api: 1, slots: { "studio.actors": 1 },
    plugin: { id: "fixture.checker", version: "1.0.0" },
  });
  const harness: GateHarness = {
    port, worker,
    ready: () => worker().receive(readyMessage()),
    init: (sockets = [], events = []) => {
      port.receive({ t: "init", slot: "studio.actors", major: 1,
        viewport: {}, budget: { periodMs: 16 }, rigKeys: Array.from({ length: 12 }, (_, i) => `r${i}`),
        socketNames: Array.from({ length: 7 }, (_, i) => `s${i}`), eventNames: Array.from({ length: 8 }, (_, i) => `e${i}`), propNames: [] });
      worker().receive({ t: "inited", slot: "studio.actors", rigs: [0, 1], sockets, events });
    },
    tick: (epoch = 1, actorCount = 1, actorScale = 1) => {
      sequence += 1;
      const tick = { t: "tick", seq: sequence, epoch, timeMs: 0, dtMs: 0,
        viewport: { cssW: 1200, cssH: 800, dpr: 1, stage: { s: 1, ox: 0, oy: 0 } }, lighting: "day", still: false,
        slots: { "studio.actors": { actors: Array.from({ length: actorCount }, (_, id) => ({ id: `a${id}`, scale: actorScale })) } } };
      port.receive(tick);
      return tick;
    },
    frame: (overrides = {}) => {
      const image = bitmap();
      return { t: "frame", seq: 1, epoch: 1, bitmaps: [image],
        slots: { "studio.actors": { actors: [{ bitmap: 0, src: [0, 0, 96, 128], anchor: [48, 124] }] } },
        stats: { cpuMs: 1, draws: 1, fallbacks: 0 }, ...overrides };
    },
    receive: (message) => worker().receive(message),
    setNow: (value) => { now = value; },
    advanceTime,
  };
  (harness as any).hello = hello;
  (harness as any).readyMessage = readyMessage;
  (harness as any).context = context;
  return harness;
}

export function startGate(harness: GateHarness): void {
  harness.port.receive((harness as any).hello);
}
