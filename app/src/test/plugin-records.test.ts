import { describe, expect, it } from "vitest";
import {
  closeFrame,
  MAX_FRAME_METADATA_BYTES,
  validateGateRecord,
  type BitmapLike,
  type RecordContext,
} from "../plugins/records";

class FakeBitmap implements BitmapLike {
  closed = 0;
  constructor(readonly width = 96, readonly height = 128) {}
  close() {
    this.closed += 1;
  }
}

function frame() {
  const bitmap = new FakeBitmap();
  const record = {
    t: "frame",
    seq: 1,
    epoch: 4,
    bitmaps: [bitmap],
    actors: new Float32Array([0, 0, 0, 96, 128, 48, 124, 0]),
    sockets: new Float32Array([0, 2, 0, -100, 1]),
    events: new Uint16Array([0, 0]),
    stats: new Float32Array([1, 1, 0, 0]),
  };
  return { record, bitmap };
}

const context: RecordContext = {
  actorCount: 1,
  stageDeviceArea: 1536 * 1024 * 2,
  outstanding: { seq: 1, epoch: 4 },
  allowedSockets: new Set([2]),
  allowedEvents: new Set([0]),
  expectedApi: 1,
  initSlotCount: 1,
};

function rejected(mutate: (record: ReturnType<typeof frame>["record"]) => void, code?: number) {
  const { record, bitmap } = frame();
  mutate(record);
  const result = validateGateRecord(record, context);
  expect(result.ok).toBe(false);
  if (!result.ok && code !== undefined) expect(result.code).toBe(code);
  for (const item of record.bitmaps) expect(item.closed).toBe(1);
  if (!record.bitmaps.includes(bitmap)) expect(bitmap.closed).toBe(0);
}

describe("gate record frame validation", () => {
  it("accepts a valid positional frame and closes explicitly discarded frames", () => {
    const { record, bitmap } = frame();
    const result = validateGateRecord(record, context);
    expect(result.ok).toBe(true);
    expect(bitmap.closed).toBe(0);
    closeFrame(record as never);
    expect(bitmap.closed).toBe(1);
  });

  it("enforces credit, epoch and exact schemas and closes rejected bitmaps", () => {
    rejected((r) => { r.seq = 2; }, 5);
    rejected((r) => { r.epoch = 3; }, 5);
    rejected((r) => { (r as Record<string, unknown>).extra = true; }, 1);
    rejected((r) => { r.t = "unknown"; }, 1);
    rejected((r) => { r.actors = new Float64Array(8) as never; }, 1);
    rejected((r) => { r.actors = new Float32Array(7); }, 1);
    rejected((r) => { r.sockets = new Float32Array(4); }, 1);
    rejected((r) => { r.events = new Uint16Array(3); }, 1);
    rejected((r) => { r.stats = new Float32Array(3); }, 1);
    rejected((r) => { r.stats[0] = Number.NaN; }, 1);
    rejected((r) => { r.actors[0] = Number.POSITIVE_INFINITY; }, 1);
  });

  it("enforces bitmap dimensions, area, count and stage-relative area", () => {
    for (const [width, height] of [[0, 1], [1, 0], [4097, 1], [1, 4097], [4096, 4096]]) {
      rejected((r) => { r.bitmaps[0] = new FakeBitmap(width, height); }, 7);
    }
    rejected((r) => {
      r.bitmaps = Array.from({ length: 5 }, () => new FakeBitmap());
    }, 7);
    const { record, bitmap } = frame();
    expect(validateGateRecord(record, { ...context, stageDeviceArea: 100 }).ok).toBe(false);
    expect(bitmap.closed).toBe(1);
  });

  it("enforces src, anchor, bitmap index and declined geometry", () => {
    rejected((r) => { r.actors[0] = 1; }, 1);
    rejected((r) => { r.actors[1] = -1; }, 8);
    rejected((r) => { r.actors[3] = 0; }, 8);
    rejected((r) => { r.actors[4] = -1; }, 8);
    rejected((r) => { r.actors[1] = 97; }, 8);
    rejected((r) => { r.actors[2] = 129; }, 8);
    rejected((r) => { r.actors[5] = 97; }, 8);
    rejected((r) => { r.actors[6] = -1; }, 8);
    rejected((r) => { r.actors[7] = 2; }, 1);
    rejected((r) => {
      r.actors.fill(0);
      r.actors[7] = 1;
      r.actors[3] = 1;
    }, 1);
  });

  it("enforces declared sockets/events, counts, duplicates and finite geometry", () => {
    rejected((r) => { r.sockets[0] = 1; }, 1);
    rejected((r) => { r.sockets[1] = 3; }, 1);
    rejected((r) => { r.events[0] = 1; }, 1);
    rejected((r) => { r.events[1] = 1; }, 1);
    rejected((r) => { r.sockets = new Float32Array([0, 2, 0, 0, 0, 0, 2, 1, 1, 0]); }, 1);
    rejected((r) => { r.sockets[2] = 4 * 204.8 + 1; }, 8);
    rejected((r) => { r.sockets[4] = 7; }, 8);
    rejected((r) => {
      r.sockets = new Float32Array(Array.from({ length: 9 }, (_, i) => [0, i, 0, 0, 0]).flat());
    }, 1);
    rejected((r) => {
      r.events = new Uint16Array(Array.from({ length: 5 }, () => [0, 0]).flat());
    }, 1);
  });

  it("caps transferred typed-array metadata before per-row use", () => {
    rejected((r) => {
      r.sockets = new Float32Array(MAX_FRAME_METADATA_BYTES * 2);
    }, 1);
  });

  it("closes every bitmap in a rejected multi-bitmap message", () => {
    const { record } = frame();
    const second = new FakeBitmap();
    record.bitmaps.push(second);
    record.seq = 9;
    expect(validateGateRecord(record, context).ok).toBe(false);
    expect(record.bitmaps.map((bitmap) => bitmap.closed)).toEqual([1, 1]);
  });
});

