import { describe, expect, it } from "vitest";
import { bitmap, gateHarness, startGate, type GateHarness } from "./pluginWorkerHarness";

function booted(): GateHarness {
  const harness = gateHarness();
  startGate(harness);
  return harness;
}

function running(): GateHarness {
  const harness = booted();
  harness.ready();
  harness.init([0, 1], [0, 1]);
  harness.tick();
  return harness;
}

function expectViolation(harness: GateHarness, code: number): void {
  expect(harness.port.recordsOf("violation")).toEqual([{ t: "violation", code }]);
  expect(harness.port.recordsOf("dead")).toHaveLength(1);
  expect(harness.worker().terminated).toBe(true);
}

describe("gate channel binding and lifecycle", () => {
  it("rejects a wrong nonce and a non-token or foreign-mount entry before starting a plugin", () => {
    for (const change of ["nonce", "foreign", "raw"] as const) {
      const harness = gateHarness();
      const hello = structuredClone((harness as any).hello);
      if (change === "nonce") hello.nonce = "f".repeat(32);
      if (change === "foreign") hello.files["plugin/main.mjs"] = `agendar-plugin://localhost/${"d".repeat(32)}/${"c".repeat(32)}`;
      if (change === "raw") hello.files["plugin/main.mjs"] = "agendar-plugin://localhost/mount/plugin/main.mjs";
      harness.port.receive(hello);
      expect(harness.port.recordsOf("violation")).toEqual([{ t: "violation", code: 1 }]);
      expect(harness.port.recordsOf("dead")).toHaveLength(1);
      expect(harness.port.recordsOf("ready")).toHaveLength(0);
    }
  });

  it("checks ready against the nonce and mounted manifest exactly", () => {
    const harness = booted();
    const ready = (harness as any).readyMessage();
    harness.receive({ ...ready, plugin: { id: "other", version: "1.0.0" } });
    expectViolation(harness, 4);
    expect(harness.port.recordsOf("ready")).toHaveLength(0);

    const valid = booted();
    valid.ready();
    expect(valid.port.recordsOf("ready")[0]).toMatchObject({ t: "ready", api: 1 });
    expect(Array.from(valid.port.recordsOf("ready")[0].slots)).toEqual([1]);
    valid.receive((valid as any).readyMessage());
    expectViolation(valid, 3);
  });

  it("accepts inited only for an init sent in ready state, once per slot", () => {
    const early = booted();
    early.ready();
    early.receive({ t: "inited", slot: "studio.actors", rigs: [], sockets: [], events: [] });
    expectViolation(early, 3);

    const duplicate = booted();
    duplicate.ready();
    duplicate.init();
    duplicate.receive({ t: "inited", slot: "studio.actors", rigs: [], sockets: [], events: [] });
    expectViolation(duplicate, 3);
  });

  it("rejects duplicate, oversized and out-of-vocabulary inited indices", () => {
    for (const message of [
      { rigs: [0, 0], sockets: [], events: [] },
      { rigs: [99], sockets: [], events: [] },
      { rigs: Array.from({ length: 33 }, (_, i) => i), sockets: [], events: [] },
    ]) {
      const harness = booted();
      harness.ready();
      harness.port.receive({ t: "init", slot: "studio.actors", rigKeys: Array(12), socketNames: Array(7), eventNames: Array(8) });
      harness.receive({ t: "inited", slot: "studio.actors", ...message });
      expectViolation(harness, 1);
    }
  });
});

