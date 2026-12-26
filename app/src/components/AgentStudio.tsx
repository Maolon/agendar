import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { PointerEvent as ReactPointerEvent } from "react";
import type { Snapshot, StudioMode, Theme, ThemePack } from "../api/types";
import type { ValidFrame } from "../plugins/records";
import type { MockPluginHost } from "../../plugin-kit/mockHost";
import type { PluginHost } from "../plugins/productionHost";
import { fallbackNotice, PLUGIN_NOTICES, type FallbackReason } from "../plugins/notices";
import { PluginFrame } from "../plugins/PluginFrame";
import { currentLanguage, tx } from "../i18n";
import type { Selection } from "../state/ui";
import {
  activeChatBubble,
  actorPlacement,
  actorSeed,
  deriveActors,
  withCastPreview,
  deriveTrays,
  pokeActor,
  settleStudio,
  stepStudioSimulation,
  syncStudio,
  type SimActor,
  type StudioActor,
  type StudioSim,
  type StudioState,
  type TrayCount,
} from "../studio/fsm";
import { actorPose, microPose, type MotionInput } from "../studio/motion";
import {
  actorShadow,
  drawActivityAccent,
  drawActorSheet,
  drawChatBubbleAccent,
  drawContactShadow,
  drawEnamelPawn,
  drawGridOverlay,
  drawPart,
  drawSalonShell,
  drawShellImage,
  drawSpotDim,
  drawSpotlight,
  loadImage,
  onImageLoad,
  pawnAccent,
  pawnInitial,
  StaticLayerCache,
  type ScreenState,
  type ShellView,
} from "../studio/paint";
import { CHAR_H, project, REF_H, REF_W, stageTransform, TW, type StageTransform } from "../studio/projection";
import {
  buildPainterQueue,
  buildStudioScene,
  deskPointFor,
  effectiveLighting,
  footprintShadow,
  isStaticPart,
  packPropFor,
  selectRoomBackground,
  spotlightFor,
  type Lighting,
  type RoomLighting,
  type StudioScene,
} from "../studio/scene";
import { gazeCell, gazeSector, hasSitFront, packSpriteEntry, resolveSpriteSheetLayout, type SheetLayout } from "../studio/sprites";
import "../styles/agent-studio.css";

export const SIM_STEP_MS = 1000 / 60;
export const MAX_STEPS_PER_FRAME = 4;
export const UNFOCUSED_FPS = 30;
export const PAWN_H = CHAR_H * 0.86;

export interface AgentStudioLabels {
  title: string;
  expand: string;
  hide: string;
  collapse: string;
  empty: string;
  tray: string;
  states: Record<StudioState, string>;
  pill: { working: string; waiting: string; handoff: string };
  unread: string;
}

export const DEFAULT_STUDIO_LABELS: AgentStudioLabels = {
  title: "Agent studio",
  expand: "Expand studio",
  hide: "Hide studio",
  collapse: "Collapse to strip",
  empty: "No agents right now",
  tray: "Inbox tray",
  states: { working: "Working", waiting: "Needs you", idle: "Idle", offline: "Offline" },
  pill: { working: "Working…", waiting: "Needs you", handoff: "Waiting on #{peer}" },
  unread: "Unread reply",
};

export function localizedStudioLabels(): AgentStudioLabels {
  return {
    title: tx("studio.title"),
    expand: tx("studio.expand"),
    hide: tx("studio.hide"),
    collapse: tx("studio.collapse"),
    empty: tx("studio.empty"),
    tray: tx("studio.tray"),
    states: {
      working: tx("studio.state.working"),
      waiting: tx("studio.state.waiting"),
      idle: tx("studio.state.idle"),
      offline: tx("studio.state.offline"),
    },
    pill: {
      working: tx("studio.pill.working"),
      waiting: tx("studio.pill.waiting"),
      handoff: tx("studio.pill.handoff", { peer: "{peer}" }),
    },
    unread: tx("studio.unread"),
  };
}

export interface AgentStudioProps {
  mode: "strip" | "room";
  snapshot: Snapshot;
  motion: boolean;
  activePack?: ThemePack | null | undefined;
  onSelect: (selection: Selection) => void;
  onOpenInbox?: ((project: string, threadId?: string) => void) | undefined;
  onModeChange?: ((mode: StudioMode) => void) | undefined;
  labels?: Partial<AgentStudioLabels> | undefined;
  fullStage?: boolean;
  lighting?: RoomLighting;
  onTray?: ((tray: TrayCount) => void) | undefined;
  hideTrays?: boolean;
  highlightProject?: string | null | undefined;
  showGrid?: boolean;
  previewCast?: boolean;
}

function context2d(canvas: HTMLCanvasElement | null): CanvasRenderingContext2D | null {
  if (!canvas) return null;
  try {
    return canvas.getContext("2d");
  } catch {
    return null;
  }
}

function pixelRatio(): number {
  const dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
  return Math.max(1, Math.min(3, dpr));
}

function documentHidden(): boolean {
  return typeof document !== "undefined" && document.hidden === true;
}

function documentFocused(): boolean {
  try {
    return typeof document === "undefined" || typeof document.hasFocus !== "function" || document.hasFocus();
  } catch {
    return true;
  }
}

function reducedMotion(): boolean {
  try {
    return typeof window !== "undefined" && window.matchMedia?.("(prefers-reduced-motion: reduce)").matches === true;
  } catch {
    return false;
  }
}

export function prefersDark(theme: Theme | undefined): boolean {
  if (theme === "dark") return true;
  if (theme === "light") return false;
  try {
    return typeof window !== "undefined" && window.matchMedia?.("(prefers-color-scheme: dark)").matches === true;
  } catch {
    return false;
  }
}

const layoutCache = new Map<string, SheetLayout | null>();

