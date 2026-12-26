import { describe, expect, it } from "vitest";
import { LADDER_20MS, LADDER_40MS, runLadderFixture } from "../../plugin-kit/ladderFixtures";
import { DegradeLadder } from "../plugins/ladder";

describe("degrade ladder conformance", () => {
  it("settles a steady 40 ms workload at level 2 without oscillation", () => {
    expect(LADDER_40MS.level).toBe(2);
    expect(LADDER_40MS.transitions.map((t) => t.level)).toEqual([1, 2]);
    expect(LADDER_40MS.finalChangeAt).toBe(6100);
    expect(LADDER_40MS.parked).toBe(false);
    expect(LADDER_40MS.teardown).toBe(false);
  });

  it("settles a steady 20 ms workload at level 1 without oscillation", () => {
    expect(LADDER_20MS.level).toBe(1);
    expect(LADDER_20MS.transitions.map((t) => t.level)).toEqual([1]);
    expect(LADDER_20MS.finalChangeAt).toBe(3000);
    expect(LADDER_20MS.parked).toBe(false);
  });

  it("steps down over budget, parks sustained level-2 latency, and recovers under faster-level thresholds", () => {
    const slow = runLadderFixture(80);
    expect(slow.parked).toBe(true);
    expect(slow.transitions.map((t) => t.level)).toEqual([1, 2, 2]);
    expect(slow.transitions.at(-1)?.parked).toBe(true);

    const ladder = new DegradeLadder();
    for (let now = 0; now <= 6100; now += 100) ladder.observeLatency(now, 40);
    expect(ladder.currentLevel).toBe(2);
    let up1;
    for (let now = 6100; now <= 16_100; now += 100) up1 = ladder.observeLatency(now, 5) ?? up1;
    expect(up1?.level).toBe(1);
    let up0;
    for (let now = 16_100; now <= 26_100; now += 100) up0 = ladder.observeLatency(now, 5) ?? up0;
    expect(up0?.level).toBe(0);
  });

  it("walks the resolution rung with epoch changes, then parks at 0.5", () => {
    const ladder = new DegradeLadder();
    const first = ladder.observeHostPressure(0, 30, 10, 6, 1);
    expect(first).toMatchObject({ scale: 0.75, epochChanged: true });
    const second = ladder.observeHostPressure(1000, 30, 10, 6, 2);
    expect(second).toMatchObject({ scale: 0.5, epochChanged: true });
    let parked;
    for (let now = 2000; now <= 7000; now += 1000) parked = ladder.observeHostPressure(now, 30, 10, 6, 3) ?? parked;
    expect(parked).toMatchObject({ parked: true });
  });

  it("tears down after 5 s over the 2 ms host-handler budget", () => {
    const ladder = new DegradeLadder();
    expect(ladder.observeHostCost(0, 3)).toBeNull();
    expect(ladder.observeHostCost(4999, 3)).toBeNull();
    expect(ladder.observeHostCost(5000, 3)?.teardown).toBe(true);
  });

  it("limits re-probes to 60 s and five failures before session teardown", () => {
    const ladder = new DegradeLadder();
    const fail = (start: number, epoch: number) => {
      let transition;
      for (let now = start; now <= start + 20_000; now += 100) {
        transition = ladder.observeLatency(now, 80, 6, epoch) ?? transition;
        if (ladder.isParked || ladder.isTeardown) return now;
      }
      return start + 20_000;
    };
    let now = fail(0, 1);
    expect(ladder.isParked).toBe(true);
    expect(ladder.maybeReprobe(now + 60_000, 6, 1)).toBeNull();
    now += 60_000;
    expect(ladder.maybeReprobe(now, 4, 1)?.reprobe).toBe(true);
    expect(ladder.probeCount).toBe(1);
    for (let probe = 2; probe <= 5; probe += 1) {
      now = fail(now + 16_000, probe);
      now += 60_000;
      expect(ladder.maybeReprobe(now, 4, probe)?.reprobe).toBe(true);
      expect(ladder.probeCount).toBe(probe);
    }
    fail(now + 16_000, 6);
    expect(ladder.isTeardown).toBe(true);
  });
});
