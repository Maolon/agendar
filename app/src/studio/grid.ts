import type { FurnitureDef, StudioLayout } from "../api/types";

export const CELL_FREE = 0;
export const CELL_BLOCKED = 1;
export const CELL_LOW = 2;
export const CELL_SEAT = 3;

export interface Tile {
  x: number;
  z: number;
}

export interface Grid {
  cols: number;
  rows: number;
  mask: Uint8Array;
}

export function footprintWidth(def: FurnitureDef): number {
  return def.cells[0]?.length ?? 0;
}

export function footprintDepth(def: FurnitureDef): number {
  return def.cells.length;
}

export function mirrorLocalX(lx: number, width: number, mirror: boolean): number {
  return mirror && width > 0 ? width - 1 - lx : lx;
}

export function cellCode(ch: string): number {
  switch (ch) {
    case "X":
      return CELL_BLOCKED;
    case "#":
      return CELL_LOW;
    case "S":
      return CELL_SEAT;
    default:
      return CELL_FREE;
  }
}

export function inGrid(grid: Pick<Grid, "cols" | "rows">, x: number, z: number): boolean {
  return Number.isInteger(x) && Number.isInteger(z) && x >= 0 && z >= 0 && x < grid.cols && z < grid.rows;
}

export function indexOf(grid: Pick<Grid, "cols">, x: number, z: number): number {
  return z * grid.cols + x;
}

export function isFree(grid: Grid, x: number, z: number): boolean {
  return inGrid(grid, x, z) && grid.mask[indexOf(grid, x, z)] === CELL_FREE;
}

export interface MaskPlacement {
  type: string;
  at: [number, number];
  mirror?: boolean | undefined;
}

export function buildMask(
  cols: number,
  rows: number,
  furniture: Record<string, FurnitureDef>,
  placements: readonly MaskPlacement[],
): Grid {
  const grid: Grid = { cols, rows, mask: new Uint8Array(cols * rows) };
  for (const placement of placements) {
    const def = furniture[placement.type];
    if (!def || def.mount !== "floor") continue;
    const width = footprintWidth(def);
    def.cells.forEach((row, cz) => {
      for (let cx = 0; cx < row.length; cx += 1) {
        const code = cellCode(row[cx] ?? ".");
        if (code === CELL_FREE) continue;
        const x = placement.at[0] + mirrorLocalX(cx, width, placement.mirror === true);
        const z = placement.at[1] + cz;
        if (inGrid(grid, x, z)) grid.mask[indexOf(grid, x, z)] = code;
      }
    });
  }
  return grid;
}

export function reachableFrom(grid: Grid, from: Tile, blocked?: ReadonlySet<number>): Uint8Array {
  const seen = new Uint8Array(grid.cols * grid.rows);
  if (!inGrid(grid, from.x, from.z)) return seen;
  const queue: number[] = [indexOf(grid, from.x, from.z)];
  seen[queue[0] as number] = 1;
  for (let head = 0; head < queue.length; head += 1) {
    const at = queue[head] as number;
    const x = at % grid.cols;
    const z = Math.floor(at / grid.cols);
    for (const [nx, nz] of [
      [x, z - 1],
      [x + 1, z],
      [x, z + 1],
      [x - 1, z],
    ] as const) {
      if (!isFree(grid, nx, nz)) continue;
      const n = indexOf(grid, nx, nz);
      if (seen[n] || blocked?.has(n)) continue;
      seen[n] = 1;
      queue.push(n);
    }
  }
  return seen;
}