function sheetFor(pack: ThemePack | null | undefined, actor: Pick<StudioActor, "character" | "harness">): { img: HTMLImageElement; layout: SheetLayout } | null {
  const entry = packSpriteEntry(pack, actor.character, actor.harness);
  if (!entry) return null;
  const img = loadImage(entry.url);
  if (!img) return null;
  const key = `${entry.url.length}:${entry.url.slice(-48)}:${entry.layout ? JSON.stringify(entry.layout) : ""}`;
  let layout = layoutCache.get(key);
  if (layout === undefined) {
    layout = resolveSpriteSheetLayout(img, entry.layout);
    layoutCache.set(key, layout);
  }
  return layout ? { img, layout } : null;
}

function canSitFront(pack: ThemePack | null | undefined, actor: StudioActor): boolean {
  const entry = packSpriteEntry(pack, actor.character, actor.harness);
  if (!entry) return false;
  if (entry.layout) return hasSitFront(resolveSpriteSheetLayout(null, entry.layout));
  return hasSitFront(sheetFor(pack, actor)?.layout);
}

function motionOf(actor: SimActor, timeMs: number): MotionInput {
  return {
    seed: actorSeed(actor),
    clip: actor.clip,
    clipMs: Math.max(0, timeMs - actor.clipStart),
    timeMs,
    walked: actor.walked,
    seated: actorPlacement(actor).seated,
  };
}

export interface PaintFrame {
  sim: StudioSim;
  scene: StudioScene;
  pack: ThemePack | null | undefined;
  lighting: Lighting;
  still: boolean;
  highlight: string | null;
  showGrid: boolean;
  pointer: { x: number; y: number } | null;
  epoch?: number;
  plugin?: PluginPaintFrame | null;
}

export interface PluginPaintFrame {
  epoch: number;
  scale: number;
  actorIds: readonly string[];
  record: ValidFrame;
}

function screenStates(sim: StudioSim): Map<string, ScreenState> {
  const out = new Map<string, ScreenState>();
  for (const a of sim.actors) {
    if (a.phase === "hidden") continue;
    const ws = a.goal?.workstation ?? sim.layout.workstationOf.get(a.project)?.id;
    if (!ws) continue;
    if (a.state === "working" && a.goal?.sit && (a.phase === "dwell" || a.phase === "enter")) out.set(ws, "working");
    else if (a.state === "waiting" && !out.has(ws)) out.set(ws, "waiting");
  }
  return out;
}

function drawPluginActor(
  ctx: CanvasRenderingContext2D,
  actor: SimActor,
  row: number,
  paint: PluginPaintFrame,
): boolean {
  const offset = row * 8;
  const fields = paint.record.actors;
  if (fields.length < offset + 8 || fields[offset + 7] === 1) return false;
  const bitmapIndex = fields[offset]!;
  const bitmap = paint.record.bitmaps[bitmapIndex];
  if (!bitmap || paint.scale <= 0) return false;
  const sx = fields[offset + 1]!;
  const sy = fields[offset + 2]!;
  const sw = fields[offset + 3]!;
  const sh = fields[offset + 4]!;
  const ax = fields[offset + 5]!;
  const ay = fields[offset + 6]!;
  const place = actorPlacement(actor);
  const projected = project(place.x, place.z);
  const feetY = projected.y + place.sink * CHAR_H;
  ctx.drawImage(
    bitmap as ImageBitmap,
    sx,
    sy,
    sw,
    sh,
    projected.x - ax / paint.scale,
    feetY - ay / paint.scale,
    sw / paint.scale,
    sh / paint.scale,
  );
  return true;
}

function drawActor(
  ctx: CanvasRenderingContext2D,
  actor: SimActor,
  frame: PaintFrame,
  pluginRow?: number,
) {
  const place = actorPlacement(actor);
  const feet = project(place.x, place.z);
  const feetY = feet.y + place.sink * CHAR_H;
  const m = motionOf(actor, frame.sim.timeMs);
  if (!place.seated) {
    const lift = frame.still ? 0 : microPose(m, false).lift;
    drawContactShadow(ctx, actorShadow(feet.x, feet.y), frame.lighting, 1 - Math.min(0.3, lift / CHAR_H));
  }
  const chat = !actor.unread ? activeChatBubble(frame.sim, actor) : null;
  const plugin = frame.plugin;
  const pluginDrawn = plugin && plugin.epoch === frame.epoch && pluginRow !== undefined
    ? drawPluginActor(ctx, actor, pluginRow, plugin)
    : false;
  const sheet = pluginDrawn ? null : sheetFor(frame.pack, actor);
  if (pluginDrawn) {
  } else if (sheet) {
    let pose = actorPose(sheet.layout.rig, m, frame.still);
    if (!frame.still && chat && (chat.role === "speak" || chat.role === "farewell")) {
      const nod = Math.max(0, Math.sin(chat.turnPhase * Math.PI * (chat.role === "farewell" ? 2 : 3))) * (chat.role === "farewell" ? 3.2 : 1.8);
      pose = { ...pose, lift: pose.lift + nod };
    }
    if (sheet.layout.gaze && frame.pointer && (actor.clip === "idle" || actor.clip === "alert")) {
      const dx = frame.pointer.x - feet.x;
      const dy = frame.pointer.y - (feetY - CHAR_H * 0.62);
      if (Math.hypot(dx, dy) < CHAR_H * 1.6) {
        const cell = gazeCell(sheet.layout, gazeSector(dx, dy));
        if (cell) pose = { ...pose, cell };
      }
    }
    drawActorSheet(ctx, sheet.img, sheet.layout, pose, feet.x, feetY);
  } else {
    drawEnamelPawn(ctx, actor.character, pawnInitial(actor.character, actor.harness), feet.x, feet.y, microPose(m, frame.still), frame.lighting, PAWN_H);
  }
  if (!pluginDrawn && actor.phase === "dwell" && (actor.clip === "tea_sip" || actor.clip === "browse" || actor.clip === "gaze")) {
    drawActivityAccent(ctx, actor.clip, feet.x, feetY, frame.lighting, frame.sim.timeMs, frame.still, m.seed);
  }
  if (chat) {
    drawChatBubbleAccent(ctx, feet.x, feetY, chat.side, chat.motif, chat.turnPhase, frame.lighting, frame.still, chat.role);
  }
}

