import type { RoomProp, Snapshot, StudioLayout, ThemePack } from "../api/types";
import { DEFAULT_SALON_LAYOUT } from "./defaultLayout";
import type { StudioActor } from "./fsm";
import { validateLayout } from "./grid";
import { resolveLayout, workSlotOf, type LayoutMetrics, type ResolvedLayout, type ResolvedPart } from "./layout";
import { CHAR_H, project, TD, TW, type ScreenPoint } from "./projection";
import { isImageDataUrl } from "./sprites";

export type RoomLighting = "auto" | "day" | "night";
export type Lighting = "day" | "night";

function milestonesDone(counts: Partial<Record<string, number>>): number {
  return (counts.done ?? 0) + (counts.verified ?? 0);
}

export function rankedProjects(snapshot: Snapshot) {
  const needs = new Map<string, number>();
  for (const need of snapshot.needs ?? []) {
    if (need.closed_step?.folded) continue;
    needs.set(need.project, (needs.get(need.project) ?? 0) + 1);
  }
  return Object.values(snapshot.state.projects)
    .filter((p) => !p.summary.archived)
    .map((p) => ({
      slug: p.summary.slug,
      needs: needs.get(p.summary.slug) ?? 0,
      unread: p.summary.mail_unread_replies ?? 0,
      done: milestonesDone(p.summary.feature_counts ?? {}),
    }))
    .sort(
      (a, b) =>
        Number(b.needs > 0) - Number(a.needs > 0) ||
        Number(b.unread > 0) - Number(a.unread > 0) ||
        a.slug.localeCompare(b.slug),
    );
}

export function layoutMetrics(snapshot: Snapshot, actors: readonly StudioActor[]): LayoutMetrics {
  const projects = rankedProjects(snapshot);
  const busy = actors.filter((a) => a.state === "working" || a.state === "waiting").length;
  return {
    seatsNeeded: Math.max(busy, projects.length),
    milestonesDone: projects.reduce((sum, p) => sum + p.done, 0),
    activeProjects: projects.length,
  };
}

export interface LayoutChoice {
  layout: StudioLayout;
  source: "builtin" | "pack";
  errors: string[];
}

export function selectLayout(pack: ThemePack | null | undefined): LayoutChoice {
  const packErrors = pack?.layout_errors ?? [];
  if (pack?.layout) {
    const errors = validateLayout(pack.layout);
    if (errors.length === 0) return { layout: pack.layout, source: "pack", errors: packErrors };
    return { layout: DEFAULT_SALON_LAYOUT, source: "builtin", errors: [...packErrors, ...errors] };
  }
  return { layout: DEFAULT_SALON_LAYOUT, source: "builtin", errors: packErrors };
}

export interface StudioScene {
  layout: ResolvedLayout;
  source: "builtin" | "pack";
  errors: string[];
  packArt: boolean;
  metrics: LayoutMetrics;
}

export function buildStudioScene(
  snapshot: Snapshot,
  actors: readonly StudioActor[],
  pack: ThemePack | null | undefined,
): StudioScene {
  const choice = selectLayout(pack);
  const metrics = layoutMetrics(snapshot, actors);
  const ranked = rankedProjects(snapshot).map((p) => p.slug);
  return {
    layout: resolveLayout(choice.layout, metrics, ranked),
    source: choice.source,
    errors: choice.errors,
    packArt: choice.source === "pack",
    metrics,
  };
}

export function effectiveLighting(lighting: RoomLighting, dark: boolean): Lighting {
  if (lighting === "day" || lighting === "night") return lighting;
  return dark ? "night" : "day";
}

export function selectRoomBackground(pack: ThemePack | null | undefined, scene: Pick<StudioScene, "packArt">, lighting: Lighting): string | null {
  if (!scene.packArt) return null;
  const room = pack?.room;
  const night = isImageDataUrl(room?.background) ? room?.background ?? null : null;
  const day = isImageDataUrl(room?.background_light) ? room?.background_light ?? null : null;
  return lighting === "day" ? (day ?? night) : (night ?? day);
}

function validProp(prop: unknown): prop is RoomProp {
  if (!prop || typeof prop !== "object") return false;
  const p = prop as Partial<RoomProp>;
  const fraction = (v: unknown) => typeof v === "number" && Number.isFinite(v) && v > 0 && v <= 1;
  return (
    isImageDataUrl(p.image) &&
    fraction(p.w) &&
    fraction(p.h) &&
    typeof p.foot_y === "number" &&
    Number.isFinite(p.foot_y) &&
    p.foot_y >= 0 &&
    p.foot_y <= 1
  );
}

export function packPropFor(pack: ThemePack | null | undefined, scene: Pick<StudioScene, "packArt">, key: string): RoomProp | null {
  if (!scene.packArt) return null;
  const prop = pack?.room?.props?.[key];
  return validProp(prop) ? prop : null;
}

export type QueueItem<A> =
  | { kind: "part"; key: number; id: string; part: ResolvedPart }
  | { kind: "actor"; key: number; id: string; actor: A };

export function isStaticPart(part: ResolvedPart): boolean {
  return part.mount !== "floor";
}

export function buildPainterQueue<A>(
  parts: readonly ResolvedPart[],
  actors: readonly { id: string; sortKey: number; actor: A }[],
): QueueItem<A>[] {
  const items: QueueItem<A>[] = [
    ...parts.filter((p) => !isStaticPart(p)).map((part) => ({ kind: "part" as const, key: part.sortKey, id: part.key, part })),
    ...actors.map((a) => ({ kind: "actor" as const, key: a.sortKey, id: a.id, actor: a.actor })),
  ];
  return items.sort(
    (a, b) =>
      a.key - b.key ||
      (a.kind === b.kind ? 0 : a.kind === "part" ? -1 : 1) ||
      (a.id < b.id ? -1 : a.id > b.id ? 1 : 0),
  );
}

export interface Spotlight {
  cx: number;
  cy: number;
  rx: number;
  ry: number;
}

export function spotlightFor(layout: ResolvedLayout, projectSlug: string | null | undefined): Spotlight | null {
  if (!projectSlug) return null;
  const ws = layout.workstationOf.get(projectSlug);
  if (!ws) return null;
  const center = project(ws.x + ws.w / 2, ws.z + ws.d / 2);
  const rx = ((ws.w + 1) * TW) / 2;
  return { cx: center.x, cy: center.y, rx, ry: rx / 3 };
}

export function deskPointFor(layout: ResolvedLayout, projectSlug: string): ScreenPoint | null {
  const ws = layout.workstationOf.get(projectSlug);
  const seat = ws ? workSlotOf(ws) : undefined;
  if (!ws || !seat) return null;
  const p = project(seat.at.x + 0.5, seat.at.z + 0.5);
  return { x: p.x, y: p.y - CHAR_H * 0.75 };
}

export function footprintShadow(x: number, z: number, w: number, d: number): Spotlight {
  const center = project(x + w / 2, z + d / 2);
  const rx = 0.5 * w * TW * 0.9;
  return { cx: center.x + 0.08 * TW, cy: center.y + 0.15 * TD, rx, ry: rx / 3 };
}
