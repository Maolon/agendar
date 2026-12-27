import { describe, expect, it } from "vitest";
import type { StudioLayout } from "../api/types";
import { DEFAULT_SALON_LAYOUT, SALON_PROP_KEYS } from "../studio/defaultLayout";
import { buildMask, CELL_BLOCKED, CELL_FREE, CELL_LOW, CELL_SEAT, isFree, mirrorLocalX, reachableFrom, validateLayout } from "../studio/grid";
import { bindProjects, isUnlocked, mirrorFacing, mirrorOriginX, resolveLayout, type LayoutMetrics } from "../studio/layout";
import { drawPart, drawShellImage, hasCodePiece } from "../studio/paint";
import {
  CHAR_H,
  GRID_COLS,
  GRID_ROWS,
  project,
  REF_H,
  REF_W,
  SHELL_W,
  stageTransform,
  TD,
  TH,
  TW,
  unprojectFloor,
  Y_H,
} from "../studio/projection";

const LOW: LayoutMetrics = { seatsNeeded: 1, milestonesDone: 0, activeProjects: 1 };
const ALL: LayoutMetrics = { seatsNeeded: 99, milestonesDone: 99, activeProjects: 99 };

function unlockedAll(layout: StudioLayout): StudioLayout {
  return {
    ...layout,
    placements: layout.placements.map((p) => {
      const { unlock: _unlock, ...rest } = p;
      return rest;
    }),
  };
}

describe("parallel projection", () => {
  it("uses the exact §2 constants", () => {
    expect([REF_W, REF_H, SHELL_W, TW, TD, TH, Y_H]).toEqual([1536, 1024, 2048, 96, 32, 90.5, 384]);
    expect(CHAR_H).toBeCloseTo(204.8, 5);
    expect([GRID_COLS, GRID_ROWS]).toEqual([16, 20]);
    expect(TW / TD).toBe(3);
    expect(GRID_COLS * TW).toBe(REF_W);
    expect(Y_H + GRID_ROWS * TD).toBe(REF_H);
    expect(Math.asin(TD / TW)).toBeCloseTo((19.47 * Math.PI) / 180, 3);
  });

  it("projects world points and round-trips the floor", () => {
    expect(project(0, 0, 0)).toEqual({ x: 0, y: Y_H });
    expect(project(1, 1, 0)).toEqual({ x: 96, y: 416 });
    expect(project(2, 3, 1)).toEqual({ x: 192, y: Y_H + 96 - 90.5 });
    for (const [x, z] of [
      [0, 0],
      [3.25, 7.5],
      [15.9, 19.9],
      [8, 18],
    ] as const) {
      const p = project(x, z);
      const back = unprojectFloor(p.x, p.y);
      expect(back.x).toBeCloseTo(x, 9);
      expect(back.z).toBeCloseTo(z, 9);
    }
    expect(project(5, 0).x).toBe(project(5, 19).x);
  });

  it("contain-fits the 3:2 safe area and bleeds the 2:1 shell sideways", () => {
    const exact = stageTransform(1536, 1024);
    expect(exact).toMatchObject({ s: 1, ox: 0, oy: 0, safeW: 1536, safeH: 1024 });
    const wide = stageTransform(2000, 800);
    expect(wide.s).toBeCloseTo(800 / 1024);
    expect(wide.oy).toBe(0);
    expect(wide.ox).toBeCloseTo((2000 - 1536 * wide.s) / 2);
    expect(wide.viewLeft).toBeLessThan(0);
    expect(wide.viewRight).toBeGreaterThan(REF_W);
    const tall = stageTransform(900, 900);
    expect(tall.s).toBeCloseTo(900 / 1536);
    expect(tall.ox).toBe(0);
    expect(tall.oy).toBeGreaterThan(0);
    expect(tall.oy + tall.safeH).toBeCloseTo(900 - tall.oy);
  });

});

