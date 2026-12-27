import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { PluginHost, type PluginMount, type PluginViewport } from "../plugins/productionHost";
import { hangSentinelKey, type SentinelStorage } from "../plugins/sentinel";
import type { StudioSim } from "../studio/fsm";
import type { Tick } from "../plugins/v1";
import { MockGate } from "../../plugin-kit/mockGate";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const digest = "d".repeat(64);
const mount: PluginMount = {
  mountUrl: `agendar-plugin://localhost/${"a".repeat(32)}/runner.html`,
  nonce: "b".repeat(32),
  files: { "plugin/main.mjs": `agendar-plugin://localhost/${"a".repeat(32)}/${"c".repeat(32)}` },
  manifest: { id: "example.engine", version: "1.0.0", api: 1, slots: { "studio.actors": 1 }, entry: "plugin/main.mjs" },
  grants: ["wasm"], digest,
};

class Port {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  sent: unknown[] = [];
  closed = false;
  postMessage(message: unknown): void { this.sent.push(message); }
  close(): void { this.closed = true; }
  receive(message: unknown): void { this.onmessage?.({ data: message }); }
}

function storage(): SentinelStorage & { values: Map<string, string> } {
  const values = new Map<string, string>();
  return { values, getItem: (key) => values.get(key) ?? null, setItem: (key, value) => { values.set(key, value); }, removeItem: (key) => { values.delete(key); } };
}

async function production(store: ReturnType<typeof storage>, onFallback = vi.fn()) {
  const host = await PluginHost.mountTheme("example", "example.engine", store, vi.fn(), vi.fn(), vi.fn(), onFallback);
  return { host, onFallback };
}

const viewport: PluginViewport = {
  cssW: 1200, cssH: 800, dpr: 1,
  stage: { s: 1, ox: 0, oy: 0 }, viewLeft: 0, viewRight: 1536,
};
const emptySim = { actors: [], timeMs: 0 } as unknown as StudioSim;
const ticks = (port: Port) => port.sent.filter((message): message is Tick => (message as Tick).t === "tick");