describe("gate credits, frames and teardown", () => {
  it("forwards only fixed numeric records and transfers accepted bitmaps", () => {
    const harness = running();
    const frame = harness.frame();
    harness.receive(frame);
    const record = harness.port.recordsOf("frame")[0];
    expect(record).toMatchObject({ t: "frame", seq: 1, epoch: 1 });
    expect(record.actors.constructor.name).toBe("Float32Array");
    expect(record.sockets.constructor.name).toBe("Float32Array");
    expect(record.events.constructor.name).toBe("Uint16Array");
    expect(record.stats.constructor.name).toBe("Float32Array");
    expect(record.bitmaps).toEqual(frame.bitmaps);
    expect(frame.bitmaps[0].close).not.toHaveBeenCalled();
    expect(Object.keys(record)).not.toContain("message");
  });

  it("preserves which optional frame stats were present for conformance rows", () => {
    const harness = running();
    harness.receive(harness.frame({ stats: { draws: 6 } }));
    expect(Array.from(harness.port.recordsOf("frame")[0]!.stats)).toEqual([0, 6, 0, 2]);

    const absent = running();
    const frame = absent.frame();
    delete frame.stats;
    absent.receive(frame);
    expect(Array.from(absent.port.recordsOf("frame")[0]!.stats)).toEqual([0, 0, 0, 0]);
  });

  it("tears down and closes bitmaps for stale, future and duplicate frames", () => {
    for (const change of ["seq", "epoch", "duplicate"] as const) {
      const harness = running();
      const first = harness.frame(change === "seq" ? { seq: 2 } : change === "epoch" ? { epoch: 2 } : {});
      harness.receive(first);
      if (change === "duplicate") {
        expect(harness.port.recordsOf("frame")).toHaveLength(1);
        const duplicate = harness.frame();
        harness.receive(duplicate);
        expect(duplicate.bitmaps[0].close).toHaveBeenCalledTimes(1);
      } else {
        expect(first.bitmaps[0].close).toHaveBeenCalledTimes(1);
      }
      expectViolation(harness, 5);
    }
  });

  it("closes a suspended last-credit frame without forwarding it", () => {
    const harness = running();
    harness.port.receive({ t: "suspend" });
    const frame = harness.frame();
    harness.receive(frame);
    expect(frame.bitmaps[0].close).toHaveBeenCalledTimes(1);
    expect(harness.port.recordsOf("frame")).toHaveLength(0);
    expect(harness.port.recordsOf("dead")).toHaveLength(0);
    harness.port.receive({ t: "resume" });
    harness.tick(2);
    expect(harness.worker().sent.at(-1).epoch).toBe(2);
  });

  it("checks actor count, declined shape, geometry, sockets and events", () => {
    const cases = [
      { slots: { "studio.actors": { actors: [] } }, code: 1 },
      { slots: { "studio.actors": { actors: [{ declined: true, bitmap: 0 }] } }, code: 1 },
      { slots: { "studio.actors": { actors: [{ bitmap: 0, src: [0, 0, 0, 128], anchor: [0, 0] }] } }, code: 8 },
      { slots: { "studio.actors": { actors: [{ bitmap: 0, src: [0, 0, 96, 128], anchor: [97, 0] }] } }, code: 8 },
      { slots: { "studio.actors": { actors: [{ bitmap: 0, src: [0, 0, 96, 128], anchor: [0, 0], sockets: [[2, 0, 0, 0]] }] } }, code: 8 },
      { slots: { "studio.actors": { actors: [{ bitmap: 0, src: [0, 0, 96, 128], anchor: [0, 0], events: [2] }] } }, code: 8 },
    ];
    for (const test of cases) {
      const { code, ...override } = test;
      const harness = running();
      const frame = harness.frame(override);
      harness.receive(frame);
      expect(harness.port.recordsOf("violation"), JSON.stringify(test)).toEqual([{ t: "violation", code: test.code }]);
      expect(harness.port.recordsOf("dead")).toHaveLength(1);
      expect(frame.bitmaps[0].close).toHaveBeenCalledTimes(1);
    }
  });

  it("accepts negative-y declared sockets and emits packed typed arrays", () => {
    const harness = running();
    const frame = harness.frame({ slots: { "studio.actors": { actors: [{
      bitmap: 0, src: [0, 0, 96, 128], anchor: [48, 124], sockets: [[0, 1, -100, 0]], events: [1],
    }] } } });
    harness.receive(frame);
    const record = harness.port.recordsOf("frame")[0];
    expect(Array.from(record.sockets)).toEqual([0, 0, 1, -100, 0]);
    expect(Array.from(record.events)).toEqual([0, 1]);
  });

  it("enforces bitmap caps and closes bitmaps hidden anywhere in a rejected message", () => {
    const harness = running();
    const oversized = bitmap(4097, 1);
    const nested = bitmap();
    const frame = harness.frame({ bitmaps: [oversized], extra: { nested } });
    harness.receive(frame);
    expectViolation(harness, 1);
    expect(oversized.close).toHaveBeenCalledTimes(1);
    expect(nested.close).toHaveBeenCalledTimes(1);
  });

  it("uses viewport and degrade scale for the frame area cap, not actor zero's scale", () => {
    const harness = booted();
    harness.ready();
    harness.init();
    harness.port.receive({ t: "degrade", level: 1, scale: 0.5 });
    harness.tick(1, 6, 0.01);
    const frame = harness.frame({
      bitmaps: [bitmap(600, 600)],
      slots: { "studio.actors": { actors: Array.from({ length: 6 }, () => ({
        bitmap: 0, src: [0, 0, 96, 128], anchor: [48, 124],
      })) } },
    });
    harness.receive(frame);
    expect(harness.port.recordsOf("violation")).toHaveLength(0);
    expect(harness.port.recordsOf("frame")).toHaveLength(1);
  });

  it("retransmits one credit after suspend without replacing or duplicating it", () => {
    const harness = running();
    const tick = harness.worker().sent.at(-1);
    const count = harness.worker().sent.length;
    harness.port.receive(tick);
    expect(harness.worker().sent.length).toBe(count);
    expect(harness.port.recordsOf("dead")).toHaveLength(0);
    harness.port.receive({ t: "suspend" });
    const dropped = harness.frame();
    harness.receive(dropped);
    expect(dropped.bitmaps[0].close).toHaveBeenCalledTimes(1);
    harness.port.receive({ t: "resume" });
    harness.port.receive(tick);
    expect(harness.worker().sent.at(-1)).toBe(tick);
    harness.receive(harness.frame());
    expect(harness.port.recordsOf("frame")).toHaveLength(1);
  });

  it("ignores a retransmission whose frame was already forwarded", () => {
    const harness = running();
    const tick = harness.worker().sent.at(-1);
    harness.receive(harness.frame());
    const count = harness.worker().sent.length;
    harness.port.receive(tick);
    expect(harness.worker().sent.length).toBe(count);
    expect(harness.port.recordsOf("dead")).toHaveLength(0);
    harness.port.receive({ ...tick, seq: 2 });
    expect(harness.worker().sent.at(-1).seq).toBe(2);
  });

  it("rejects a distinct second tick while one credit is outstanding", () => {
    const harness = running();
    harness.port.receive({ ...harness.worker().sent.at(-1), seq: 2, epoch: 2 });
    expectViolation(harness, 5);
  });

  it("terminates and reports before iteratively closing deep Map/Set bitmap payloads", () => {
    const harness = running();
    const deep = bitmap();
    const mapKey = bitmap();
    let root: any = { nested: null };
    let cursor = root;
    for (let index = 0; index < 20_000; index += 1) {
      cursor.nested = { nested: null };
      cursor = cursor.nested;
    }
    cursor.nested = new Map<unknown, unknown>([["bitmap", deep], [mapKey, 0]]);
    harness.receive({ t: "frame", seq: 2, epoch: 1, bitmaps: [], extra: new Set([root]) });
    expectViolation(harness, 5);
    expect(deep.close).toHaveBeenCalledTimes(1);
    expect(mapKey.close).toHaveBeenCalledTimes(1);
    expect(harness.port.recordsOf("violation")).toHaveLength(1);
  });

  it("drains and closes every late bitmap after dead without forwarding", () => {
    const harness = running();
    const rejected = harness.frame({ seq: 2 });
    harness.receive(rejected);
    expectViolation(harness, 5);
    const late = harness.frame();
    harness.receive(late);
    expect(late.bitmaps[0].close).toHaveBeenCalledTimes(1);
    expect(harness.port.recordsOf("frame")).toHaveLength(0);
    expect(harness.port.recordsOf("violation")).toHaveLength(1);
    expect(harness.port.recordsOf("dead")).toHaveLength(1);
  });
});

