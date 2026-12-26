import { describe, expect, it } from "vitest";
import { DEFAULT_SALON_LAYOUT } from "../studio/defaultLayout";
import { CELL_BLOCKED, isFree, type Grid } from "../studio/grid";
import { resolveLayout } from "../studio/layout";
import { findPath, isFourConnected, nearestReachable, planRoute } from "../studio/path";

function gridOf(rows: string[]): Grid {
  const cols = rows[0]!.length;
  const mask = new Uint8Array(cols * rows.length);
  rows.forEach((row, z) => {
    for (let x = 0; x < cols; x += 1) if (row[x] === "X") mask[z * cols + x] = CELL_BLOCKED;
  });
  return { cols, rows: rows.length, mask };
}

function prng(seed: number) {
  let s = seed >>> 0;
  return () => {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    return s / 2 ** 32;
  };
}

function turns(from: { x: number; z: number }, path: readonly { x: number; z: number }[]): number {
  let count = 0;
  let prev = from;
  let dir: string | null = null;
  for (const t of path) {
    const d = `${t.x - prev.x},${t.z - prev.z}`;
    if (dir !== null && d !== dir) count += 1;
    dir = d;
    prev = t;
  }
  return count;
}

describe("4-way A*", () => {
  it("walks straight when nothing is in the way, and returns [] for the start", () => {
    const grid = gridOf(["......", "......", "......"]);
    expect(findPath(grid, { x: 0, z: 1 }, { x: 5, z: 1 })).toEqual([1, 2, 3, 4, 5].map((x) => ({ x, z: 1 })));
    expect(findPath(grid, { x: 2, z: 2 }, { x: 2, z: 2 })).toEqual([]);
  });

  it("prefers one clean L-shape over a staircase (turn penalty)", () => {
    const grid = gridOf(Array.from({ length: 6 }, () => "......"));
    const path = findPath(grid, { x: 0, z: 0 }, { x: 4, z: 4 })!;
    expect(path).toHaveLength(8);
    expect(turns({ x: 0, z: 0 }, path)).toBe(1);
  });

  it("routes around furniture, and is null when the goal is blocked or walled off", () => {
    const grid = gridOf([
      "......",
      ".XXXX.",
      "......",
      "XXX.XX",
      ".X....",
    ]);
    const path = findPath(grid, { x: 2, z: 0 }, { x: 2, z: 2 })!;
    expect(isFourConnected({ x: 2, z: 0 }, path)).toBe(true);
    for (const t of path) expect(isFree(grid, t.x, t.z)).toBe(true);
    expect(path.length).toBe(6);
    expect(findPath(grid, { x: 0, z: 0 }, { x: 1, z: 1 })).toBeNull();
    expect(findPath(grid, { x: 0, z: 0 }, { x: 0, z: 4 })).toBeNull();
  });

  it("is deterministic and breaks ties N, E, S, W", () => {
    const grid = gridOf(["...", "...", "..."]);
    const a = findPath(grid, { x: 0, z: 0 }, { x: 2, z: 2 });
    const b = findPath(grid, { x: 0, z: 0 }, { x: 2, z: 2 });
    expect(a).toEqual(b);
    expect(a?.[0]).toEqual({ x: 1, z: 0 });
  });

  it("falls back to the nearest reachable free tile when the goal is cut off", () => {
    const grid = gridOf([
      ".....",
      ".....",
      "XXXXX",
      ".....",
    ]);
    expect(nearestReachable(grid, { x: 0, z: 0 }, { x: 3, z: 3 })).toEqual({ x: 3, z: 1 });
    const route = planRoute(grid, { x: 0, z: 0 }, { x: 3, z: 3 });
    expect(route.reached).toBe(false);
    expect(route.path[route.path.length - 1]).toEqual({ x: 3, z: 1 });
  });

  it("treats avoided (held) tiles as blocked", () => {
    const grid = gridOf(["...", "...", "..."]);
    const avoid = new Set([1]);
    const path = findPath(grid, { x: 0, z: 0 }, { x: 2, z: 0 }, { avoid })!;
    expect(path.some((t) => t.x === 1 && t.z === 0)).toBe(false);
    expect(path[path.length - 1]).toEqual({ x: 2, z: 0 });
  });

  it("property: random rooms give 4-connected paths that never touch a blocked cell", () => {
    const rand = prng(20261128);
    for (let trial = 0; trial < 200; trial += 1) {
      const cols = 8 + Math.floor(rand() * 9);
      const rows = 8 + Math.floor(rand() * 9);
      const mask = new Uint8Array(cols * rows);
      for (let i = 0; i < mask.length; i += 1) if (rand() < 0.28) mask[i] = CELL_BLOCKED;
      const grid: Grid = { cols, rows, mask };
      const from = { x: Math.floor(rand() * cols), z: Math.floor(rand() * rows) };
      const to = { x: Math.floor(rand() * cols), z: Math.floor(rand() * rows) };
      mask[from.z * cols + from.x] = 0;
      mask[to.z * cols + to.x] = 0;
      const path = findPath(grid, from, to);
      if (!path) continue;
      expect(isFourConnected(from, path)).toBe(true);
      for (const t of path) expect(isFree(grid, t.x, t.z)).toBe(true);
      expect(path.length).toBeGreaterThanOrEqual(Math.abs(from.x - to.x) + Math.abs(from.z - to.z));
      expect(path[path.length - 1] ?? from).toEqual(to);
      expect(findPath(grid, from, to)).toEqual(path);
    }
  });

  it("reaches every Starlit Salon approach from spawn with everything unlocked", () => {
    const layout = resolveLayout(DEFAULT_SALON_LAYOUT, { seatsNeeded: 9, milestonesDone: 9, activeProjects: 9 }, []);
    for (const slot of layout.slots) {
      const path = findPath(layout.grid, layout.spawn, slot.approach);
      expect(path, slot.key).not.toBeNull();
      expect(isFourConnected(layout.spawn, path!)).toBe(true);
    }
  });
});