describe("production theme Worker host", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("requestAnimationFrame", undefined);
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (command) => command === "mount_theme_plugin" ? structuredClone(mount) : undefined);
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("arms by snapshot digest and sends only native grants and filtered slots", async () => {
    const store = storage();
    const { host } = await production(store);
    expect(store.values.has(hangSentinelKey(digest))).toBe(true);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("mount_theme_plugin", {
      request: { themeSlug: "example", pluginId: "example.engine" },
    });
    const port = new Port();
    host.attachPort(port as unknown as MessagePort);
    port.receive({ t: "gate-ready" });
    const hello = port.sent[0] as any;
    expect(hello.manifest.slots).toEqual({ "studio.actors": 1 });
    expect(hello.grants).toEqual(["wasm"]);
    expect(hello.files).toEqual(mount.files);
    host.dispose(true);
    expect(store.values.size).toBe(0);
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("dispose_plugin_mount", { mountUrl: mount.mountUrl });
  });

  it("keeps a found digest off until explicit retry and revokes the unused mount", async () => {
    const store = storage();
    store.setItem(hangSentinelKey(digest), "1");
    const { host, onFallback } = await production(store);
    expect(host.isOff).toBe(true);
    expect(onFallback).toHaveBeenCalledWith("hang");
    expect(vi.mocked(invoke)).toHaveBeenCalledWith("dispose_plugin_mount", { mountUrl: mount.mountUrl });
    host.clearHangMark();
    expect(store.values.size).toBe(0);
    host.dispose(true);
  });

  it("retains a crash mark, clears clean dispose, and clears after ten healthy seconds", async () => {
    const store = storage();
    const { host } = await production(store);
    const port = new Port();
    host.attachPort(port as unknown as MessagePort);
    port.receive({ t: "violation", code: 5 });
    expect(store.values.has(hangSentinelKey(digest))).toBe(true);
    host.clearHangMark();

    const healthy = await production(store);
    const healthyPort = new Port();
    healthy.host.attachPort(healthyPort as unknown as MessagePort);
    healthyPort.receive({ t: "gate-ready" });
    healthyPort.receive({ t: "ready", api: 1, slots: new Uint8Array([1]) });
    healthyPort.receive({ t: "inited", slot: 0, rigs: new Uint32Array([1]), sockets: new Uint32Array([0]), events: new Uint32Array([0]) });
    await vi.advanceTimersByTimeAsync(10_001);
    expect(healthy.host.isOff).toBe(false);
    expect(store.values.size).toBe(0);
    healthy.host.dispose(true);
  });

  it("issues the next credit at the level period without waiting for another rAF", async () => {
    let now = 0;
    const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
    const { host } = await production(storage());
    const port = new Port();
    const gate = new MockGate(() => ({ width: 96, height: 128, close: vi.fn() }));
    host.attachPort(port as unknown as MessagePort);
    port.receive({ t: "gate-ready" });
    port.receive({ t: "ready", api: 1, slots: new Uint8Array([1]) });
    port.receive({ t: "inited", slot: 0, rigs: new Uint32Array([0]), sockets: new Uint32Array([0]), events: new Uint32Array([0]) });
    host.advance(now, emptySim, viewport);
    const first = ticks(port)[0]!;
    now = 9;
    port.receive(gate.frame(first, []));
    now = 17;
    await vi.advanceTimersByTimeAsync(8);
    expect(ticks(port).map((tick) => tick.seq)).toEqual([1, 2]);
    expect(ticks(port)[1]!.timeMs - first.timeMs).toBeGreaterThanOrEqual(1000 / 60);
    host.dispose(true);
    clock.mockRestore();
  });

  it("keeps level 0 at 60 Hz with a simulated 120 Hz paint clock", async () => {
    const started = performance.now();
    const { host } = await production(storage());
    const port = new Port();
    const gate = new MockGate(() => ({ width: 96, height: 128, close: vi.fn() }));
    host.attachPort(port as unknown as MessagePort);
    port.receive({ t: "gate-ready" });
    port.receive({ t: "ready", api: 1, slots: new Uint8Array([1]) });
    port.receive({ t: "inited", slot: 0, rigs: new Uint32Array([0]), sockets: new Uint32Array([0]), events: new Uint32Array([0]) });
    host.advance(started, emptySim, viewport);
    let answered = ticks(port)[0]!.seq;
    await vi.advanceTimersByTimeAsync(1);
    port.receive(gate.frame(ticks(port)[0]!, []));
    for (let tick = 1; tick <= 60; tick += 1) {
      await vi.advanceTimersByTimeAsync(1000 / 120 - 1);
      host.advance(performance.now(), emptySim, viewport);
      expect(ticks(port).at(-1)!.seq).toBe(answered);
      await vi.advanceTimersByTimeAsync(1000 / 120 + 0.001);
      host.advance(performance.now(), emptySim, viewport);
      const current = ticks(port).at(-1)!;
      expect(current.seq).toBe(answered + 1);
      answered = current.seq;
      await vi.advanceTimersByTimeAsync(1);
      port.receive(gate.frame(current, []));
    }
    const sent = ticks(port).map((tick) => tick.timeMs);
    expect(sent.length).toBeGreaterThanOrEqual(59);
    expect(sent.length).toBeLessThanOrEqual(62);
    for (let index = 1; index < sent.length; index += 1) {
      expect(sent[index]! - sent[index - 1]!).toBeGreaterThanOrEqual(1000 / 60 - 1);
    }
    host.dispose(true);
  });

  it("stops timer pacing after 50 ms without advance and resumes on the next display frame", async () => {
    const started = performance.now();
    const { host } = await production(storage());
    const port = new Port();
    const gate = new MockGate(() => ({ width: 96, height: 128, close: vi.fn() }));
    host.attachPort(port as unknown as MessagePort);
    port.receive({ t: "gate-ready" });
    port.receive({ t: "ready", api: 1, slots: new Uint8Array([1]) });
    port.receive({ t: "inited", slot: 0, rigs: new Uint32Array([0]), sockets: new Uint32Array([0]), events: new Uint32Array([0]) });
    host.advance(started, emptySim, viewport);
    for (const expected of [2, 3]) {
      await vi.advanceTimersByTimeAsync(1);
      port.receive(gate.frame(ticks(port).at(-1)!, []));
      await vi.advanceTimersByTimeAsync(17);
      expect(ticks(port).at(-1)!.seq).toBe(expected);
    }
    await vi.advanceTimersByTimeAsync(1);
    port.receive(gate.frame(ticks(port).at(-1)!, []));
    await vi.advanceTimersByTimeAsync(100);
    expect(ticks(port).at(-1)!.seq).toBe(3);
    host.advance(performance.now(), emptySim, viewport);
    expect(ticks(port).at(-1)!.seq).toBe(4);
    host.dispose(true);
  });

  it("mounts a newly verified digest from a scan-to-mount race", async () => {
    const changedDigest = "e".repeat(64);
    vi.mocked(invoke).mockImplementation(async (command) => command === "mount_theme_plugin"
      ? { ...structuredClone(mount), digest: changedDigest, changed: true } : undefined);
    const store = storage();
    const { host } = await production(store);
    expect(host.isOff).toBe(false);
    expect(store.values.has(hangSentinelKey(changedDigest))).toBe(true);
    expect(store.values.has(hangSentinelKey(digest))).toBe(false);
    host.dispose(true);
  });
});