function partImage(pack: ThemePack | null | undefined, scene: StudioScene, prop: string) {
  const def = packPropFor(pack, scene, prop);
  const img = def ? loadImage(def.image) : null;
  return def && img ? { img, prop: def } : null;
}

function paintStatic(layer: CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D, frame: PaintFrame, view: ShellView) {
  const { scene, pack, lighting } = frame;
  const bg = loadImage(selectRoomBackground(pack, scene, lighting));
  if (bg) drawShellImage(layer, bg, view, lighting);
  else drawSalonShell(layer, lighting, view);
  const paint = { lighting, timeMs: 0, still: true };
  for (const part of scene.layout.parts) {
    if (isStaticPart(part)) drawPart(layer, part, paint, partImage(pack, scene, part.prop));
  }
  for (const placement of scene.layout.placements) {
    if (placement.mount !== "floor" || placement.w === 0) continue;
    drawContactShadow(layer, footprintShadow(placement.x, placement.z, placement.w, placement.d), lighting);
  }
}

export function paintRoom(ctx: CanvasRenderingContext2D, cache: StaticLayerCache, W: number, H: number, dpr: number, frame: PaintFrame) {
  const t = stageTransform(W, H);
  const view: ShellView = { left: t.viewLeft, right: t.viewRight };
  const { sim, scene } = frame;
  ctx.setTransform(1, 0, 0, 1, 0, 0);
  ctx.clearRect(0, 0, W * dpr, H * dpr);
  const bgUrl = selectRoomBackground(frame.pack, scene, frame.lighting);
  const key = [Math.round(W), Math.round(H), dpr, frame.lighting, frame.pack?.slug ?? "builtin", scene.layout.hash, scene.layout.unlockedKey, bgUrl ? bgUrl.length : "code"].join("|");
  const s = dpr * t.s;
  cache.blit(ctx, key, Math.round(W * dpr), Math.round(H * dpr), (layer) => {
    layer.setTransform(s, 0, 0, s, dpr * t.ox, dpr * t.oy);
    paintStatic(layer, frame, view);
  });
  ctx.setTransform(s, 0, 0, s, dpr * t.ox, dpr * t.oy);
  const spot = spotlightFor(scene.layout, frame.highlight);
  if (spot) drawSpotlight(ctx, spot);
  const screens = screenStates(sim);
  const gold = scene.metrics.milestonesDone >= 5;
  const visible = sim.actors.filter((a) => a.phase !== "hidden");
  const queue = buildPainterQueue(
    scene.layout.parts,
    visible.map((actor) => ({ id: actor.id, sortKey: actorPlacement(actor).sortKey, actor })),
  );
  const pluginRows = new Map<string, number[]>();
  frame.plugin?.actorIds.forEach((id, index) => {
    const rows = pluginRows.get(id) ?? [];
    rows.push(index);
    pluginRows.set(id, rows);
  });
  for (const item of queue) {
    if (item.kind === "actor") {
      const rows = pluginRows.get(item.actor.id) ?? [undefined];
      for (const row of rows) drawActor(ctx, item.actor, frame, row);
      continue;
    }
    const part = item.part;
    drawPart(
      ctx,
      part,
      {
        lighting: frame.lighting,
        timeMs: sim.timeMs,
        still: frame.still,
        ...(part.prop === "desk" || part.screen ? { screen: screens.get(part.placementId) ?? "off" } : {}),
        ...(part.prop === "trophy_stand" ? { gold } : {}),
        seed: part.key.length,
      },
      partImage(frame.pack, scene, part.prop),
    );
  }
  if (spot) drawSpotDim(ctx, view, spot);
  if (frame.showGrid) {
    drawGridOverlay(
      ctx,
      scene.layout,
      visible.filter((a) => a.path.length > 0).map((a) => ({ from: a.pos, path: a.path })),
    );
  }
}

function drawAvatar(canvas: HTMLCanvasElement | null, actor: SimActor, pack: ThemePack | null | undefined) {
  const ctx = context2d(canvas);
  if (!ctx || !canvas) return;
  const size = 32;
  const dpr = Math.round(pixelRatio());
  if (canvas.width !== size * dpr) canvas.width = size * dpr;
  if (canvas.height !== size * dpr) canvas.height = size * dpr;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, size, size);
  ctx.save();
  ctx.beginPath();
  ctx.arc(size / 2, size / 2, size / 2 - 1, 0, Math.PI * 2);
  if (typeof ctx.clip === "function") ctx.clip();
  const sheet = sheetFor(pack, actor);
  if (sheet) {
    const { layout } = sheet;
    const cell = layout.rig.idle;
    ctx.fillStyle = "#f6eedd";
    ctx.fillRect(0, 0, size, size);
    const cropW = layout.cellW * 0.56;
    ctx.imageSmoothingEnabled = true;
    ctx.drawImage(sheet.img, (layout.cellW - cropW) / 2, cell.row * layout.cellH + layout.cellH * 0.04, cropW, cropW, 0, 0, size, size);
  } else {
    ctx.fillStyle = "#c9a45c";
    ctx.fillRect(0, 0, size, size);
    ctx.beginPath();
    ctx.arc(size / 2, size / 2, size / 2 - 3, 0, Math.PI * 2);
    ctx.fillStyle = "#fffaf0";
    ctx.fill();
    ctx.beginPath();
    ctx.arc(size / 2, size / 2, size / 2 - 6, 0, Math.PI * 2);
    ctx.fillStyle = pawnAccent(actor.character);
    ctx.globalAlpha = 0.35;
    ctx.fill();
    ctx.globalAlpha = 1;
    ctx.fillStyle = "#2b2018";
    ctx.font = "600 14px ui-serif, Georgia, serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText(pawnInitial(actor.character, actor.harness), size / 2, size / 2 + 1);
  }
  ctx.restore();
}