describe("gate-local deadlines", () => {
  it("terminates a plugin that never becomes ready with code 9", () => {
    const harness = booted();
    harness.advanceTime(2999);
    expect(harness.port.recordsOf("dead")).toHaveLength(0);
    harness.advanceTime(1);
    expectViolation(harness, 9);
  });

  it("terminates ready but never initialized with code 9", () => {
    const harness = booted();
    harness.ready();
    harness.advanceTime(3000);
    expectViolation(harness, 9);
  });

  it("terminates only an outstanding frame credit and pauses it while suspended", () => {
    const idle = booted();
    idle.ready();
    idle.init();
    idle.advanceTime(10_000);
    expect(idle.port.recordsOf("dead")).toHaveLength(0);

    const harness = running();
    harness.advanceTime(2999);
    expect(harness.port.recordsOf("dead")).toHaveLength(0);
    harness.port.receive({ t: "suspend" });
    harness.advanceTime(10_000);
    expect(harness.port.recordsOf("dead")).toHaveLength(0);
    harness.port.receive({ t: "resume" });
    harness.advanceTime(3000);
    expectViolation(harness, 9);
  });

  it("clears the frame deadline as soon as a valid frame settles", () => {
    const harness = running();
    harness.receive(harness.frame());
    harness.advanceTime(10_000);
    expect(harness.port.recordsOf("dead")).toHaveLength(0);
  });
});

