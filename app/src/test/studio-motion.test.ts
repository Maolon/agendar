import { describe, expect, it } from "vitest";
import {
  actorPose,
  alertCol,
  BLINK_MS,
  blinkClosed,
  breathing,
  browseCol,
  hashString,
  JUMP_MS,
  JUMP_PEAK,
  jumpMotion,
  microPose,
  microSway,
  stepBounce,
  STEP_LIFT,
  teaSipCol,
  typingCol,
  waitingWaveActive,
  walkFrame,
  waveCol,
  type MotionInput,
} from "../studio/motion";
import { CHAR_H } from "../studio/projection";
import { resolveSpriteSheetLayout } from "../studio/sprites";

const SEED = hashString("actor-1");
const v1 = resolveSpriteSheetLayout({ naturalWidth: 768, naturalHeight: 1248 })!;
const v2 = resolveSpriteSheetLayout({ naturalWidth: 1536, naturalHeight: 2496 })!;

function input(overrides: Partial<MotionInput> = {}): MotionInput {
  return { seed: SEED, clip: "idle", clipMs: 0, timeMs: 0, walked: 0, seated: false, ...overrides };
}

describe("calm micro-motion", () => {
  it("holds the idle frame (no cycling) except for 130 ms blinks every 4–6 s", () => {
    let closedMs = 0;
    let blinks = 0;
    let wasClosed = false;
    const cols = new Set<number>();
    for (let t = 0; t < 60_000; t += 10) {
      const pose = actorPose(v1.rig, input({ timeMs: t, clipMs: t }), false);
      cols.add(pose.cell.col);
      const closed = blinkClosed(SEED, t);
      if (closed) closedMs += 10;
      if (closed && !wasClosed) blinks += 1;
      wasClosed = closed;
      expect(pose.cell.col).toBe(closed ? 2 : 0);
    }
    expect([...cols].sort()).toEqual([0, 2]);
    expect(blinks).toBeGreaterThanOrEqual(10);
    expect(blinks).toBeLessThanOrEqual(19);
    expect(closedMs / blinks).toBeLessThanOrEqual(BLINK_MS + 10);
  });

  it("double-blinks on about 12 % of periods across actors", () => {
    let doubles = 0;
    let periods = 0;
    for (let a = 0; a < 200; a += 1) {
      const seed = hashString(`a${a}`);
      let run = 0;
      let state = false;
      let inPeriod = 0;
      for (let t = 0; t < 20_000; t += 10) {
        const closed = blinkClosed(seed, t);
        if (closed && !state) {
          inPeriod += 1;
          run = t;
        }
        if (!closed && t - run > 600 && inPeriod > 0) {
          periods += 1;
          if (inPeriod > 1) doubles += 1;
          inPeriod = 0;
        }
        state = closed;
      }
    }
    expect(doubles / periods).toBeGreaterThan(0.06);
    expect(doubles / periods).toBeLessThan(0.2);
  });

  it("breathes at the feet within ±1.2 % (×0.6 seated) and sways at most 0.5°", () => {
    let maxY = 0;
    let maxSeated = 0;
    let maxSway = 0;
    for (let t = 0; t < 10_000; t += 7) {
      const b = breathing(SEED, t, false);
      maxY = Math.max(maxY, Math.abs(b.scaleY - 1));
      expect(Math.abs(b.scaleX - 1)).toBeLessThanOrEqual(0.006 + 1e-9);
      maxSeated = Math.max(maxSeated, Math.abs(breathing(SEED, t, true).scaleY - 1));
      maxSway = Math.max(maxSway, Math.abs(microSway(SEED, t)));
    }
    expect(maxY).toBeCloseTo(0.012, 3);
    expect(maxSeated).toBeCloseTo(0.012 * 0.6, 3);
    expect(maxSway).toBeLessThanOrEqual((0.5 * Math.PI) / 180 + 1e-9);
    expect(maxSway).toBeGreaterThan((0.45 * Math.PI) / 180);
  });

  it("drives walk frames by distance (one cycle per 1.2 tiles) with a parabolic step bounce", () => {
    expect([0, 0.29, 0.3, 0.6, 0.9, 1.2].map((d) => walkFrame(d, 4))).toEqual([0, 0, 1, 2, 3, 0]);
    expect(walkFrame(0.15, 8)).toBe(1);
    expect(stepBounce(0)).toBe(0);
    expect(stepBounce(0.3)).toBeCloseTo(STEP_LIFT);
    expect(STEP_LIFT).toBeCloseTo(0.012 * CHAR_H);
    expect(stepBounce(0.6)).toBeCloseTo(0);
    const up = actorPose(v1.rig, input({ clip: "walk_up", walked: 0.3 }), false);
    expect(up.cell).toEqual({ row: 3, col: 0, mirror: false });
    expect(up.lift).toBeCloseTo(STEP_LIFT);
    const side = actorPose(v1.rig, input({ clip: "walk_left", walked: 0.65 }), false);
    expect(side.cell).toEqual({ row: 2, col: 2, mirror: false });
    expect(actorPose(v2.rig, input({ clip: "walk_down", walked: 0.15 }), false).cell).toEqual({ row: 1, col: 1, mirror: false });
  });

  it("types in 170 ms ping-pong bursts of 2.2–4.2 s with 0.9–2.0 s pauses on col 0", () => {
    const rests: { from: number; to: number }[] = [];
    let from: number | null = null;
    for (let t = 0; t < 60_000; t += 10) {
      if (typingCol(SEED, t, 4) === 0) from ??= t;
      else if (from !== null) {
        if (t - from > 400) rests.push({ from, to: t });
        from = null;
      }
    }
    expect(rests.length).toBeGreaterThan(5);
    rests.forEach(({ from: start, to }, index) => {
      expect(to - start).toBeGreaterThanOrEqual(900);
      expect(to - start).toBeLessThanOrEqual(2010 + 2 * 170);
      const next = rests[index + 1];
      if (next) {
        expect(next.from - to).toBeGreaterThanOrEqual(2200 - 2 * 170);
        expect(next.from - to).toBeLessThanOrEqual(4210);
      }
    });
    expect([0, 170, 340, 510, 680, 850, 1020].map((t) => typingCol(SEED, t, 4))).toEqual([0, 1, 2, 3, 2, 1, 0]);
  });

  it("sips tea 1600 / 400 / 1400 (hold) / 400 / 900 ms, then idles until the next sip 14–26 s later", () => {
    const at = (t: number) => teaSipCol(SEED, t);
    expect([0, 1599, 1600, 1999, 2000, 3399, 3400, 3799, 3800, 4699].map(at)).toEqual([0, 0, 1, 1, 2, 2, 1, 1, 3, 3]);
    expect(at(4700)).toBeNull();
    expect(at(13_000)).toBeNull();
    let next = -1;
    for (let t = 4700; t < 30_000; t += 10) {
      if (at(t) !== null) {
        next = t;
        break;
      }
    }
    expect(next).toBeGreaterThanOrEqual(14_000);
    expect(next).toBeLessThanOrEqual(26_010);
    expect(actorPose(v1.rig, input({ clip: "tea_sip", clipMs: 2500 }), false).cell).toEqual({ row: 5, col: 2, mirror: false });
  });

  it("alerts with a 0,1,0,1 wave at 260 ms, holds col 2 for 1.2 s, then idles; poke waves last 1.3 s", () => {
    expect([0, 260, 520, 780, 1040, 2239].map((t) => alertCol(SEED, t))).toEqual([0, 1, 0, 1, 2, 2]);
    expect(alertCol(SEED, 2240)).toBeNull();
    expect(waveCol(0)).toBe(0);
    expect(waveCol(1100)).toBe(2);
  });

  it("jumps: squash, parabola to 0.10·CHAR_H, land squash, settle", () => {
    expect(jumpMotion(60)).toEqual({ scaleY: 0.94, lift: 0 });
    expect(jumpMotion(120 + 210).lift).toBeCloseTo(JUMP_PEAK);
    expect(JUMP_PEAK).toBeCloseTo(0.1 * CHAR_H);
    expect(jumpMotion(600).scaleY).toBe(0.94);
    expect(jumpMotion(JUMP_MS)).toEqual({ scaleY: 1, lift: 0 });
    const pose = actorPose(v1.rig, input({ clip: "jump", clipMs: 330 }), false);
    expect(pose.cell).toEqual({ row: 4, col: 3, mirror: false });
    expect(pose.lift).toBeCloseTo(JUMP_PEAK);
  });

  it("draws one still neutral frame with no breathing when motion is off", () => {
    for (const clip of ["idle", "sit_work", "tea_sip", "walk_left"] as const) {
      const pose = actorPose(v1.rig, input({ clip, timeMs: 1234, clipMs: 1234, walked: 0.7 }), true);
      expect(pose).toMatchObject({ scaleX: 1, scaleY: 1, rotate: 0, lift: 0 });
      expect(pose.cell.col).toBe(clip === "walk_left" ? 1 : 0);
    }
    expect(microPose(input({ timeMs: 900 }), true)).toEqual({ scaleX: 1, scaleY: 1, rotate: 0, lift: 0 });
  });

  it("keeps a front seat on v1 sheets standing (no native sit_front row)", () => {
    expect(v1.rig.sitFront).toBeNull();
    expect(actorPose(v1.rig, input({ clip: "sit_front" }), false).cell.row).toBe(0);
    expect(v2.rig.sitFront).toEqual({ row: 6, frames: 6 });
    expect(actorPose(v2.rig, input({ clip: "sit_front" }), false).cell.row).toBe(6);
  });

  it("animates shelf browsing calmly and fires periodic attention waves while waiting in lounge furniture", () => {
    const cols = new Set<number>();
    for (let t = 0; t < 5000; t += 120) cols.add(browseCol(SEED, t, 4));
    expect(cols.has(0)).toBe(true);
    expect(cols.has(1)).toBe(true);
    expect(cols.has(2)).toBe(true);
    expect(waitingWaveActive(SEED, 0)).toBe(false);
    let waveTicks = 0;
    for (let t = 0; t < 15_000; t += 200) {
      if (waitingWaveActive(SEED, t)) waveTicks += 1;
    }
    expect(waveTicks).toBeGreaterThanOrEqual(8);
    expect(waveTicks).toBeLessThan(30);
  });

  it("commits to reading an open book for 5.8–9.2 s with page-turns and picks multiple books across a shelf visit", () => {
    let curRun = 0;
    let longestReadMs = 0;
    let reachTransitions = 0;
    let prev = -1;
    const readCols = new Set<number>();
    for (let t = 0; t < 28_000; t += 100) {
      const col = browseCol(SEED, t, 4);
      if (col >= 2) {
        curRun += 100;
        longestReadMs = Math.max(longestReadMs, curRun);
        readCols.add(col);
      } else {
        curRun = 0;
      }
      if (col === 1 && prev === 0) reachTransitions += 1;
      prev = col;
    }
    expect(longestReadMs).toBeGreaterThanOrEqual(5800);
    expect(readCols.has(2)).toBe(true);
    expect(readCols.has(3)).toBe(true);
    expect(reachTransitions).toBeGreaterThanOrEqual(2);
  });

  it("supports smooth in-betweened v2 rows (8f walk idle passing col 2, 7f typing/tea, 5f alert/wave)", () => {
    const smoothV2 = resolveSpriteSheetLayout(null, {
      format: "studio-chibi-v2",
      cols: 8,
      rows: 12,
      cell_w: 192,
      cell_h: 208,
      frames: [4, 8, 8, 8, 8, 7, 4, 7, 4, 1, 5, 1],
    })!;
    expect(actorPose(smoothV2.rig, input({ clip: "idle_back" }), false).cell).toEqual({ row: 2, col: 2, mirror: false });
    expect(actorPose(smoothV2.rig, input({ clip: "idle_back" }), true).cell).toEqual({ row: 2, col: 2, mirror: false });
    expect(actorPose(smoothV2.rig, input({ clip: "idle_left" }), false).cell).toEqual({ row: 4, col: 2, mirror: false });
    expect(actorPose(smoothV2.rig, input({ clip: "idle_left" }), true).cell).toEqual({ row: 4, col: 2, mirror: false });
    expect(actorPose(smoothV2.rig, input({ clip: "idle_right" }), false).cell).toEqual({ row: 3, col: 2, mirror: false });
    expect(actorPose(smoothV2.rig, input({ clip: "idle_right" }), true).cell).toEqual({ row: 3, col: 2, mirror: false });
    expect(actorPose(v1.rig, input({ clip: "idle_left" }), false).cell).toEqual({ row: 2, col: 1, mirror: false });
    expect(actorPose(smoothV2.rig, input({ clip: "sit_back" }), false).cell).toEqual({ row: 5, col: 0, mirror: false });
    expect(actorPose(smoothV2.rig, input({ clip: "sit_right" }), false).cell).toEqual({ row: 3, col: 2, mirror: false });
    expect(actorPose(smoothV2.rig, input({ clip: "sit_left" }), false).cell).toEqual({ row: 4, col: 2, mirror: false });
    const sideSitV2 = resolveSpriteSheetLayout(null, {
      format: "studio-chibi-v2",
      cols: 8,
      rows: 12,
      cell_w: 192,
      cell_h: 208,
      frames: [8, 8, 8, 4, 4, 7, 8, 7, 4, 1, 5, 1],
    })!;
    expect(actorPose(sideSitV2.rig, input({ clip: "sit_right" }), true).cell).toEqual({ row: 6, col: 4, mirror: false });
    expect(actorPose(sideSitV2.rig, input({ clip: "sit_left" }), true).cell).toEqual({ row: 6, col: 6, mirror: false });
    expect(actorPose(sideSitV2.rig, input({ clip: "idle_right" }), true).cell).toEqual({ row: 0, col: 4, mirror: false });
    expect(actorPose(sideSitV2.rig, input({ clip: "idle_left" }), true).cell).toEqual({ row: 0, col: 6, mirror: false });
    const sideRightCols = new Set<number>();
    const sideLeftCols = new Set<number>();
    for (let t = 0; t < 7000; t += 40) {
      sideRightCols.add(actorPose(sideSitV2.rig, input({ clip: "idle_right", timeMs: t }), false).cell.col);
      sideLeftCols.add(actorPose(sideSitV2.rig, input({ clip: "idle_left", timeMs: t }), false).cell.col);
    }
    expect([...sideRightCols].sort()).toEqual([4, 5]);
    expect([...sideLeftCols].sort()).toEqual([6, 7]);
    expect([0, 85, 170, 255, 340, 425, 510, 595, 1020].map((t) => typingCol(SEED, t, 7))).toEqual([0, 1, 2, 3, 4, 5, 6, 5, 0]);
    expect([0, 1450, 1600, 1850, 2000, 3400, 3550, 3800, 3950].map((t) => teaSipCol(SEED, t, 7))).toEqual([0, 1, 2, 3, 4, 3, 2, 5, 6]);
    expect(teaSipCol(SEED, 4700, 7)).toBeNull();
    expect(actorPose(smoothV2.rig, input({ clip: "tea_sip", clipMs: 2500 }), false).cell).toEqual({ row: 7, col: 4, mirror: false });
    expect([0, 130, 260, 390, 520, 650, 780, 910, 1040, 2239].map((t) => alertCol(SEED, t, 5))).toEqual([0, 1, 2, 1, 0, 1, 2, 3, 4, 4]);
    expect(alertCol(SEED, 2240, 5)).toBeNull();
    expect(waveCol(130, 5)).toBe(1);
    expect(waveCol(1100, 5)).toBe(4);
    expect(actorPose(smoothV2.rig, input({ clip: "alert", clipMs: 1200 }), false).cell).toEqual({ row: 10, col: 4, mirror: false });
    expect(actorPose(smoothV2.rig, input({ clip: "wave", clipMs: 1200 }), true).cell).toEqual({ row: 10, col: 4, mirror: false });
  });
});