export function overlayBoxes(actor: SimActor) {
  const place = actorPlacement(actor);
  const feet = project(place.x, place.z);
  const feetY = feet.y + place.sink * CHAR_H;
  const top = feetY - CHAR_H * (place.seated ? 0.86 : 1);
  return {
    hit: { left: (feet.x - 0.32 * TW) / REF_W, top: top / REF_H, width: (0.64 * TW) / REF_W, height: (feetY - top) / REF_H },
    pill: { left: feet.x / REF_W, top: (top - 6) / REF_H },
    bubble: { left: (feet.x + 0.36 * TW) / REF_W, top: (top + 12) / REF_H },
    head: { x: feet.x, y: top + CHAR_H * 0.2 },
  };
}

const pc = (fraction: number) => `${(fraction * 100).toFixed(3)}%`;

function clickTarget(
  item: { target: Selection; inbox?: { project: string; threadId?: string } | undefined },
  onSelect: (s: Selection) => void,
  onOpenInbox?: (project: string, threadId?: string) => void,
) {
  if (item.target.kind !== "need" && item.inbox && onOpenInbox) {
    onOpenInbox(item.inbox.project, item.inbox.threadId);
    return;
  }
  onSelect(item.target);
}

function pillFor(actor: StudioActor, labels: AgentStudioLabels, titles: Map<string, string>): { text: string; tone: string } {
  if (actor.handoffTo) {
    const peer = titles.get(actor.handoffTo.project) ?? actor.handoffTo.project;
    return { text: `${actor.projectTitle} · ${labels.pill.handoff.replace("{peer}", peer)}`, tone: "handoff" };
  }
  if (actor.state === "waiting") return { text: `${actor.projectTitle} · ${labels.pill.waiting}`, tone: "waiting" };
  if (actor.state === "working") return { text: `${actor.projectTitle} · ${labels.pill.working}`, tone: "working" };
  return { text: actor.projectTitle, tone: "idle" };
}

function safeStyle(t: StageTransform) {
  return { left: `${t.ox}px`, top: `${t.oy}px`, width: `${t.safeW}px`, height: `${t.safeH}px` };
}

