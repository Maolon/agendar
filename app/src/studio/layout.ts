import type {
  CardinalFacing,
  FurnitureDef,
  FurnitureMount,
  FurniturePlacement,
  PlacementBinding,
  PlacementUnlock,
  SlotAction,
  SlotFallback,
  SlotKind,
  SlotPose,
  StudioLayout,
} from "../api/types";
import { buildMask, footprintDepth, footprintWidth, mirrorLocalX, type Grid, type Tile } from "./grid";

export interface LayoutMetrics {
  seatsNeeded: number;
  milestonesDone: number;
  activeProjects: number;
}

export const DEFAULT_DWELL_S: [number, number] = [30, 60];

export interface ResolvedSlot {
  key: string;
  placementId: string;
  slotId: string;
  kind: SlotKind;
  pose: SlotPose;
  fallback?: SlotFallback;
  actions: readonly SlotAction[];
  facing: CardinalFacing;
  entryFacing?: Partial<Record<CardinalFacing, CardinalFacing>>;
  at: Tile;
  approach: Tile;
  seatZ: number;
  seatDrop: number;
  dwellMs: [number, number];
  project?: string;
}

export interface ResolvedPart {
  key: string;
  placementId: string;
  furnitureType: string;
  prop: string;
  mount: FurnitureMount;
  x: number;
  z: number;
  sortKey: number;
  mirror: boolean;
  screen?: [number, number, number, number];
  footprint: { x: number; z: number; w: number; d: number };
  project?: string;
}

export interface ResolvedPlacement {
  id: string;
  type: string;
  def: FurnitureDef;
  mount: FurnitureMount;
  x: number;
  z: number;
  w: number;
  d: number;
  mirror: boolean;
  binding?: PlacementBinding;
  project?: string;
  parts: ResolvedPart[];
  slots: ResolvedSlot[];
}

export interface ResolvedLayout {
  source: StudioLayout;
  cols: number;
  rows: number;
  spawn: Tile;
  grid: Grid;
  placements: ResolvedPlacement[];
  parts: ResolvedPart[];
  slots: ResolvedSlot[];
  workstationOf: Map<string, ResolvedPlacement>;
  unlockedKey: string;
  hash: string;
}

export function isUnlocked(unlock: PlacementUnlock | undefined, metrics: LayoutMetrics): boolean {
  if (!unlock) return true;
  if (unlock.seats_needed !== undefined) return metrics.seatsNeeded >= unlock.seats_needed;
  if (unlock.milestones_done !== undefined) return metrics.milestonesDone >= unlock.milestones_done;
  if (unlock.active_projects !== undefined) return metrics.activeProjects >= unlock.active_projects;
  return true;
}

export function mirrorFacing(facing: CardinalFacing, mirror: boolean): CardinalFacing {
  if (!mirror) return facing;
  return facing === "left" ? "right" : facing === "right" ? "left" : facing;
}

export function mirrorEntryFacing(
  map: Partial<Record<CardinalFacing, CardinalFacing>> | undefined,
  mirror: boolean,
): Partial<Record<CardinalFacing, CardinalFacing>> | undefined {
  if (!map) return undefined;
  const out: Partial<Record<CardinalFacing, CardinalFacing>> = {};
  let any = false;
  for (const key of ["up", "down", "left", "right"] as const) {
    const val = map[key];
    if (!val) continue;
    out[mirrorFacing(key, mirror)] = mirrorFacing(val, mirror);
    any = true;
  }
  return any ? out : undefined;
}

export function mirrorOriginX(ox: number, width: number, mirror: boolean): number {
  return mirror && width > 0 ? width - ox : ox;
}

function hashText(text: string): string {
  let h = 2166136261;
  for (let i = 0; i < text.length; i += 1) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return (h >>> 0).toString(36);
}

const hashes = new WeakMap<StudioLayout, string>();

export function layoutHash(layout: StudioLayout): string {
  let hit = hashes.get(layout);
  if (!hit) {
    hit = hashText(JSON.stringify(layout));
    hashes.set(layout, hit);
  }
  return hit;
}