describe("gate strings, errors and abuse limits", () => {
  it("checks UTF-8 bytes and ready slot count before manifest use", () => {
    const cases = [
      { message: { plugin: { id: "é".repeat(33), version: "1" } }, code: 2 },
      { message: { nonce: "x".repeat(32) }, code: 2 },
      { message: { slots: Object.fromEntries(Array.from({ length: 5 }, (_, i) => [`s${i}`, 1])) }, code: 2 },
    ];
    for (const test of cases) {
      const harness = booted();
      harness.receive({ ...(harness as any).readyMessage(), ...test.message });
      expectViolation(harness, test.code);
    }
  });

  it("keeps error messages in the gate and maps unknown codes to numeric other", () => {
    const harness = booted();
    harness.ready();
    harness.receive({ t: "error", code: "plugin_private_detail", message: "secret", fatal: false });
    expect(harness.port.recordsOf("error")).toEqual([{ t: "error", code: 0, fatal: false }]);
    harness.receive({ t: "error", code: "bad code", message: "secret", fatal: false });
    expectViolation(harness, 2);
    expect(JSON.stringify(harness.port.records)).not.toContain("secret");
  });

  it("tears down on the ninth control/error message in one second", () => {
    const harness = booted();
    harness.ready();
    for (let index = 0; index < 8; index += 1) {
      harness.receive({ t: "error", code: "asset", message: "x", fatal: false });
    }
    expectViolation(harness, 6);
  });

  it("does not let a fixed-window boundary double the rate", () => {
    const harness = booted();
    harness.ready();
    harness.setNow(999);
    for (let index = 0; index < 7; index += 1) harness.receive({ t: "error", code: "asset", message: "x", fatal: false });
    harness.setNow(1000);
    harness.receive({ t: "error", code: "asset", message: "x", fatal: false });
    expect(harness.port.recordsOf("dead")).toHaveLength(0);
    harness.receive({ t: "error", code: "asset", message: "x", fatal: false });
    expectViolation(harness, 6);
  });

  it("tears down after sixteen nonfatal errors across rate windows", () => {
    const harness = booted();
    harness.ready();
    for (let round = 0; round < 2; round += 1) {
      harness.setNow(round * 1000);
      const count = round === 0 ? 7 : 8;
      for (let index = 0; index < count; index += 1) harness.receive({ t: "error", code: "asset", message: "x", fatal: false });
    }
    harness.setNow(2000);
    harness.receive({ t: "error", code: "asset", message: "x", fatal: false });
    expect(harness.port.recordsOf("dead")).toHaveLength(0);
    harness.setNow(3000);
    harness.receive({ t: "error", code: "asset", message: "x", fatal: false });
    expectViolation(harness, 6);
  });

  it("allows a fatal boot error but forwards only its numeric code", () => {
    const harness = booted();
    harness.receive({ t: "error", code: "gpu", message: "private", fatal: true });
    expect(harness.port.recordsOf("error")).toEqual([{ t: "error", code: 3, fatal: true }]);
    expect(harness.port.recordsOf("dead")).toHaveLength(1);
    expect(harness.port.recordsOf("violation")).toHaveLength(0);
  });
});