describe("the built-in Starlit Salon layout", () => {
  it("satisfies every rule of theme_layout.rs with all placements unlocked", () => {
    expect(validateLayout(DEFAULT_SALON_LAYOUT)).toEqual([]);
    expect(validateLayout(unlockedAll(DEFAULT_SALON_LAYOUT))).toEqual([]);
  });

  it("has the 4 + 2 workstations, lounge, tea counter, bookshelf, window fixture, trophy and plants", () => {
    const layout = DEFAULT_SALON_LAYOUT;
    expect(layout.grid).toEqual({ cols: 16, rows: 20, spawn: [8, 18] });
    const byId = new Map(layout.placements.map((p) => [p.id, p]));
    for (let order = 0; order < 4; order += 1) {
      const ws = byId.get(`ws_${order}`);
      expect(ws?.binding).toEqual({ kind: "workstation", order });
      expect(ws?.unlock).toBeUndefined();
      expect(ws?.at[1]).toBe(3);
    }
    expect(byId.get("ws_4")?.unlock).toEqual({ seats_needed: 5 });
    expect(byId.get("ws_5")?.unlock).toEqual({ seats_needed: 6 });
    expect(byId.get("trophy")?.unlock).toEqual({ milestones_done: 1 });
    expect(byId.get("plant_2")?.unlock).toEqual({ milestones_done: 3 });
    const ws = layout.furniture.workstation!;
    expect(ws.cells).toEqual(["XXX", "#S#"]);
    expect(ws.parts?.map((p) => [p.prop, p.sort_z])).toEqual([
      ["desk", 1],
      ["chair_seat", 1.2],
      ["chair_back", 1.9],
    ]);
    expect(ws.slots?.[0]).toMatchObject({ kind: "sit", at: [1, 1], facing: "up", pose: "sit_work", fallback: "seat_sink", approach: [1, 2], seat_z: 1.5, seat_drop: 0.08 });
    expect(layout.furniture.sofa?.slots?.every((s) => s.pose === "sit_front" && s.fallback === "stand")).toBe(true);
    expect(layout.furniture.tea_counter?.slots?.map((s) => [s.pose, s.dwell])).toEqual([
      ["tea_sip", [15, 25]],
      ["tea_sip", [15, 25]],
    ]);
    expect(layout.furniture.stargaze_window).toMatchObject({ mount: "fixture", cells: [] });
    expect(new Set(layout.placements.map((p) => p.id)).size).toBe(layout.placements.length);
  });

  it("draws a code piece for every prop key it uses", () => {
    const used = new Set(Object.values(DEFAULT_SALON_LAYOUT.furniture).flatMap((f) => (f.parts ?? []).map((p) => p.prop)));
    for (const key of used) expect(SALON_PROP_KEYS).toContain(key);
    for (const key of SALON_PROP_KEYS) expect(hasCodePiece(key)).toBe(true);
  });

  it("keeps every approach 4-way reachable from spawn with everything unlocked", () => {
    const all = resolveLayout(DEFAULT_SALON_LAYOUT, ALL, []);
    const reach = reachableFrom(all.grid, all.spawn);
    for (const slot of all.slots) {
      expect(reach[slot.approach.z * all.cols + slot.approach.x], slot.key).toBe(1);
      if (slot.kind === "sit") expect(all.grid.mask[slot.at.z * all.cols + slot.at.x], slot.key).toBe(CELL_SEAT);
      else expect(isFree(all.grid, slot.at.x, slot.at.z), slot.key).toBe(true);
    }
  });
});

describe("layout validation mirror", () => {
  const layout = (): StudioLayout => structuredClone(DEFAULT_SALON_LAYOUT);

  it("reports an overlap even when the overlapping placement is locked", () => {
    const bad = layout();
    bad.placements.push({ id: "ws_overlap", type: "workstation", at: [1, 3], binding: { kind: "workstation", order: 6 }, unlock: { seats_needed: 9 } });
    expect(validateLayout(bad).some((e) => e.includes('overlaps with "ws_0"'))).toBe(true);
  });

  it("reports a walled-off approach, a sit slot off its S cell and a missing primary work slot", () => {
    const walled: StudioLayout = {
      version: 1,
      grid: { cols: 8, rows: 8, spawn: [6, 6] },
      furniture: {
        workstation: DEFAULT_SALON_LAYOUT.furniture.workstation!,
        wall: { mount: "floor", cells: ["XXXXX"] },
      },
      placements: [
        { id: "ws_0", type: "workstation", at: [0, 0], binding: { kind: "workstation", order: 0 } },
        { id: "w1", type: "wall", at: [0, 3] },
        { id: "w2", type: "wall", at: [3, 2] },
      ],
    };
    const errors = validateLayout(walled);
    expect(errors.some((e) => e.includes("not reachable from spawn"))).toBe(true);

    const sit = layout();
    sit.furniture.workstation = structuredClone(sit.furniture.workstation!);
    sit.furniture.workstation.slots![0]!.at = [0, 0];
    sit.placements = sit.placements.map((p) => (p.binding?.kind === "workstation" ? { ...p, binding: { kind: "workstation", order: p.binding.order + 10 } } : p));
    const sitErrors = validateLayout(sit);
    expect(sitErrors.some((e) => e.includes("must land on an 'S' cell"))).toBe(true);
    expect(sitErrors.some((e) => e.includes("order 0..=3"))).toBe(true);
  });
});