export function bindProjects(
  placements: readonly FurniturePlacement[],
  rankedSlugs: readonly string[],
): Map<string, string> {
  const out = new Map<string, string>();
  const live = new Set(rankedSlugs);
  const pinned = new Set<string>();
  for (const p of placements) {
    if (p.binding?.kind === "project" && live.has(p.binding.slug)) {
      out.set(p.id, p.binding.slug);
      pinned.add(p.binding.slug);
    }
  }
  const free = rankedSlugs.filter((slug) => !pinned.has(slug));
  for (const p of placements) {
    if (p.binding?.kind !== "workstation") continue;
    const slug = free[p.binding.order];
    if (slug) out.set(p.id, slug);
  }
  return out;
}

export function resolveLayout(layout: StudioLayout, metrics: LayoutMetrics, rankedSlugs: readonly string[] = []): ResolvedLayout {
  const { cols, rows } = layout.grid;
  const unlocked = layout.placements.filter((p) => layout.furniture[p.type] && isUnlocked(p.unlock, metrics));
  const bound = bindProjects(unlocked, rankedSlugs);
  const placements: ResolvedPlacement[] = [];
  const workstationOf = new Map<string, ResolvedPlacement>();
  for (const p of unlocked) {
    const def = layout.furniture[p.type] as FurnitureDef;
    const mirror = p.mirror === true;
    const w = footprintWidth(def);
    const d = footprintDepth(def);
    const project = bound.get(p.id);
    const footprint = { x: p.at[0], z: p.at[1], w, d };
    const parts: ResolvedPart[] = (def.parts ?? []).map((part, i) => ({
      key: `${p.id}:${i}`,
      placementId: p.id,
      furnitureType: p.type,
      prop: part.prop,
      mount: def.mount,
      x: p.at[0] + mirrorOriginX(part.origin[0], w, mirror),
      z: p.at[1] + part.origin[1],
      sortKey: p.at[1] + part.sort_z,
      mirror,
      ...(part.screen ? { screen: part.screen } : {}),
      footprint,
      ...(project ? { project } : {}),
    }));
    const slots: ResolvedSlot[] = (def.slots ?? []).map((slot) => {
      const dwell = slot.dwell ?? DEFAULT_DWELL_S;
      const entryFacing = mirrorEntryFacing(slot.entry_facing, mirror);
      return {
        key: `${p.id}:${slot.id}`,
        placementId: p.id,
        slotId: slot.id,
        kind: slot.kind,
        pose: slot.pose,
        ...(slot.fallback ? { fallback: slot.fallback } : {}),
        actions: slot.actions,
        facing: mirrorFacing(slot.facing, mirror),
        ...(entryFacing ? { entryFacing } : {}),
        at: { x: p.at[0] + mirrorLocalX(slot.at[0], w, mirror), z: p.at[1] + slot.at[1] },
        approach: { x: p.at[0] + mirrorLocalX(slot.approach[0], w, mirror), z: p.at[1] + slot.approach[1] },
        seatZ: p.at[1] + (slot.seat_z ?? slot.at[1] + 0.5),
        seatDrop: slot.seat_drop ?? 0,
        dwellMs: [dwell[0] * 1000, Math.max(dwell[0], dwell[1]) * 1000],
        ...(project ? { project } : {}),
      };
    });
    const resolved: ResolvedPlacement = {
      id: p.id,
      type: p.type,
      def,
      mount: def.mount,
      x: p.at[0],
      z: p.at[1],
      w,
      d,
      mirror,
      ...(p.binding ? { binding: p.binding } : {}),
      ...(project ? { project } : {}),
      parts,
      slots,
    };
    placements.push(resolved);
    if (project && slots.some((s) => s.actions.includes("work"))) workstationOf.set(project, resolved);
  }
  const grid = buildMask(cols, rows, layout.furniture, unlocked);
  return {
    source: layout,
    cols,
    rows,
    spawn: { x: layout.grid.spawn[0], z: layout.grid.spawn[1] },
    grid,
    placements,
    parts: placements.flatMap((p) => p.parts),
    slots: placements.flatMap((p) => p.slots),
    workstationOf,
    unlockedKey: unlocked.map((p) => p.id).join(","),
    hash: layoutHash(layout),
  };
}

export function workSlotOf(placement: ResolvedPlacement): ResolvedSlot | undefined {
  return placement.slots.find((s) => s.actions.includes("work"));
}
