import { describe, expect, it, vi } from "vitest";
import { MockGate, type BitmapFactory } from "../../plugin-kit/mockGate";
import type { BuiltActorInput } from "../plugins/actorInput";
import type { Tick } from "../plugins/v1";
import { CreditScheduler } from "../plugins/scheduler";

const bitmapFactory: BitmapFactory = () => ({ width: 96, height: 128, close: vi.fn() });

const actors = [{ actorId: "actor", input: {} as never }] satisfies BuiltActorInput[];
const context = { actorCount: 1, stageDeviceArea: 10_000_000 };
const input: Omit<Tick, "t" | "seq" | "timeMs" | "dtMs"> = {
  epoch: 1,
  viewport: {
    cssW: 1200,
    cssH: 800,
    dpr: 1,
    stage: { s: 1, ox: 0, oy: 0 },
    viewLeft: 0,
    viewRight: 1536,
  },
  lighting: "day",
  still: false,
  slots: { "studio.actors": { actors: [] } },
};

function tick(scheduler: CreditScheduler, now: number): Tick {
  const value = scheduler.nextTick(now, input);
  expect(value).not.toBeNull();
  return value!;
}

describe("one-credit scheduler", () => {
  it("allows one tick, folds skipped time into dtMs and enforces the current rate", () => {
    const scheduler = new CreditScheduler();
    const gate = new MockGate(bitmapFactory);
    const first = tick(scheduler, 0);
    expect(first).toMatchObject({ seq: 1, epoch: 1, dtMs: 0 });
    expect(scheduler.nextTick(17, input)).toBeNull();
    const accepted = scheduler.acceptFrame(gate.frame(first, actors), 10, context);
    expect(accepted.status).toBe("accepted");
    const second = tick(scheduler, 20);
    expect(second).toMatchObject({ seq: 2, dtMs: 20 });
    scheduler.acceptFrame(gate.frame(second, actors), 30, context);
    expect(scheduler.nextTick(30, input)).toBeNull();
    expect(tick(scheduler, 50).dtMs).toBe(30);
  });

  it("rejects wrong seq/epoch and extra credit, closing every late bitmap", () => {
    for (const fault of ["wrong-seq", "wrong-epoch"] as const) {
      const scheduler = new CreditScheduler();
      const gate = new MockGate(bitmapFactory);
      const current = tick(scheduler, 0);
      const record = gate.frame(current, actors, fault);
      const result = scheduler.acceptFrame(record, 5, context);
      expect(result).toMatchObject({ status: "rejected", code: 5 });
      expect(scheduler.isDead).toBe(true);
      for (const bitmap of record.bitmaps) expect(bitmap.close).toHaveBeenCalledTimes(1);
    }
    const scheduler = new CreditScheduler();
    const gate = new MockGate(bitmapFactory);
    const record = gate.frame(tick(scheduler, 0), actors);
    scheduler.acceptFrame(record, 5, context);
    const extra = gate.frame({ ...input, t: "tick", seq: record.seq, timeMs: 0, dtMs: 0 }, actors);
    expect(scheduler.acceptFrame(extra, 6, context)).toMatchObject({ status: "rejected", code: 5 });
    for (const bitmap of extra.bitmaps) expect(bitmap.close).toHaveBeenCalledTimes(1);
    expect(scheduler.isDead).toBe(true);
  });

  it("closes the previous frame on replacement and holds the newest one through a stall", () => {
    const scheduler = new CreditScheduler();
    const gate = new MockGate(bitmapFactory);
    const first = gate.frame(tick(scheduler, 0), actors);
    scheduler.acceptFrame(first, 10, context);
    const second = gate.frame(tick(scheduler, 20), actors);
    scheduler.acceptFrame(second, 30, context);
    for (const bitmap of first.bitmaps) expect(bitmap.close).toHaveBeenCalledTimes(1);
    expect(scheduler.frameForPaint(30)).toBe(second);
    expect(scheduler.frameForPaint(531)).toBe(second);
    for (const bitmap of second.bitmaps) expect(bitmap.close).not.toHaveBeenCalled();
  });

  it("settles but closes old credits on suspend/epoch, and rejects after park/dispose", () => {
    for (const action of ["suspend", "epoch", "park", "dispose"] as const) {
      const scheduler = new CreditScheduler();
      const gate = new MockGate(bitmapFactory);
      const current = tick(scheduler, 0);
      const record = gate.frame(current, actors);
      if (action === "suspend") scheduler.suspend();
      if (action === "epoch") scheduler.changeEpoch();
      if (action === "park") scheduler.setParked(true);
      if (action === "dispose") scheduler.dispose();
      expect(scheduler.nextTick(5, input)).toBeNull();
      const result = scheduler.acceptFrame(record, 5, context);
      expect(result.status).toBe(action === "park" || action === "dispose" ? "rejected" : "accepted");
      for (const bitmap of record.bitmaps) expect(bitmap.close).toHaveBeenCalledTimes(1);
      expect(scheduler.frameForPaint(10)).toBeNull();
      if (action === "suspend") scheduler.resume();
      if (action === "suspend" || action === "epoch") {
        expect(scheduler.nextTick(20, { ...input, epoch: 2 })?.epoch).toBe(2);
      }
    }
  });
});
