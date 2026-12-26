import { describe, expect, it } from "vitest";
import { createSwipeNav, type SwipeNav, type SwipeWheel } from "../state/swipeNav";

function wheel(timeStamp: number, deltaX: number, deltaY = 0, extra: Partial<SwipeWheel> = {}): SwipeWheel {
  return { deltaX, deltaY, deltaMode: 0, ctrlKey: false, metaKey: false, timeStamp, ...extra };
}

function run(nav: SwipeNav, events: [number, number, number?][], canStep?: (step: 1 | -1) => boolean): number[] {
  return events.map(([time, dx, dy]) => nav.feed(wheel(time, dx, dy ?? 0), canStep).step).filter(Boolean);
}

function flick(start: number, sign: 1 | -1, deltas = [8, 14, 22, 30, 34, 30, 26, 22, 18, 15, 12, 10, 8, 6, 5, 4, 3, 2, 2, 1, 1, 1]) {
  return deltas.map((dx, index): [number, number] => [start + index * 16, sign * dx]);
}

function longTail(start: number, sign: 1 | -1): [number, number][] {
  const events: [number, number][] = [];
  let dx = 40;
  for (let time = 0; time <= 700; time += 16) {
    events.push([start + time, sign * Math.max(1, Math.round(dx))]);
    dx *= 0.93;
  }
  return events;
}

describe("trackpad swipe navigation", () => {
  it("steps once the horizontal travel passes the threshold, in the natural direction", () => {
    const nav = createSwipeNav();
    expect(nav.feed(wheel(0, 20)).step).toBe(0);
    expect(nav.feed(wheel(16, 20)).step).toBe(0);
    const result = nav.feed(wheel(32, 20));
    expect(result).toEqual({ consumed: true, step: 1 });

    const back = createSwipeNav();
    expect(run(back, [[0, -30], [16, -30]])).toEqual([-1]);
  });

  it("consumes the build-up so the page does not scroll with it", () => {
    const nav = createSwipeNav();
    expect(nav.feed(wheel(0, 10))).toEqual({ consumed: true, step: 0 });
  });

  it("normalizes line and page deltas to pixels", () => {
    const nav = createSwipeNav();
    expect(nav.feed(wheel(0, 4, 0, { deltaMode: 1 })).step).toBe(1);
    const page = createSwipeNav();
    expect(page.feed(wheel(0, -1, 0, { deltaMode: 2 })).step).toBe(-1);
  });

  it("ignores pinch and ⌘/Ctrl + wheel zoom", () => {
    const nav = createSwipeNav();
    expect(nav.feed(wheel(0, 200, 0, { ctrlKey: true }))).toEqual({ consumed: false, step: 0 });
    expect(nav.feed(wheel(16, 200, 0, { metaKey: true }))).toEqual({ consumed: false, step: 0 });
  });

  it("ignores vertical scrolling and diagonal noise, and a vertical event resets the build-up", () => {
    const nav = createSwipeNav();
    expect(nav.feed(wheel(0, 0, 80))).toEqual({ consumed: false, step: 0 });
    expect(nav.feed(wheel(16, 60, 50))).toEqual({ consumed: false, step: 0 });
    expect(nav.feed(wheel(32, 40, 0)).step).toBe(0);
    nav.feed(wheel(48, 0, 30));
    expect(nav.feed(wheel(64, 40, 0)).step).toBe(0);
  });

  it("starts over after a pause longer than the gesture gap", () => {
    const nav = createSwipeNav();
    expect(run(nav, [[0, 40], [300, 40]])).toEqual([]);
    expect(run(nav, [[316, 20]])).toEqual([1]);
  });

  it("starts over when the direction reverses strongly", () => {
    const nav = createSwipeNav();
    expect(run(nav, [[0, 50], [16, -30], [32, -20]])).toEqual([]);
    expect(run(nav, [[48, -10]])).toEqual([-1]);
  });

  it("turns one flick with its inertial tail into exactly one step", () => {
    const nav = createSwipeNav();
    expect(run(nav, flick(0, 1))).toEqual([1]);
    const tail = createSwipeNav();
    expect(run(tail, [[0, 60], ...longTail(16, 1)])).toEqual([1]);
  });

  it("swallows the tail while locked", () => {
    const nav = createSwipeNav();
    nav.feed(wheel(0, 60));
    expect(nav.locked(10)).toBe(true);
    expect(nav.feed(wheel(16, 40))).toEqual({ consumed: true, step: 0 });
    expect(nav.feed(wheel(32, 0, 5))).toEqual({ consumed: false, step: 0 });
    expect(nav.feed(wheel(48, 30))).toEqual({ consumed: true, step: 0 });
  });

  it("unlocks after a quiet gap", () => {
    const nav = createSwipeNav();
    expect(run(nav, flick(0, 1))).toEqual([1]);
    const end = 21 * 16;
    expect(nav.locked(end + 100)).toBe(true);
    expect(nav.locked(end + 220)).toBe(false);
    expect(run(nav, flick(end + 230, 1))).toEqual([1]);
  });

  it("takes a new flick once the tail has died down and the cooldown passed", () => {
    const nav = createSwipeNav();
    const events: [number, number][] = [
      [0, 30],
      [16, 30],
      [32, 20],
      [48, 12],
      ...Array.from({ length: 18 }, (_, index): [number, number] => [64 + index * 16, 3]),
    ];
    expect(run(nav, events)).toEqual([1]);
    const now = 64 + 17 * 16;
    expect(now).toBeGreaterThanOrEqual(320);
    expect(run(nav, [[now + 16, 30], [now + 32, 30]])).toEqual([1]);
  });

  it("does not take a strong tail event before the cooldown as a new flick", () => {
    const nav = createSwipeNav();
    expect(run(nav, [[0, 60], [16, 2], [32, 40], [48, 40], [64, 40]])).toEqual([1]);
  });

  it("takes a reversal after the cooldown as a new flick", () => {
    const nav = createSwipeNav();
    const events: [number, number][] = [[0, 60], ...Array.from({ length: 22 }, (_, i): [number, number] => [16 + i * 16, 10])];
    expect(run(nav, events)).toEqual([1]);
    expect(run(nav, [[368, -40], [384, -30]])).toEqual([-1]);
  });

  it("refuses a step past the end but still locks, so the tail cannot leak", () => {
    const nav = createSwipeNav();
    const atEnd = (step: 1 | -1) => step < 0;
    expect(nav.feed(wheel(0, 60), atEnd)).toEqual({ consumed: true, step: 0 });
    expect(nav.feed(wheel(16, 40), atEnd)).toEqual({ consumed: true, step: 0 });
    expect(nav.locked(20)).toBe(true);
  });

  it("forgets everything on reset", () => {
    const nav = createSwipeNav();
    nav.feed(wheel(0, 60));
    nav.reset();
    expect(nav.locked(1)).toBe(false);
    expect(run(nav, [[16, 60]])).toEqual([1]);
  });
});