describe("unlocks, mirroring and the blocked mask", () => {
  it("unlocks a placement on exactly one metric", () => {
    expect(isUnlocked(undefined, LOW)).toBe(true);
    expect(isUnlocked({ seats_needed: 5 }, { ...LOW, seatsNeeded: 4 })).toBe(false);
    expect(isUnlocked({ seats_needed: 5 }, { ...LOW, seatsNeeded: 5 })).toBe(true);
    expect(isUnlocked({ milestones_done: 1 }, LOW)).toBe(false);
    expect(isUnlocked({ milestones_done: 1 }, { ...LOW, milestonesDone: 1 })).toBe(true);
    expect(isUnlocked({ active_projects: 3 }, { ...LOW, activeProjects: 2 })).toBe(false);
  });

  it("hides locked placements and blocks no tiles for them", () => {
    const low = resolveLayout(DEFAULT_SALON_LAYOUT, LOW, ["alpha"]);
    const ids = low.placements.map((p) => p.id);
    expect(ids).not.toContain("ws_4");
    expect(ids).not.toContain("ws_5");
    expect(ids).not.toContain("trophy");
    expect(ids).not.toContain("plant_2");
    expect(low.grid.mask[16 * 16 + 3]).toBe(CELL_FREE);
    const all = resolveLayout(DEFAULT_SALON_LAYOUT, ALL, []);
    expect(all.placements.map((p) => p.id)).toEqual(expect.arrayContaining(["ws_4", "ws_5", "trophy", "plant_2"]));
    expect(all.grid.mask[16 * 16 + 3]).toBe(CELL_BLOCKED);
    expect(all.unlockedKey).not.toBe(low.unlockedKey);
    expect(all.hash).toBe(low.hash);
  });

  it("marks X, # and S cells; wall and fixture mounts block nothing", () => {
    const grid = buildMask(16, 20, DEFAULT_SALON_LAYOUT.furniture, [
      { type: "workstation", at: [1, 3] },
      { type: "stargaze_window", at: [12, 0] },
      { type: "rug", at: [0, 10] },
    ]);
    expect([...grid.mask.slice(3 * 16 + 1, 3 * 16 + 4)]).toEqual([CELL_BLOCKED, CELL_BLOCKED, CELL_BLOCKED]);
    expect([...grid.mask.slice(4 * 16 + 1, 4 * 16 + 4)]).toEqual([CELL_LOW, CELL_SEAT, CELL_LOW]);
    expect(grid.mask.reduce((n, v) => n + (v ? 1 : 0), 0)).toBe(6);
  });

  it("mirrors cells, part origins, slots and facings exactly like Rust", () => {
    expect(mirrorLocalX(0, 3, true)).toBe(2);
    expect(mirrorLocalX(2, 3, true)).toBe(0);
    expect(mirrorLocalX(1, 3, false)).toBe(1);
    expect(mirrorLocalX(0, 0, true)).toBe(0);
    expect(mirrorOriginX(0.5, 4, true)).toBe(3.5);
    expect(mirrorFacing("left", true)).toBe("right");
    expect(mirrorFacing("up", true)).toBe("up");
    const layout: StudioLayout = {
      ...DEFAULT_SALON_LAYOUT,
      furniture: {
        ...DEFAULT_SALON_LAYOUT.furniture,
        nook: {
          mount: "floor",
          cells: ["XS."],
          parts: [{ prop: "stool", origin: [0.5, 1], sort_z: 1 }],
          slots: [{ id: "perch", kind: "sit", at: [1, 0], facing: "left", pose: "sit_front", actions: ["idle"], approach: [2, 0] }],
        },
      },
      placements: [...DEFAULT_SALON_LAYOUT.placements, { id: "nook", type: "nook", at: [4, 7], mirror: true }],
    };
    expect(validateLayout(layout)).toEqual([]);
    const resolved = resolveLayout(layout, LOW, []);
    const nook = resolved.placements.find((p) => p.id === "nook")!;
    expect(nook.slots[0]).toMatchObject({ at: { x: 5, z: 7 }, approach: { x: 4, z: 7 }, facing: "right" });
    expect(nook.parts[0]).toMatchObject({ x: 4 + 2.5, z: 8, mirror: true });
    expect(resolved.grid.mask[7 * 16 + 6]).toBe(CELL_BLOCKED);
    expect(resolved.grid.mask[7 * 16 + 5]).toBe(CELL_SEAT);
    expect(resolved.grid.mask[7 * 16 + 4]).toBe(CELL_FREE);
  });

  it("binds workstation orders to ranked projects, pins first", () => {
    const placements = [
      { id: "a", type: "workstation", at: [0, 0] as [number, number], binding: { kind: "workstation" as const, order: 0 } },
      { id: "b", type: "workstation", at: [0, 0] as [number, number], binding: { kind: "workstation" as const, order: 1 } },
      { id: "pin", type: "workstation", at: [0, 0] as [number, number], binding: { kind: "project" as const, slug: "zeta" } },
    ];
    const bound = bindProjects(placements, ["alpha", "zeta", "beta"]);
    expect(bound.get("pin")).toBe("zeta");
    expect(bound.get("a")).toBe("alpha");
    expect(bound.get("b")).toBe("beta");
    const resolved = resolveLayout(DEFAULT_SALON_LAYOUT, LOW, ["alpha", "beta"]);
    expect(resolved.workstationOf.get("alpha")?.id).toBe("ws_0");
    expect(resolved.workstationOf.get("beta")?.id).toBe("ws_1");
  });

  it("preserves painted desk monitor art when off, overlays live glow when active, and glows pack star_lamp at night", () => {
    const resolved = resolveLayout(DEFAULT_SALON_LAYOUT, ALL, ["alpha"]);
    const desk = resolved.parts.find((p) => p.prop === "desk")!;
    const lamp = resolved.parts.find((p) => p.prop === "star_lamp")!;
    const makeCtx = () => {
      const fills: string[] = [];
      let draws = 0;
      const ctxObj = {
        fillStyle: "",
        imageSmoothingEnabled: true,
        save() {},
        restore() {},
        translate() {},
        scale() {},
        beginPath() {},
        arc() {},
        fill() {},
        fillRect() {
          fills.push(String(ctxObj.fillStyle));
        },
        drawImage() {
          draws += 1;
        },
        createRadialGradient() {
          return { addColorStop() {} };
        },
      };
      return { ctx: ctxObj as unknown as CanvasRenderingContext2D, fills, getDraws: () => draws };
    };
    const fakeImg = {} as HTMLImageElement;
    const prop = { image: "data:image/webp;base64,AA", w: 0.17, h: 0.16, foot_y: 0.99, layer: "sorted" as const };

    const offRun = makeCtx();
    drawPart(offRun.ctx, desk, { lighting: "day", timeMs: 0, still: true, screen: "off" }, { img: fakeImg, prop });
    expect(offRun.getDraws()).toBe(1);
    expect(offRun.fills).toHaveLength(0);

    const workRun = makeCtx();
    drawPart(workRun.ctx, desk, { lighting: "day", timeMs: 500, still: false, screen: "working" }, { img: fakeImg, prop });
    expect(workRun.getDraws()).toBe(1);
    expect(workRun.fills.length).toBeGreaterThan(0);

    const lampNight = makeCtx();
    drawPart(lampNight.ctx, lamp, { lighting: "night", timeMs: 0, still: true }, { img: fakeImg, prop });
    expect(lampNight.getDraws()).toBe(1);
    expect(lampNight.fills.length).toBeGreaterThan(0);
  });

  it("mirror-tiles the room shell's outer wing bands on ultrawide viewports instead of flat side bars", () => {
    let drawCalls = 0;
    let flips = 0;
    const ctxObj = {
      fillStyle: "",
      imageSmoothingEnabled: true,
      save() {},
      restore() {},
      translate() {},
      scale(x: number) {
        if (x < 0) flips += 1;
      },
      fillRect() {},
      drawImage() {
        drawCalls += 1;
      },
      createLinearGradient() {
        return { addColorStop() {} };
      },
    };
    const fakeRoom = { naturalWidth: 2048, naturalHeight: 1024 } as unknown as HTMLImageElement;
    drawShellImage(ctxObj as unknown as CanvasRenderingContext2D, fakeRoom, { left: -700, right: 2236 }, "night");
    expect(drawCalls).toBeGreaterThanOrEqual(5);
    expect(flips).toBeGreaterThanOrEqual(2);
  });
});