describe("non-frame gate records", () => {
  it("validates exact ready, inited, error, violation and dead records", () => {
    expect(validateGateRecord({ t: "gate-ready" }, context).ok).toBe(true);
    expect(validateGateRecord({ t: "dead" }, context).ok).toBe(true);
    expect(validateGateRecord({ t: "ready", api: 1, slots: new Uint8Array([1]) }, { ...context, expectedReadySlots: [1] }).ok).toBe(true);
    expect(validateGateRecord({ t: "ready", api: 1, slots: new Uint8Array([2]) }, { ...context, expectedReadySlots: [1] }).ok).toBe(false);
    expect(validateGateRecord({ t: "ready", api: 2, slots: new Uint8Array([1]) }, { ...context, expectedReadySlots: [1] }).ok).toBe(false);
    expect(validateGateRecord({ t: "error", code: 5, fatal: true }, context).ok).toBe(true);
    expect(validateGateRecord({ t: "violation", code: 9 }, context).ok).toBe(true);
    expect(validateGateRecord({ t: "violation", code: 0 }, context).ok).toBe(false);
    expect(validateGateRecord({ t: "dead", extra: 0 }, context).ok).toBe(false);
  });

  it("validates inited bitset widths, vocabulary bounds and 32-index cap", () => {
    const sizes = { rigs: 12, sockets: 7, events: 8 };
    const inited = {
      t: "inited",
      slot: 0,
      rigs: new Uint32Array([0b11]),
      sockets: new Uint32Array([0b100]),
      events: new Uint32Array([1]),
    };
    expect(validateGateRecord(inited, { ...context, vocabularySizes: sizes }).ok).toBe(true);
    expect(validateGateRecord({ ...inited, slot: 1 }, { ...context, vocabularySizes: sizes }).ok).toBe(false);
    expect(validateGateRecord({ ...inited, rigs: new Uint32Array(2) }, { ...context, vocabularySizes: sizes }).ok).toBe(false);
    expect(validateGateRecord({ ...inited, rigs: new Uint32Array([1 << 12]) }, { ...context, vocabularySizes: sizes }).ok).toBe(false);
    const manySizes = { rigs: 64, sockets: 7, events: 8 };
    const many = new Uint32Array([0xffffffff, 1]);
    expect(validateGateRecord({ ...inited, rigs: many }, { ...context, vocabularySizes: manySizes }).ok).toBe(false);
  });
});