export function validateLayout(layout: StudioLayout): string[] {
  const errors: string[] = [];
  const { cols, rows, spawn } = layout.grid;
  if (!Number.isInteger(cols) || !Number.isInteger(rows) || cols < 8 || cols > 32 || rows < 8 || rows > 32) {
    errors.push("grid.cols and grid.rows must be within 8..=32.");
    return errors;
  }
  const total = cols * rows;
  const owner: (number | undefined)[] = Array.from({ length: total }, () => undefined);
  const kind: string[] = Array.from({ length: total }, () => ".");
  const at = (x: number, z: number) => (x >= 0 && z >= 0 && x < cols && z < rows ? z * cols + x : -1);
  const placements = layout.placements;

  placements.forEach((placement, p) => {
    const def = layout.furniture[placement.type];
    if (!def) {
      errors.push(`placements[${p}] "${placement.id}": unknown furniture type "${placement.type}".`);
      return;
    }
    if (def.mount !== "floor") return;
    const width = footprintWidth(def);
    def.cells.forEach((row, cz) => {
      for (let cx = 0; cx < row.length; cx += 1) {
        const ch = row[cx] ?? ".";
        const wx = placement.at[0] + mirrorLocalX(cx, width, placement.mirror === true);
        const wz = placement.at[1] + cz;
        const idx = at(wx, wz);
        if (idx < 0) {
          errors.push(`placements[${p}] "${placement.id}": footprint cell (${wx},${wz}) is out of bounds.`);
          continue;
        }
        if (ch === ".") continue;
        const other = owner[idx];
        if (other !== undefined) {
          errors.push(`placements[${p}] "${placement.id}": cell (${wx},${wz}) overlaps with "${placements[other]?.id}".`);
        } else {
          owner[idx] = p;
          kind[idx] = ch;
        }
      }
    });
  });

  const reachable = new Uint8Array(total);
  const spawnIdx = at(spawn[0], spawn[1]);
  if (spawnIdx >= 0) {
    const blocker = owner[spawnIdx];
    if (blocker !== undefined) {
      errors.push(`grid.spawn (${spawn[0]},${spawn[1]}) is blocked by "${placements[blocker]?.id}".`);
    } else {
      const queue = [spawnIdx];
      reachable[spawnIdx] = 1;
      for (let head = 0; head < queue.length; head += 1) {
        const cur = queue[head] as number;
        const x = cur % cols;
        const z = Math.floor(cur / cols);
        for (const [nx, nz] of [
          [x, z - 1],
          [x + 1, z],
          [x, z + 1],
          [x - 1, z],
        ] as const) {
          const n = at(nx, nz);
          if (n < 0 || reachable[n] || owner[n] !== undefined) continue;
          reachable[n] = 1;
          queue.push(n);
        }
      }
    }
  } else {
    errors.push(`grid.spawn (${spawn[0]},${spawn[1]}) is out of bounds.`);
  }

  let primaryWork = false;
  placements.forEach((placement, p) => {
    const def = layout.furniture[placement.type];
    if (!def) return;
    const width = footprintWidth(def);
    const primary = placement.binding?.kind === "workstation" && placement.binding.order <= 3;
    for (const slot of def.slots ?? []) {
      if (primary && slot.actions.includes("work")) primaryWork = true;
      const sx = placement.at[0] + mirrorLocalX(slot.at[0], width, placement.mirror === true);
      const sz = placement.at[1] + slot.at[1];
      const sIdx = at(sx, sz);
      if (sIdx < 0) {
        errors.push(`placements[${p}] "${placement.id}" slot "${slot.id}": tile (${sx},${sz}) is out of bounds.`);
      } else if (slot.kind === "sit") {
        if (!(owner[sIdx] === p && kind[sIdx] === "S")) {
          errors.push(
            `placements[${p}] "${placement.id}" slot "${slot.id}": sit tile (${sx},${sz}) must land on an 'S' cell of this furniture.`,
          );
        }
      } else if (owner[sIdx] !== undefined) {
        errors.push(
          `placements[${p}] "${placement.id}" slot "${slot.id}": stand tile (${sx},${sz}) is blocked by "${placements[owner[sIdx] as number]?.id}".`,
        );
      }
      const ax = placement.at[0] + mirrorLocalX(slot.approach[0], width, placement.mirror === true);
      const az = placement.at[1] + slot.approach[1];
      const aIdx = at(ax, az);
      if (aIdx < 0) {
        errors.push(`placements[${p}] "${placement.id}" slot "${slot.id}": approach (${ax},${az}) is out of bounds.`);
      } else if (owner[aIdx] !== undefined) {
        errors.push(`placements[${p}] "${placement.id}": approach (${ax},${az}) is blocked by "${placements[owner[aIdx] as number]?.id}".`);
      } else if (!reachable[aIdx]) {
        errors.push(`placements[${p}] "${placement.id}": approach (${ax},${az}) is not reachable from spawn (${spawn[0]},${spawn[1]}).`);
      }
    }
  });
  if (!primaryWork) {
    errors.push('layout must contain at least one workstation placement bound to order 0..=3 with a "work" slot.');
  }
  return errors;
}
