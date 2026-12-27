import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { WorkerPluginHost, type FixtureMount } from "../plugins/fixtureHost";
import type { SentinelStorage } from "../plugins/sentinel";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const mount: FixtureMount = {
  mountUrl: `agendar-plugin://localhost/${"a".repeat(32)}/runner.html`,
  nonce: "b".repeat(32),
  files: { "plugin/main.mjs": `agendar-plugin://localhost/${"a".repeat(32)}/${"c".repeat(32)}` },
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

describe("dev Worker host lifecycle", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "mount_dev_plugin_fixture") return mount;
      return undefined;
    });
  });
  afterEach(() => vi.useRealTimers());

  it("tears down no-gate/no-ready mounts on a timer without rAF advance", async () => {
    const store = storage();
    const off = vi.fn();
    const statuses: string[] = [];
    const host = await WorkerPluginHost.mount(store, vi.fn(), off, (status) => statuses.push(status));
    const port = new Port();
    host.attachPort(port as unknown as MessagePort);
    expect(host.isOff).toBe(false);
    await vi.advanceTimersByTimeAsync(3001);
    expect(host.isOff).toBe(true);
    expect(statuses).toContain("deadline");
    expect(off).toHaveBeenCalled();
    expect(port.closed).toBe(true);
    expect(vi.mocked(invoke).mock.calls).toContainEqual(["dispose_dev_plugin_fixture", { mountUrl: mount.mountUrl }]);
    expect(store.values.size).toBe(1);
  });

  it("keeps the sentinel after a violation and never sends pre-hello controls", async () => {
    const store = storage();
    const host = await WorkerPluginHost.mount(store, vi.fn(), vi.fn(), vi.fn());
    const port = new Port();
    host.attachPort(port as unknown as MessagePort);
    host.suspend();
    host.resume();
    expect(port.sent).toHaveLength(0);
    port.receive({ t: "gate-ready" });
    expect(port.sent.map((message: any) => message.t)).toEqual(["hello"]);
    host.resume();
    expect(port.sent).toHaveLength(1);
    port.receive({ t: "violation", code: 5 });
    expect(host.isOff).toBe(true);
    expect(store.values.size).toBe(1);
    host.clearHangMark();
    expect(store.values.size).toBe(0);
  });

  it("keeps an inited idle mount alive without a tick and clears a healthy mark", async () => {
    const store = storage();
    const host = await WorkerPluginHost.mount(store, vi.fn(), vi.fn(), vi.fn());
    const port = new Port();
    host.attachPort(port as unknown as MessagePort);
    port.receive({ t: "gate-ready" });
    port.receive({ t: "ready", api: 1, slots: new Uint8Array([1]) });
    port.receive({ t: "inited", slot: 0, rigs: new Uint32Array([3]), sockets: new Uint32Array([0]), events: new Uint32Array([0]) });
    await vi.advanceTimersByTimeAsync(10_001);
    expect(host.isOff).toBe(false);
    expect(store.values.size).toBe(0);
    host.dispose(true);
  });
});