export function AgentStudio(props: AgentStudioProps) {
  const { mode, snapshot, motion, activePack, onSelect, onOpenInbox, onModeChange, fullStage = false } = props;
  const labels: AgentStudioLabels = {
    ...DEFAULT_STUDIO_LABELS,
    ...props.labels,
    states: { ...DEFAULT_STUDIO_LABELS.states, ...props.labels?.states },
    pill: { ...DEFAULT_STUDIO_LABELS.pill, ...props.labels?.pill },
  };
  const [sheetsVersion, setSheetsVersion] = useState(0);
  const previewCast = props.previewCast === true;
  const actors: StudioActor[] = useMemo(() => {
    const derived = deriveActors(snapshot);
    return previewCast ? withCastPreview(derived) : derived;
  }, [snapshot, previewCast]);
  const scene: StudioScene = useMemo(() => buildStudioScene(snapshot, actors, activePack), [snapshot, actors, activePack]);
  const trays = useMemo(() => deriveTrays(snapshot), [snapshot]);
  const lighting = effectiveLighting(props.lighting ?? "auto", prefersDark(snapshot.preferences.theme));
  const highlight = props.highlightProject ?? null;
  const showGrid = props.showGrid === true;
  const still = !motion || reducedMotion();
  const titles = useMemo(
    () => new Map(Object.values(snapshot.state.projects).map((p) => [p.summary.slug, p.summary.title || p.summary.slug])),
    [snapshot],
  );

  const simRef = useRef<StudioSim | null>(null);
  const modeRef = useRef(mode);
  modeRef.current = mode;
  const syncedFrom = useRef<{ layout: StudioScene["layout"]; actors: StudioActor[]; sheets: number; pack: unknown } | null>(null);
  const synced = syncedFrom.current;
  if (!synced || synced.layout !== scene.layout || synced.actors !== actors || synced.sheets !== sheetsVersion || synced.pack !== activePack) {
    const next = syncStudio(scene.layout, actors, simRef.current, { sitFront: (actor) => canSitFront(activePack, actor) });
    simRef.current = still ? settleStudio(next) : next;
    syncedFrom.current = { layout: scene.layout, actors, sheets: sheetsVersion, pack: activePack };
  }

  const [stage, setStage] = useState(() => import.meta.env.DEV &&
    (import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE?.includes("gl-atlas") || import.meta.env.VITE_AGENDAR_DEV_PLUGIN_STAGE === "atlas")
    ? { w: 2400, h: 1800 } : { w: 1200, h: 800 });
  const [moreOpen, setMoreOpen] = useState(false);
  const roomCanvas = useRef<HTMLCanvasElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const avatarRefs = useRef(new Map<string, HTMLCanvasElement>());
  const overlayRefs = useRef(new Map<string, HTMLElement>());
  const pointer = useRef<{ x: number; y: number } | null>(null);
  const cache = useRef(new StaticLayerCache());
  const mockHost = useRef<MockPluginHost | null>(null);
  const workerHost = useRef<PluginHost | null>(null);
  const [pluginFrame, setPluginFrame] = useState<PluginHost | null>(null);
  const [pluginStatus, setPluginStatus] = useState("");
  const [pluginNotice, setPluginNotice] = useState<FallbackReason | null>(null);
  const [pluginRetry, setPluginRetry] = useState(0);
  const [roomVisited, setRoomVisited] = useState(mode === "room");
  const activePluginHost = () => mockHost.current ?? workerHost.current;
  const reportPluginStatus = (status: string) => {
    setPluginStatus(status);
    if (import.meta.env.DEV && (import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE ||
        import.meta.env.VITE_AGENDAR_DEV_PLUGIN_DIAGNOSTICS === "1")) {
      document.title = `Agendar — Plugin ${status}`;
    }
  };

  function advanceMock(_now?: number) {
    const sim = simRef.current;
    const host = activePluginHost();
    if (!sim || !host || mode !== "room") return;
    if (documentHidden()) host.suspend();
    else host.resume();
    const dpr = pixelRatio();
    const transform = stageTransform(stage.w, stage.h);
    host.advance(performance.now(), sim, {
      cssW: stage.w,
      cssH: stage.h,
      dpr,
      stage: { s: transform.s, ox: transform.ox, oy: transform.oy },
      viewLeft: transform.viewLeft,
      viewRight: transform.viewRight,
      still,
      lighting,
    });
  }

  const paint = useRef<(still: boolean) => void>(() => {});
  paint.current = (stillFrame: boolean) => {
    const sim = simRef.current;
    if (!sim) return;
    if (mode === "strip") {
      for (const actor of sim.actors) drawAvatar(avatarRefs.current.get(actor.id) ?? null, actor, activePack);
      return;
    }
    const canvas = roomCanvas.current;
    const ctx = context2d(canvas);
    if (!ctx || !canvas) return;
    const dpr = pixelRatio();
    const W = stage.w;
    const H = stage.h;
    const dw = Math.round(W * dpr);
    const dh = Math.round(H * dpr);
    if (canvas.width !== dw) canvas.width = dw;
    if (canvas.height !== dh) canvas.height = dh;
    paintRoom(ctx, cache.current, W, H, dpr, {
      sim,
      scene,
      pack: activePack,
      lighting,
      still: stillFrame,
      highlight,
      showGrid,
      pointer: pointer.current,
      epoch: activePluginHost()?.currentEpoch,
      plugin: activePluginHost()?.paint(performance.now()),
    });
    placeOverlays(sim);
  };

  function placeOverlays(sim: StudioSim) {
    const visible = sim.actors.filter((a) => a.phase !== "hidden");
    const boxMap = new Map(visible.map((a) => [a.id, overlayBoxes(a)]));
    const pillPos = new Map(visible.map((a) => [a.id, { ...(boxMap.get(a.id)!.pill) }]));
    const ordered = [...visible].sort((a, b) => {
      const pa = pillPos.get(a.id)!;
      const pb = pillPos.get(b.id)!;
      return pa.top - pb.top || pa.left - pb.left || a.id.localeCompare(b.id);
    });
    const placed: { left: number; top: number }[] = [];
    for (const actor of ordered) {
      const p = pillPos.get(actor.id)!;
      for (let tries = 0; tries < 3; tries += 1) {
        const hit = placed.some((q) => Math.abs(p.left - q.left) < 0.13 && Math.abs(p.top - q.top) < 0.036);
        if (!hit) break;
        p.top = Math.max(0.02, p.top - 0.038);
      }
      placed.push({ ...p });
    }
    for (const actor of visible) {
      const boxes = boxMap.get(actor.id)!;
      const pillBox = pillPos.get(actor.id)!;
      const hit = overlayRefs.current.get(`${actor.id}:hit`);
      if (hit) {
        hit.style.left = pc(boxes.hit.left);
        hit.style.top = pc(boxes.hit.top);
        hit.style.height = pc(boxes.hit.height);
      }
      const pill = overlayRefs.current.get(`${actor.id}:pill`);
      if (pill) {
        pill.style.left = pc(pillBox.left);
        pill.style.top = pc(pillBox.top);
      }
      const bubble = overlayRefs.current.get(`${actor.id}:bubble`);
      if (bubble) {
        bubble.style.left = pc(boxes.bubble.left);
        bubble.style.top = pc(boxes.bubble.top);
      }
    }
  }

  useEffect(() => {
    let raf: number | null = null;
    let last: number | null = null;
    let lastPaint = Number.NEGATIVE_INFINITY;
    let acc = 0;
    const stop = () => {
      if (raf !== null && typeof cancelAnimationFrame === "function") cancelAnimationFrame(raf);
      raf = null;
      last = null;
      acc = 0;
    };
    const frame = (now: number) => {
      raf = null;
      const sim = simRef.current;
      if (!sim) return;
      const dt = last === null ? 0 : Math.min(250, Math.max(0, now - last));
      last = now;
      acc += dt;
      let next = sim;
      let steps = 0;
      while (acc >= SIM_STEP_MS && steps < MAX_STEPS_PER_FRAME) {
        next = stepStudioSimulation(next, SIM_STEP_MS);
        acc -= SIM_STEP_MS;
        steps += 1;
      }
      if (steps === MAX_STEPS_PER_FRAME) acc = Math.min(acc, SIM_STEP_MS);
      simRef.current = next;
      advanceMock();
      if (documentFocused() || now - lastPaint >= 1000 / UNFOCUSED_FPS - 1) {
        lastPaint = now;
        paint.current(false);
      }
      raf = requestAnimationFrame(frame);
    };
    const start = () => {
      stop();
      if (documentHidden()) activePluginHost()?.suspend();
      else activePluginHost()?.resume();
      if (!motion || reducedMotion() || documentHidden() || typeof requestAnimationFrame !== "function") {
        if (simRef.current && (!motion || reducedMotion())) simRef.current = settleStudio(simRef.current);
        paint.current(true);
        return;
      }
      paint.current(false);
      raf = requestAnimationFrame(frame);
    };
    start();
    const onVisibility = () => start();
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      stop();
    };
  }, [motion, mode]);

  useEffect(() => {
    if (!import.meta.env.DEV || import.meta.env.VITE_AGENDAR_MOCK_PLUGIN !== "1" || mode !== "room") return;
    let cancelled = false;
    void import("../../plugin-kit/mockHost").then(({ MockPluginHost }) => {
      if (cancelled) return;
      const host = new MockPluginHost({
        storage: window.localStorage,
        now: performance.now(),
        onFrame: () => paint.current(still),
      });
      mockHost.current = host;
      advanceMock(performance.now());
    });
    return () => {
      cancelled = true;
      mockHost.current?.dispose(true);
      mockHost.current = null;
    };
  }, [mode, still]);

  useEffect(() => {
    if (!import.meta.env.DEV || !import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE ||
        import.meta.env.VITE_AGENDAR_MOCK_PLUGIN === "1" || mode !== "room") return;
    let cancelled = false;
    setPluginStatus("mounting");
    void import("../plugins/fixtureHost").then(({ WorkerPluginHost }) =>
      WorkerPluginHost.mount(window.localStorage, () => {
        advanceMock(performance.now());
        paint.current(still);
      }, () => setPluginFrame(null), reportPluginStatus),
    ).then((host) => {
      if (cancelled) {
        host.dispose(true);
        return;
      }
      if (host.isOff) {
        workerHost.current = host;
        return;
      }
      workerHost.current = host;
      if (documentHidden()) host.suspend();
      setPluginFrame(host);
      advanceMock(performance.now());
    }).catch(() => {
      if (!cancelled) setPluginFrame(null);
    });
    return () => {
      cancelled = true;
      workerHost.current?.dispose(true);
      workerHost.current = null;
      setPluginFrame(null);
    };
  }, [mode, still, pluginRetry]);

  useEffect(() => {
    if (mode === "room") {
      setRoomVisited(true);
      if (!documentHidden()) workerHost.current?.resume();
    } else {
      workerHost.current?.suspend();
    }
  }, [mode]);

  useEffect(() => {
    const resolved = activePack?.resolved_plugins?.find((selection) => selection.slot === "studio.actors");
    const plugin = resolved === undefined
      ? activePack?.plugins.find((candidate) => candidate.slots["studio.actors"] === 1)
      : resolved.plugin;
    if (!roomVisited || !activePack || import.meta.env.VITE_AGENDAR_MOCK_PLUGIN === "1" ||
        (import.meta.env.DEV && import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE)) return;
    if (!plugin) {
      if (resolved) {
        setPluginNotice("verification");
        setPluginStatus("verification");
      }
      return;
    }
    if (!plugin.runnable) {
      setPluginNotice("verification");
      setPluginStatus("verification");
      return;
    }
    let cancelled = false;
    setPluginNotice(null);
    setPluginStatus("mounting");
    void import("../plugins/productionHost").then(({ PluginHost }) => PluginHost.mountTheme(
      activePack.slug, plugin.id, window.localStorage,
      () => paint.current(false),
      () => setPluginFrame(null),
      reportPluginStatus,
      (reason) => setPluginNotice((current) => reason === null && current === "changed" ? current : reason),
    )).then((host) => {
      if (cancelled) {
        host.dispose(true);
        return;
      }
      workerHost.current = host;
      if (!host.isOff && (plugin.changed || host.mount.changed)) setPluginNotice("changed");
      if (!host.isOff) setPluginFrame(host);
      if (modeRef.current !== "room" || documentHidden()) host.suspend();
      advanceMock(performance.now());
    }).catch((error: unknown) => {
      if (cancelled) return;
      setPluginFrame(null);
      if (!String(error).includes("unavailable on this platform")) {
        setPluginNotice("verification");
        setPluginStatus("verification");
      }
    });
    return () => {
      cancelled = true;
      workerHost.current?.dispose(true);
      workerHost.current = null;
      setPluginFrame(null);
      setPluginNotice(null);
    };
  }, [roomVisited, activePack, pluginRetry]);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void import("@tauri-apps/api/event").then(({ listen }) => listen("agendar:plugin-dispose", () => {
      workerHost.current?.dispose(true, "window-close");
      setPluginRetry((value) => value + 1);
    })).then((stop) => {
      if (cancelled) stop();
      else unlisten = stop;
    }).catch(() => undefined);
    const cleanQuit = () => workerHost.current?.cleanShutdown();
    window.addEventListener("pagehide", cleanQuit);
    return () => {
      cancelled = true;
      unlisten?.();
      window.removeEventListener("pagehide", cleanQuit);
    };
  }, []);

  useEffect(() => {
    advanceMock(performance.now());
    paint.current(still || documentHidden());
  }, [snapshot, activePack, motion, mode, stage, lighting, highlight, showGrid, scene, still, sheetsVersion]);

  useEffect(
    () =>
      onImageLoad(() => {
        cache.current.invalidate();
        setSheetsVersion((n) => n + 1);
      }),
    [],
  );

  useEffect(() => {
    const el = stageRef.current;
    if (mode !== "room" || !el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => {
      const rect = entries[0]?.contentRect;
      const forceAtlasStage = import.meta.env.DEV &&
        (import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE?.includes("gl-atlas") || import.meta.env.VITE_AGENDAR_DEV_PLUGIN_STAGE === "atlas");
      const w = forceAtlasStage ? 2400 : Math.round(rect?.width ?? 0);
      const h = forceAtlasStage ? 1800 : Math.round(rect?.height ?? 0);
      if (w > 0 && h > 0) setStage({ w: Math.max(240, Math.min(4096, w)), h: Math.max(160, Math.min(2304, h)) });
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [mode]);

  const sim = simRef.current;
  const simActors = sim?.actors ?? [];

  const pluginPortal = pluginFrame && typeof document !== "undefined"
    ? createPortal(<PluginFrame key={pluginFrame.mount.mountUrl} host={pluginFrame} />, document.body)
    : null;
  const pluginNoticeText = pluginNotice ? fallbackNotice(pluginNotice, currentLanguage()) : null;

  if (mode === "strip") {
    return (
      <section className="agent-studio agent-studio--strip" aria-label={labels.title} data-testid="agent-studio" data-mode="strip">
        {pluginPortal}
        <ul className="agent-studio__strip-list">
          {simActors.length === 0 ? <li className="agent-studio__empty">{labels.empty}</li> : null}
          {simActors.map((actor) => (
            <li key={actor.id}>
              <button
                type="button"
                className={`agent-studio__chip agent-studio__chip--${actor.state}`}
                data-testid={`studio-chip-${actor.id}`}
                title={`${actor.projectTitle} · ${labels.states[actor.state]}`}
                onClick={() => clickTarget(actor, onSelect, onOpenInbox)}
              >
                <canvas
                  className="agent-studio__avatar"
                  width={32}
                  height={32}
                  aria-hidden="true"
                  ref={(el) => {
                    if (el) avatarRefs.current.set(actor.id, el);
                    else avatarRefs.current.delete(actor.id);
                  }}
                />
                <span className="agent-studio__chip-project">{actor.projectTitle}</span>
                <span className={`agent-studio__badge agent-studio__badge--${actor.state}`}>{labels.states[actor.state]}</span>
                {actor.pending > 0 ? <span className="agent-studio__count">{actor.pending}</span> : null}
              </button>
            </li>
          ))}
        </ul>
        <div className="agent-studio__trays-mini">
          {trays.filter((t) => t.total > 0).map((tray) => (
            <button key={tray.project} type="button" className="agent-studio__tray-mini" title={`${labels.tray}: ${tray.title}`}
              data-testid={`studio-tray-${tray.project}`} onClick={() => clickTarget(tray, onSelect, onOpenInbox)}>
              {tray.title} <b>{tray.total}</b>
            </button>
          ))}
        </div>
        {onModeChange ? (
          <div className="agent-studio__controls">
            <button type="button" onClick={() => onModeChange("room")}>{labels.expand}</button>
            <button type="button" onClick={() => onModeChange("off")}>{labels.hide}</button>
          </div>
        ) : null}
      </section>
    );
  }

  const controls = onModeChange ? (
    <div className="agent-studio__controls">
      <button type="button" onClick={() => onModeChange("strip")}>{labels.collapse}</button>
      <button type="button" onClick={() => onModeChange("off")}>{labels.hide}</button>
    </div>
  ) : null;

  function openTray(tray: TrayCount) {
    setMoreOpen(false);
    if (props.onTray) props.onTray(tray);
    else clickTarget(tray, onSelect, onOpenInbox);
  }

  const transform = stageTransform(stage.w, stage.h);
  const live = simActors.filter((a) => a.phase !== "hidden");
  const setRef = (key: string) => (el: HTMLElement | null) => {
    if (el) overlayRefs.current.set(key, el);
    else overlayRefs.current.delete(key);
  };
  const showTrays = !fullStage && props.hideTrays !== true;
  const trayRow = showTrays ? trays.slice(0, 8) : [];
  const trayMore = showTrays ? trays.slice(8) : [];

  return (
    <section
      className={`agent-studio agent-studio--room${fullStage ? " agent-studio--full" : ""}`}
      aria-label={labels.title}
      data-testid="agent-studio"
      data-mode="room"
      data-stage="parallel"
      data-lighting={lighting}
      data-layout-source={scene.source}
      data-workstations={scene.layout.placements.filter((p) => p.slots.some((s) => s.actions.includes("work"))).length}
      data-highlight-project={highlight ?? undefined}
      data-grid={showGrid ? "on" : undefined}
      data-still={still ? "true" : undefined}
    >
      {pluginPortal}
      {controls}
      <div
        className="agent-studio__stage"
        ref={stageRef}
        onPointerMove={(event: ReactPointerEvent<HTMLDivElement>) => {
          const over = event.target instanceof Element && event.target.closest("button") !== null;
          if ((event.currentTarget.dataset.pointer === "on") !== over) event.currentTarget.dataset.pointer = over ? "on" : "off";
          const rect = event.currentTarget.getBoundingClientRect();
          if (rect.width <= 0 || rect.height <= 0) return;
          const t = stageTransform(rect.width, rect.height);
          pointer.current = { x: (event.clientX - rect.left - t.ox) / t.s, y: (event.clientY - rect.top - t.oy) / t.s };
        }}
        onPointerLeave={(event: ReactPointerEvent<HTMLDivElement>) => {
          pointer.current = null;
          event.currentTarget.dataset.pointer = "off";
        }}
      >
        <canvas ref={roomCanvas} className="agent-studio__canvas" aria-hidden="true" />
        {pluginNotice && pluginNoticeText ? (
          <output className="agent-studio__plugin-notice" data-testid="plugin-notice" title={pluginStatus || undefined}>
            <span>{pluginNoticeText}</span>
            {pluginNotice === "hang" ? (
              <button type="button" onClick={() => {
                workerHost.current?.clearHangMark();
                setPluginNotice(null);
                setPluginRetry((value) => value + 1);
              }}>{PLUGIN_NOTICES[currentLanguage()].retry}</button>
            ) : null}
          </output>
        ) : null}
        {import.meta.env.DEV && import.meta.env.VITE_AGENDAR_DEV_PLUGIN_FIXTURE && pluginStatus ? (
          <output data-testid="plugin-fixture-status" style={{ position: "absolute", right: 8, top: 8, zIndex: 20,
            padding: "4px 8px", borderRadius: 6, background: "#111c", color: "#fff", fontSize: 11 }}>
            Plugin fixture: {pluginStatus}
            {pluginStatus === "hang" ? (
              <button type="button" style={{ marginLeft: 8 }} onClick={() => {
                workerHost.current?.clearHangMark();
                setPluginRetry((value) => value + 1);
              }}>Try again</button>
            ) : null}
          </output>
        ) : null}
        <div className="agent-studio__safe" style={safeStyle(transform)}>
          <svg className="agent-studio__arcs" viewBox={`0 0 ${REF_W} ${REF_H}`} preserveAspectRatio="none" aria-hidden="true">
            {live.flatMap((actor) => {
              if (!actor.handoffTo) return [];
              const from = overlayBoxes(actor).head;
              const peerActor = live.find((a) => a.project === actor.handoffTo?.project);
              const to = peerActor ? overlayBoxes(peerActor).head : (deskPointFor(scene.layout, actor.handoffTo.project) ?? { x: REF_W * 0.93, y: REF_H * 0.9 });
              const d = `M${from.x.toFixed(1)} ${from.y.toFixed(1)} Q${((from.x + to.x) / 2).toFixed(1)} ${(Math.min(from.y, to.y) - 180).toFixed(1)} ${to.x.toFixed(1)} ${to.y.toFixed(1)}`;
              return [
                <g key={actor.id} className="agent-studio__arc" data-testid={`studio-handoff-${actor.id}`}>
                  <path d={d} />
                  <text className="agent-studio__plane" x={0} y={0}>
                    ✈
                    {motion ? <animateMotion dur="3.2s" repeatCount="indefinite" path={d} rotate="auto" /> : null}
                  </text>
                </g>,
              ];
            })}
          </svg>
          <div className="agent-studio__hits">
            {live.map((actor) => {
              const boxes = overlayBoxes(actor);
              const pill = pillFor(actor, labels, titles);
              const lit = highlight !== null && actor.project === highlight;
              return (
                <div key={actor.id} className="agent-studio__actor" data-state={actor.state} data-highlighted={lit ? "true" : undefined}>
                  <button
                    type="button"
                    ref={setRef(`${actor.id}:hit`)}
                    className="agent-studio__hit agent-studio__body"
                    data-testid={`studio-actor-${actor.id}`}
                    aria-label={`${actor.projectTitle}: ${labels.states[actor.state]}`}
                    style={{ left: pc(boxes.hit.left), top: pc(boxes.hit.top), width: pc(boxes.hit.width), height: pc(boxes.hit.height) }}
                    onClick={() => {
                      if (actor.state === "idle") {
                        if (!still && simRef.current) {
                          simRef.current = pokeActor(simRef.current, actor.id);
                          paint.current(false);
                        }
                        return;
                      }
                      clickTarget(actor, onSelect, onOpenInbox);
                    }}
                  />
                  <button
                    type="button"
                    ref={setRef(`${actor.id}:pill`)}
                    className={`agent-studio__pill agent-studio__pill--${pill.tone}${lit ? " agent-studio__pill--lit" : ""}`}
                    data-testid={`studio-pill-${actor.id}`}
                    data-highlighted={lit ? "true" : undefined}
                    style={{ left: pc(boxes.pill.left), top: pc(boxes.pill.top) }}
                    onClick={() => {
                      if (actor.id.startsWith("preview:")) {
                        if (!still && simRef.current) {
                          simRef.current = pokeActor(simRef.current, actor.id);
                          paint.current(false);
                        }
                        return;
                      }
                      clickTarget(actor, onSelect, onOpenInbox);
                    }}
                  >
                    {pill.text}
                  </button>
                  {actor.unread ? (
                    <button
                      type="button"
                      ref={setRef(`${actor.id}:bubble`)}
                      className="agent-studio__bubble"
                      data-testid={`studio-bubble-${actor.id}`}
                      aria-label={`${labels.unread}: ${actor.unread.preview}`}
                      title={actor.unread.preview}
                      style={{ left: pc(boxes.bubble.left), top: pc(boxes.bubble.top) }}
                      onClick={() => {
                        const unread = actor.unread;
                        if (!unread) return;
                        if (onOpenInbox) onOpenInbox(actor.project, unread.threadId);
                        else onSelect({ kind: "inbox", project: actor.project, threadId: unread.threadId });
                      }}
                    >
                      <span aria-hidden="true">💬</span>
                      <span className="agent-studio__bubble-preview" role="tooltip">{actor.unread.preview}</span>
                    </button>
                  ) : null}
                </div>
              );
            })}
          </div>
          {live.length === 0 ? <p className="agent-studio__stage-empty">{labels.empty}</p> : null}
        </div>
      </div>
      {trayRow.length > 0 ? (
        <div className="agent-studio__tray-row">
          {trayRow.map((tray) => (
            <button
              key={tray.project}
              type="button"
              className={`agent-studio__tray${tray.needs > 0 ? " agent-studio__tray--needs" : ""}`}
              data-testid={`studio-tray-${tray.project}`}
              aria-label={`${labels.tray}: ${tray.title} (${tray.total})`}
              onClick={() => openTray(tray)}
            >
              <span className="agent-studio__tray-label">{tray.title}</span>
              {tray.total > 0 ? <b>{tray.total}</b> : null}
            </button>
          ))}
          {trayMore.length > 0 ? (
            <div className="agent-studio__more">
              <button type="button" className="agent-studio__more-btn" data-testid="studio-tray-more" aria-expanded={moreOpen}
                onClick={() => setMoreOpen((open) => !open)}>
                +{trayMore.length}
              </button>
              {moreOpen ? (
                <ul className="agent-studio__more-list">
                  {trayMore.map((tray) => (
                    <li key={tray.project}>
                      <button type="button" data-testid={`studio-tray-${tray.project}`} onClick={() => openTray(tray)}>
                        {tray.title}
                        {tray.total > 0 ? <b>{tray.total}</b> : null}
                      </button>
                    </li>
                  ))}
                </ul>
              ) : null}
            </div>
          ) : null}
        </div>
      ) : null}
    </section>
  );
}

