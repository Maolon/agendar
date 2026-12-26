import type { CardinalFacing, Harness, MailThreadState, Snapshot } from "../api/types";
import type { Selection } from "../state/ui";
import { indexOf, inGrid, isFree, type Grid, type Tile } from "./grid";
import { workSlotOf, type ResolvedLayout, type ResolvedPlacement, type ResolvedSlot } from "./layout";
import { hashString, isReadingBook, JUMP_MS, mix, seededIn, waitingWaveActive, WAVE_MS, type ClipName } from "./motion";
import { planRoute } from "./path";

export { hashString } from "./motion";

export type StudioState = "working" | "waiting" | "idle" | "offline";
export type Character = "claude_code" | "dsh" | "codex" | "gemini" | "agy" | "default";
export type Facing = CardinalFacing;

export interface InboxLink {
  project: string;
  threadId?: string;
}

export interface StudioActor {
  id: string;
  harness: Harness;
  character: Character;
  project: string;
  projectTitle: string;
  state: StudioState;
  node?: string;
  target: Selection;
  inbox?: InboxLink;
  pending: number;
  unread?: { threadId: string; preview: string };
  handoffTo?: { project: string; threadId: string };
}

export interface TrayCount {
  project: string;
  title: string;
  needs: number;
  threads: number;
  total: number;
  target: Selection;
  inbox?: InboxLink;
}

export const MAX_ACTORS = 6;

const KNOWN: readonly Harness[] = [
  "claude_code", "dsh", "codex", "gemini", "agy", "cursor", "opencode", "pi", "herdr", "generic",
];

export function asHarness(value: string): Harness {
  return (KNOWN as readonly string[]).includes(value) ? (value as Harness) : "generic";
}

export function characterFor(harness: Harness): Character {
  switch (harness) {
    case "claude_code":
    case "dsh":
    case "codex":
    case "gemini":
    case "agy":
      return harness;
    default:
      return "default";
  }
}

function liveProjects(snapshot: Snapshot) {
  return Object.values(snapshot.state.projects)
    .filter((p) => !p.summary.archived)
    .sort((a, b) => a.summary.slug.localeCompare(b.summary.slug));
}

export function deriveTrays(snapshot: Snapshot): TrayCount[] {
  const needs = snapshot.needs ?? [];
  return liveProjects(snapshot).map((p) => {
    const slug = p.summary.slug;
    const projectNeeds = needs.filter((n) => n.project === slug && !n.closed_step?.folded);
    const threads = Object.values(p.mail ?? {})
      .filter((t) => t.status === "open" && t.needs_human_read)
      .sort((a, b) => a.updated_at.localeCompare(b.updated_at));
    const firstNeed = projectNeeds[0];
    const firstThread = threads[0];
    const target: Selection = firstNeed
      ? { kind: "need", id: firstNeed.id }
      : firstThread
        ? { kind: "inbox", project: slug, threadId: firstThread.id }
        : { kind: "project", id: slug };
    return {
      project: slug,
      title: p.summary.title || slug,
      needs: projectNeeds.length,
      threads: threads.length,
      total: projectNeeds.length + threads.length,
      target,
      inbox: firstThread ? { project: slug, threadId: firstThread.id } : undefined,
    };
  });
}

export function threadPreview(thread: MailThreadState): string {
  const last = thread.messages[thread.messages.length - 1];
  const text = (last?.body ?? "").replace(/\s+/g, " ").trim() || thread.subject || "";
  return text.length > 120 ? `${text.slice(0, 119)}…` : text;
}

export function deriveActors(snapshot: Snapshot): StudioActor[] {
  const needs = (snapshot.needs ?? []).filter((n) => !n.closed_step?.folded);
  const actors: StudioActor[] = [];
  const seenKeys = new Set<string>();
  for (const project of liveProjects(snapshot)) {
    const slug = project.summary.slug;
    const title = project.summary.title || slug;
    const projectNeeds = needs.filter((n) => n.project === slug);
    const openThreads = Object.values(project.mail ?? {}).filter(
      (t) => t.status === "open" && t.needs_human_read,
    );
    const sessions = Object.values(project.sessions ?? {}).sort((a, b) => a.id.localeCompare(b.id));
    for (const session of sessions) {
      seenKeys.add(session.id);
      const node = session.current_node;
      const mine = projectNeeds.filter(
        (n) =>
          session.stalled_on.includes(n.source) ||
          (node !== undefined && (n.node === node || n.unblocks.includes(node))),
      );
      const threads = openThreads.filter((t) => t.target_session === session.id || (node && t.node === node));
      let state: StudioState;
      if (session.liveness === "lost") state = "offline";
      else if (session.stalled_on.length > 0 || mine.length > 0 || threads.length > 0) state = "waiting";
      else if (node && session.liveness === "live") state = "working";
      else state = "idle";
      const thread = threads[0];
      const latest = [...threads].sort((a, b) => b.updated_at.localeCompare(a.updated_at))[0];
      const hold = node ? project.features?.[node]?.claim?.waiting_on_handoff : undefined;
      const need = mine[0] ?? (state === "waiting" && !thread ? projectNeeds[0] : undefined);
      const target: Selection = need
        ? { kind: "need", id: need.id }
        : thread
          ? { kind: "inbox", project: slug, threadId: thread.id }
          : { kind: "project", id: slug };
      actors.push({
        id: session.id,
        harness: session.harness,
        character: characterFor(session.harness),
        project: slug,
        projectTitle: title,
        state,
        ...(node !== undefined ? { node } : {}),
        target,
        ...(thread ? { inbox: { project: slug, threadId: thread.id } } : {}),
        pending: mine.length + threads.length,
        ...(latest ? { unread: { threadId: latest.id, preview: threadPreview(latest) } } : {}),
        ...(hold ? { handoffTo: { project: hold.project, threadId: hold.thread_id } } : {}),
      });
    }
  }
  const titles = new Map(liveProjects(snapshot).map((p) => [p.summary.slug, p.summary.title || p.summary.slug]));
  const presence = [...(snapshot.presence ?? [])].sort((a, b) => a.key.localeCompare(b.key));
  for (const row of presence) {
    const id = row.observer_key ?? row.key;
    if (seenKeys.has(id) || seenKeys.has(row.key)) continue;
    seenKeys.add(id);
    const harness = asHarness(row.harness);
    const slug = row.project ?? "";
    actors.push({
      id,
      harness,
      character: characterFor(harness),
      project: slug,
      projectTitle: (slug && titles.get(slug)) || row.folder,
      state: row.state === "working" ? "working" : "waiting",
      target: slug ? { kind: "project", id: slug } : { kind: "inbox" },
      pending: 0,
    });
  }
  const rank: Record<StudioState, number> = { waiting: 0, working: 1, idle: 2, offline: 3 };
  return actors
    .map((a, i) => ({ a, i }))
    .sort((x, y) => rank[x.a.state] - rank[y.a.state] || x.i - y.i)
    .slice(0, MAX_ACTORS)
    .sort((x, y) => x.i - y.i)
    .map(({ a }) => a);
}

const CAST_ROSTER: readonly { harness: Harness; character: Character; label: string }[] = [
  { harness: "claude_code", character: "claude_code", label: "Claude" },
  { harness: "codex", character: "codex", label: "Codex" },
  { harness: "gemini", character: "gemini", label: "Gemini" },
  { harness: "dsh", character: "dsh", label: "DSH" },
];

function canonicalCastKey(character: Character): Character {
  return character === "agy" ? "gemini" : character;
}

export function withCastPreview(actors: readonly StudioActor[]): StudioActor[] {
  const present = new Set<Character>();
  for (const actor of actors) {
    if (actor.state === "offline") continue;
    present.add(canonicalCastKey(actor.character));
  }
  const missing: StudioActor[] = CAST_ROSTER
    .filter((entry) => !present.has(entry.character))
    .map((entry) => ({
      id: `preview:${entry.character}`,
      harness: entry.harness,
      character: entry.character,
      project: "",
      projectTitle: entry.label,
      state: "idle",
      target: { kind: "inbox" },
      pending: 0,
    }));
  if (missing.length === 0) return [...actors];
  if (actors.length + missing.length <= MAX_ACTORS) return [...actors, ...missing];
  const keepBudget = Math.max(0, MAX_ACTORS - missing.length);
  const kept: StudioActor[] = [];
  const seen = new Set<Character>();
  for (const actor of actors) {
    if (kept.length >= keepBudget) break;
    const key = canonicalCastKey(actor.character);
    if (!seen.has(key)) {
      seen.add(key);
      kept.push(actor);
    }
  }
  for (const actor of actors) {
    if (kept.length >= keepBudget) break;
    if (!kept.includes(actor)) kept.push(actor);
  }
  return [...kept, ...missing];
}

export const WALK_TILES_PER_S = 1.5;
export const EASE_IN_TILES = 0.25;
export const EASE_OUT_TILES = 0.35;
export const MIN_SPEED_FACTOR = 0.25;
export const CORNER_MS = 100;
export const APPROACH_PAUSE_MS = 350;
export const TURN_MS = 150;
export const ENTER_MS = 320;
export const BLOCK_WAIT_MS = 600;
export const STUCK_REPICK_MS = 2400;
export const HUDDLE_MIN_MS = 14_000;
export const HUDDLE_MAX_MS = 22_000;
export const HUDDLE_FAREWELL_MS = 1200;
export const HUDDLE_FORMING_TIMEOUT_MS = 6000;
export const HUDDLE_JOIN_FLOOR_MS = 8_000;
export const HUDDLE_MAX_TOTAL_MS = 32_000;
export const HUDDLE_MAX_MEMBERS = 4;
export const HUDDLE_MAX_GROUPS = 2;
export const HUDDLE_TURN_MS = 2600;
export const HUDDLE_COOLDOWN_MS: readonly [number, number] = [20_000, 32_000];
export const FURNITURE_CHAT_TURN_MS = 3200;
export const FURNITURE_GROUP_MIN_DWELL_MS = 12_000;

export type Phase = "hidden" | "walk" | "approach_pause" | "turn" | "enter" | "dwell" | "exit";
export type Activity = "sit_work" | "sit_front" | "tea_sip" | "browse" | "gaze" | "chat" | "idle" | "alert";
export type ReactionKind = "wave" | "jump";
export type HuddlePhase = "forming" | "chatting" | "farewell";

export interface Reaction {
  kind: ReactionKind;
  startMs: number;
  untilMs: number;
}

export interface HuddleSlot {
  tile: Tile;
  facing: Facing;
}

export interface ChatHuddle {
  id: string;
  phase: HuddlePhase;
  center: { x: number; z: number };
  members: string[];
  slots: Record<string, HuddleSlot>;
  createdMs: number;
  chatStartedMs: number | null;
  farewellAtMs: number | null;
  untilMs: number | null;
}

export interface ChatBubbleState {
  role: "speak" | "react" | "farewell";
  speaking: boolean;
  motif: 0 | 1 | 2 | 3;
  side: -1 | 1;
  peerCount: number;
  turnPhase: number;
}

export interface Goal {
  slotKey: string | null;
  tile: Tile;
  approach: Tile;
  facing: Facing;
  entryFacing?: Partial<Record<Facing, Facing>>;
  sit: boolean;
  activity: Activity;
  seatZ: number | null;
  seatDrop: number;
  dwellMs: [number, number] | null;
  workstation?: string;
}

export interface SimActor extends StudioActor {
  pos: { x: number; z: number };
  facing: Facing;
  phase: Phase;
  phaseMs: number;
  path: Tile[];
  runDone: number;
  runLen: number;
  walked: number;
  cornerMs: number;
  blockedMs: number;
  stuckMs?: number;
  goal: Goal | null;
  leaving: Goal | null;
  visits: number;
  dwellUntil: number | null;
  sitFront: boolean;
  clip: ClipName;
  clipStart: number;
  reaction?: Reaction;
  pendingJump?: boolean;
  huddleId?: string;
  chatCooldownUntil?: number;
}

export interface StudioSim {
  layout: ResolvedLayout;
  timeMs: number;
  actors: SimActor[];
  huddles?: ChatHuddle[];
}

export interface SyncOptions {
  sitFront?: (actor: StudioActor) => boolean;
}

const IDLE_ACTIONS = new Set(["idle", "tea", "browse", "gaze", "chat"]);
const ACTION_WEIGHT: Record<string, number> = { tea: 5, browse: 4, gaze: 4, chat: 3, idle: 1 };

function same(a: Tile, b: Tile): boolean {
  return a.x === b.x && a.z === b.z;
}

function tileIdx(grid: Grid, t: Tile): number {
  return indexOf(grid, t.x, t.z);
}

function atCenter(pos: { x: number; z: number }): boolean {
  return Number.isInteger(pos.x) && Number.isInteger(pos.z);
}

function roundTile(pos: { x: number; z: number }): Tile {
  return { x: Math.round(pos.x), z: Math.round(pos.z) };
}

function dirOf(from: Tile, to: Tile): Facing {
  const dx = to.x - from.x;
  const dz = to.z - from.z;
  if (Math.abs(dx) >= Math.abs(dz)) return dx > 0 ? "right" : "left";
  return dz > 0 ? "down" : "up";
}

function smoothstep(t: number): number {
  const x = Math.max(0, Math.min(1, t));
  return x * x * (3 - 2 * x);
}

function easeInOut(t: number): number {
  return smoothstep(t);
}

function runLength(from: Tile, path: readonly Tile[]): number {
  if (path.length === 0) return 0;
  const dir = dirOf(from, path[0] as Tile);
  let len = 0;
  let cur = from;
  for (const next of path) {
    if (dirOf(cur, next) !== dir) break;
    len += 1;
    cur = next;
  }
  return len;
}

export function speedFactor(done: number, len: number): number {
  const ease = Math.min(smoothstep(done / EASE_IN_TILES), smoothstep((len - done) / EASE_OUT_TILES));
  return Math.max(MIN_SPEED_FACTOR, ease);
}

function nearestFreeTile(grid: Grid, t: Tile): Tile {
  if (isFree(grid, t.x, t.z)) return t;
  for (let r = 1; r < grid.cols + grid.rows; r += 1) {
    for (let dz = -r; dz <= r; dz += 1) {
      const rest = r - Math.abs(dz);
      for (const dx of rest === 0 ? [0] : [-rest, rest]) {
        if (isFree(grid, t.x + dx, t.z + dz)) return { x: t.x + dx, z: t.z + dz };
      }
    }
  }
  return t;
}

function activityOf(slot: ResolvedSlot): Activity {
  switch (slot.pose) {
    case "sit_work":
    case "sit_front":
    case "tea_sip":
    case "browse":
    case "gaze":
    case "alert":
      return slot.pose;
    default:
      return "idle";
  }
}

export function resolveInteractionFacing(
  goal: Pick<Goal, "facing" | "entryFacing">,
  arrivalFacing: Facing,
): Facing {
  return goal.entryFacing?.[arrivalFacing] ?? goal.facing;
}

export function slotGoal(slot: ResolvedSlot, sitFront: boolean, dwell: boolean): Goal {
  const dwellMs = dwell ? slot.dwellMs : null;
  const entry = slot.entryFacing ? { entryFacing: slot.entryFacing } : {};
  if (slot.kind === "sit") {
    const front = slot.pose === "sit_front" || slot.facing === "down";
    const needsFrontSheet = front && slot.facing !== "up";
    if (needsFrontSheet && !sitFront) {
      return {
        slotKey: slot.key,
        tile: slot.approach,
        approach: slot.approach,
        facing: slot.facing,
        ...entry,
        sit: false,
        activity: "idle",
        seatZ: null,
        seatDrop: 0,
        dwellMs,
      };
    }
    return {
      slotKey: slot.key,
      tile: slot.at,
      approach: slot.approach,
      facing: slot.facing,
      ...entry,
      sit: true,
      activity: front ? "sit_front" : "sit_work",
      seatZ: slot.seatZ,
      seatDrop: slot.seatDrop,
      dwellMs,
    };
  }
  return {
    slotKey: slot.key,
    tile: slot.at,
    approach: slot.approach,
    facing: slot.facing,
    ...entry,
    sit: false,
    activity: activityOf(slot),
    seatZ: null,
    seatDrop: 0,
    dwellMs,
  };
}

export function assignDesks(layout: ResolvedLayout, actors: readonly StudioActor[]): Map<string, ResolvedPlacement> {
  const out = new Map<string, ResolvedPlacement>();
  const used = new Set<string>();
  const working = actors.filter((a) => a.state === "working");
  const byId = new Map(layout.placements.map((p) => [p.id, p]));
  for (const actor of working) {
    const current = (actor as Partial<SimActor>).goal?.workstation;
    const ws = current ? byId.get(current) : undefined;
    if (!ws || used.has(ws.id) || !workSlotOf(ws)) continue;
    if (ws.project && ws.project !== actor.project) continue;
    if (!ws.project && layout.workstationOf.get(actor.project) && !used.has(layout.workstationOf.get(actor.project)?.id ?? "")) continue;
    out.set(actor.id, ws);
    used.add(ws.id);
  }
  for (const actor of working) {
    if (out.has(actor.id)) continue;
    const ws = layout.workstationOf.get(actor.project);
    if (ws && !used.has(ws.id)) {
      out.set(actor.id, ws);
      used.add(ws.id);
    }
  }
  const workingProjects = new Set(working.map((a) => a.project));
  const spare = layout.placements.filter((p) => workSlotOf(p) && !used.has(p.id));
  spare.sort((a, b) => Number(Boolean(a.project)) - Number(Boolean(b.project)));
  for (const actor of working) {
    if (out.has(actor.id)) continue;
    const ws = spare.find((p) => !used.has(p.id) && (!p.project || !workingProjects.has(p.project)));
    if (!ws) continue;
    out.set(actor.id, ws);
    used.add(ws.id);
  }
  return out;
}

export function pickIdleSlot(
  layout: ResolvedLayout,
  actorId: string,
  visits: number,
  taken: ReadonlySet<string>,
  avoid?: string | null,
  sitFront = false,
): ResolvedSlot | null {
  const free = layout.slots.filter(
    (s) => !s.actions.includes("work") && s.actions.some((a) => IDLE_ACTIONS.has(a)) && !taken.has(s.key),
  );
  const pool = free.length > 1 && avoid ? free.filter((s) => s.key !== avoid) : free;
  if (pool.length === 0) return null;
  const native = sitFront
    ? pool
    : pool.filter((s) => !(s.kind === "sit" && (s.pose === "sit_front" || s.facing === "down")));
  const chosenPool = native.length > 0 ? native : pool;
  const weights = chosenPool.map((s) => {
    const base = Math.max(...s.actions.map((a) => ACTION_WEIGHT[a] ?? 0));
    return sitFront && s.kind === "sit" ? Math.max(base, 4) : base;
  });
  const total = weights.reduce((sum, w) => sum + w, 0);
  let r = ((mix(hashString(actorId), visits) % 10_000) / 10_000) * total;
  for (let i = 0; i < chosenPool.length; i += 1) {
    r -= weights[i] as number;
    if (r < 0) return chosenPool[i] as ResolvedSlot;
  }
  return chosenPool[chosenPool.length - 1] as ResolvedSlot;
}

function sameGoal(a: Goal | null, b: Goal | null): boolean {
  if (!a || !b) return a === b;
  return a.slotKey === b.slotKey && same(a.tile, b.tile) && a.activity === b.activity && a.sit === b.sit;
}

export function isSeated(actor: SimActor): boolean {
  if (actor.phase === "exit") return actor.leaving?.sit === true;
  return (actor.phase === "enter" || actor.phase === "dwell") && actor.goal?.sit === true;
}

function slidIn(actor: SimActor): boolean {
  const g = actor.goal;
  return !!g && (actor.phase === "enter" || actor.phase === "dwell") && !same(g.tile, g.approach);
}

export function reacting(actor: SimActor, timeMs: number): Reaction | null {
  return actor.reaction && actor.reaction.untilMs > timeMs ? actor.reaction : null;
}

export function heldTiles(sim: StudioSim, except: string): Map<number, SimActor> {
  const held = new Map<number, SimActor>();
  const grid = sim.layout.grid;
  const hold = (t: Tile, a: SimActor) => {
    if (inGrid(grid, t.x, t.z)) held.set(tileIdx(grid, t), a);
  };
  for (const a of sim.actors) {
    if (a.id === except || a.phase === "hidden") continue;
    const here = atCenter(a.pos) ? roundTile(a.pos) : null;
    if (here) hold(here, a);
    if (a.phase === "walk" && a.path[0]) {
      hold(a.path[0], a);
      if (!here) hold({ x: Math.floor(a.pos.x), z: Math.floor(a.pos.z) }, a);
      if (!here) hold({ x: Math.ceil(a.pos.x), z: Math.ceil(a.pos.z) }, a);
    }
    if (a.phase !== "walk") {
      const g = a.phase === "exit" ? a.leaving : a.goal;
      if (g) {
        const seatedDwell = a.phase === "dwell" && slidIn(a);
        if (!seatedDwell) hold(g.approach, a);
        if (a.phase === "exit" || slidIn(a)) hold(g.tile, a);
      }
    }
  }
  return held;
}

const ORTHO: readonly Tile[] = [
  { x: 0, z: -1 },
  { x: 1, z: 0 },
  { x: 0, z: 1 },
  { x: -1, z: 0 },
];

function sidestepTile(sim: StudioSim, actor: SimActor, here: Tile, holder: SimActor, blockedNext: Tile): Tile | null {
  const grid = sim.layout.grid;
  const held = heldTiles(sim, actor.id);
  const holderStep = holder.path[0];
  const holderPath = new Set(holder.path.slice(0, 3).map((t) => tileIdx(grid, t)));
  const goalTile = actor.goal?.approach ?? here;
  let best: Tile | null = null;
  let bestScore = Number.POSITIVE_INFINITY;
  for (const d of ORTHO) {
    const nx = here.x + d.x;
    const nz = here.z + d.z;
    if (!isFree(grid, nx, nz)) continue;
    const cand = { x: nx, z: nz };
    if (same(cand, blockedNext)) continue;
    const idx = tileIdx(grid, cand);
    if (held.has(idx)) continue;
    const onBlockerNext = holderStep && same(cand, holderStep) ? 100 : 0;
    const onBlockerPath = holderPath.has(idx) ? 20 : 0;
    const dist = Math.abs(nx - goalTile.x) + Math.abs(nz - goalTile.z);
    const score = onBlockerNext + onBlockerPath + dist;
    if (score < bestScore) {
      bestScore = score;
      best = cand;
    }
  }
  return best;
}

function faceToward(from: Tile, target: { x: number; z: number }): Facing {
  const dx = target.x - from.x;
  const dz = target.z - from.z;
  if (Math.abs(dx) < 1e-6 && Math.abs(dz) < 1e-6) return "down";
  if (Math.abs(dx) >= Math.abs(dz)) return dx > 0 ? "right" : "left";
  return dz > 0 ? "down" : "up";
}

function chatGoalAt(tile: Tile, facing: Facing): Goal {
  return {
    slotKey: null,
    tile: { ...tile },
    approach: { ...tile },
    facing,
    sit: false,
    activity: "chat",
    seatZ: null,
    seatDrop: 0,
    dwellMs: null,
  };
}

function isProtectedWorkApproach(sim: StudioSim, tile: Tile): boolean {
  for (const a of sim.actors) {
    if (a.state !== "working" || a.phase === "hidden") continue;
    if (a.goal && same(a.goal.approach, tile)) return true;
  }
  return false;
}

function canSocialize(actor: SimActor, timeMs: number): boolean {
  if (actor.state !== "idle" && actor.state !== "waiting") return false;
  if (actor.phase === "hidden" || actor.phase === "enter" || actor.phase === "exit") return false;
  if (actor.huddleId) return false;
  if (timeMs < (actor.chatCooldownUntil ?? 0)) return false;
  return actor.goal !== null && actor.goal.dwellMs !== null;
}

function cloneHuddle(h: ChatHuddle): ChatHuddle {
  const slots: Record<string, HuddleSlot> = {};
  for (const [id, s] of Object.entries(h.slots)) slots[id] = { tile: { ...s.tile }, facing: s.facing };
  return { ...h, center: { ...h.center }, members: [...h.members], slots };
}

function buildPairFormation(
  sim: StudioSim,
  a: SimActor,
  ta: Tile,
  b: SimActor,
  tb: Tile,
): { slotA: HuddleSlot; slotB: HuddleSlot; center: { x: number; z: number } } {
  const grid = sim.layout.grid;
  if (ta.z === tb.z) {
    const aLeft = ta.x < tb.x;
    return {
      slotA: { tile: { ...ta }, facing: aLeft ? "right" : "left" },
      slotB: { tile: { ...tb }, facing: aLeft ? "left" : "right" },
      center: { x: (ta.x + tb.x) / 2, z: ta.z },
    };
  }
  const heldA = heldTiles(sim, b.id);
  const heldB = heldTiles(sim, a.id);
  const tryBeside = (anchor: Tile, moverPos: Tile, moverHeld: Map<number, SimActor>): Tile | null => {
    const candidates: Tile[] = [
      { x: anchor.x + 1, z: anchor.z },
      { x: anchor.x - 1, z: anchor.z },
    ].sort((u, v) => Math.abs(u.x - moverPos.x) - Math.abs(v.x - moverPos.x));
    for (const c of candidates) {
      if (!isFree(grid, c.x, c.z)) continue;
      if (isProtectedWorkApproach(sim, c)) continue;
      if (moverHeld.has(tileIdx(grid, c))) continue;
      return c;
    }
    return null;
  };
  const besideA = tryBeside(ta, tb, heldA);
  if (besideA) {
    const aLeft = ta.x < besideA.x;
    return {
      slotA: { tile: { ...ta }, facing: aLeft ? "right" : "left" },
      slotB: { tile: besideA, facing: aLeft ? "left" : "right" },
      center: { x: (ta.x + besideA.x) / 2, z: ta.z },
    };
  }
  const besideB = tryBeside(tb, ta, heldB);
  if (besideB) {
    const aLeft = besideB.x < tb.x;
    return {
      slotA: { tile: besideB, facing: aLeft ? "right" : "left" },
      slotB: { tile: { ...tb }, facing: aLeft ? "left" : "right" },
      center: { x: (besideB.x + tb.x) / 2, z: tb.z },
    };
  }
  const center = { x: (ta.x + tb.x) / 2, z: (ta.z + tb.z) / 2 };
  return {
    slotA: { tile: { ...ta }, facing: faceToward(ta, tb) },
    slotB: { tile: { ...tb }, facing: faceToward(tb, ta) },
    center,
  };
}

function findHuddleJoinSlot(sim: StudioSim, huddle: ChatHuddle, joiner: SimActor): HuddleSlot | null {
  const grid = sim.layout.grid;
  const held = heldTiles(sim, joiner.id);
  const occupied = new Set<number>();
  const memberTiles: Tile[] = [];
  for (const id of huddle.members) {
    const t = huddle.slots[id]?.tile ?? (() => {
      const m = sim.actors.find((x) => x.id === id);
      return m ? (m.goal?.tile ?? roundTile(m.pos)) : null;
    })();
    if (!t) continue;
    memberTiles.push(t);
    if (inGrid(grid, t.x, t.z)) occupied.add(tileIdx(grid, t));
  }
  const seen = new Set<number>();
  const here = roundTile(joiner.pos);
  let best: HuddleSlot | null = null;
  let bestScore = Number.POSITIVE_INFINITY;
  for (const mt of memberTiles) {
    for (const d of ORTHO) {
      const nx = mt.x + d.x;
      const nz = mt.z + d.z;
      if (!isFree(grid, nx, nz)) continue;
      const idx = indexOf(grid, nx, nz);
      if (seen.has(idx) || occupied.has(idx) || held.has(idx)) continue;
      seen.add(idx);
      const cand = { x: nx, z: nz };
      if (isProtectedWorkApproach(sim, cand)) continue;
      const dx = huddle.center.x - nx;
      const dz = huddle.center.z - nz;
      const toCenter = Math.hypot(dx, dz);
      const toJoiner = Math.abs(nx - here.x) + Math.abs(nz - here.z);
      const verticalBonus = Math.abs(dz) >= 0.5 ? -0.45 : 0;
      const score = toCenter * 3 + toJoiner * 0.45 + verticalBonus;
      if (score < bestScore) {
        bestScore = score;
        best = { tile: cand, facing: faceToward(cand, huddle.center) };
      }
    }
  }
  return best;
}

function syncCoLocatedFurnitureDwell(sim: StudioSim, newcomer: SimActor, timeMs: number): SimActor {
  const slotKey = newcomer.goal?.slotKey;
  if (!slotKey || newcomer.huddleId) return newcomer;
  const slot = sim.layout.slots.find((s) => s.key === slotKey);
  if (!slot || !slot.actions.includes("chat")) return newcomer;
  const prefix = `${slot.placementId}:`;
  const floor = timeMs + FURNITURE_GROUP_MIN_DWELL_MS;
  let foundBuddy = false;
  for (let i = 0; i < sim.actors.length; i += 1) {
    const other = sim.actors[i] as SimActor;
    if (other.id === newcomer.id || other.phase !== "dwell" || other.huddleId) continue;
    if (!other.goal?.slotKey?.startsWith(prefix)) continue;
    if (other.state !== "idle" && other.state !== "waiting") continue;
    foundBuddy = true;
    if (other.dwellUntil !== null && other.dwellUntil < floor) {
      sim.actors[i] = { ...other, dwellUntil: floor };
    }
  }
  if (foundBuddy && newcomer.dwellUntil !== null && newcomer.dwellUntil < floor) {
    return { ...newcomer, dwellUntil: floor };
  }
  return newcomer;
}

function pickDifferentLoungeGoal(sim: StudioSim, actor: SimActor, avoidSlotKey?: string | null): Goal | null {
  const taken = new Set(
    sim.actors.filter((o) => o.id !== actor.id && o.goal?.slotKey).map((o) => o.goal?.slotKey as string),
  );
  const slot = pickIdleSlot(sim.layout, actor.id, actor.visits + 1, taken, avoidSlotKey ?? actor.goal?.slotKey ?? null, actor.sitFront);
  return slot ? slotGoal(slot, actor.sitFront, true) : null;
}

function leaveHuddle(sim: StudioSim, actor: SimActor, timeMs: number): SimActor {
  const cooldown = timeMs + seededIn(actorSeed(actor), 400 + actor.visits, HUDDLE_COOLDOWN_MS);
  const next: SimActor = { ...actor, visits: actor.visits + 1, chatCooldownUntil: cooldown, stuckMs: 0 };
  delete next.huddleId;
  const goal = pickDifferentLoungeGoal(sim, next, null);
  if (!goal) {
    return {
      ...next,
      goal: {
        slotKey: null,
        tile: roundTile(next.pos),
        approach: roundTile(next.pos),
        facing: "down",
        sit: false,
        activity: next.state === "waiting" ? "alert" : "idle",
        seatZ: null,
        seatDrop: 0,
        dwellMs: [8000, 14000],
      },
      phase: "dwell",
      phaseMs: 0,
      dwellUntil: timeMs + 8000,
    };
  }
  return retarget(sim, next, goal);
}

function routeTo(sim: StudioSim, actor: SimActor, from: Tile, goal: Goal): Tile[] {
  const grid = sim.layout.grid;
  const held = heldTiles(sim, actor.id);
  const avoid = new Set<number>();
  for (const [idx, other] of held) {
    if (other.phase !== "walk") avoid.add(idx);
  }
  avoid.delete(tileIdx(grid, goal.approach));
  avoid.delete(tileIdx(grid, from));
  const soft = planRoute(grid, from, goal.approach, { avoid });
  if (soft.reached) return soft.path;
  return planRoute(grid, from, goal.approach).path;
}

function detour(sim: StudioSim, actor: SimActor, from: Tile, goal: Goal): Tile[] | null {
  const grid = sim.layout.grid;
  const avoid = new Set(heldTiles(sim, actor.id).keys());
  avoid.delete(tileIdx(grid, from));
  if (avoid.has(tileIdx(grid, goal.approach))) return null;
  const route = planRoute(grid, from, goal.approach, { avoid });
  return route.reached ? route.path : null;
}

function startWalk(sim: StudioSim, actor: SimActor, goal: Goal): SimActor {
  const grid = sim.layout.grid;
  let pos = actor.pos;
  let prefix: Tile[] = [];
  if (!atCenter(pos)) {
    const next = actor.path[0] ?? roundTile(pos);
    prefix = [next];
  } else if (!isFree(grid, pos.x, pos.z)) {
    pos = nearestFreeTile(grid, roundTile(pos));
  }
  const from = prefix[0] ?? roundTile(pos);
  const path = [...prefix, ...routeTo(sim, { ...actor, pos }, from, goal)];
  const base: SimActor = { ...actor, pos, goal, leaving: null, path, blockedMs: 0, stuckMs: 0, cornerMs: 0, dwellUntil: null };
  if (path.length === 0) return arrive(base, sim.timeMs);
  const here = atCenter(pos) ? roundTile(pos) : from;
  const first = atCenter(pos) ? (path[0] as Tile) : from;
  return {
    ...base,
    phase: "walk",
    phaseMs: 0,
    facing: same(here, first) ? actor.facing : dirOf(here, first),
    runDone: 0,
    runLen: atCenter(pos) ? runLength(here, path) : 1,
    walked: actor.phase === "walk" ? actor.walked : 0,
  };
}

function arrive(actor: SimActor, timeMs: number): SimActor {
  const g = actor.goal;
  if (!g) return { ...actor, phase: "dwell", phaseMs: 0, path: [], walked: 0 };
  if (!same(roundTile(actor.pos), g.approach)) {
    return { ...actor, phase: "dwell", phaseMs: 0, path: [], walked: 0, dwellUntil: dwellEnd(actor, g, timeMs) };
  }
  return { ...actor, pos: { ...g.approach }, phase: "approach_pause", phaseMs: 0, path: [], walked: 0 };
}

function dwellEnd(actor: SimActor, goal: Goal, timeMs: number): number | null {
  return goal.dwellMs ? timeMs + seededIn(hashString(actor.id), 200 + actor.visits, goal.dwellMs) : null;
}

export function retarget(sim: StudioSim, actor: SimActor, goal: Goal | null): SimActor {
  if (!goal) return { ...actor, goal: null, leaving: null, phase: "hidden", path: [], phaseMs: 0 };
  if (actor.phase === "hidden") {
    const spawn = sim.layout.spawn;
    return startWalk(sim, { ...actor, pos: { ...spawn }, phase: "walk", walked: 0 }, goal);
  }
  if (sameGoal(actor.goal, goal) && actor.phase !== "exit") return { ...actor, goal: { ...goal } };
  if (actor.phase === "exit") return { ...actor, goal };
  if (slidIn(actor)) {
    const done = actor.phase === "enter" ? Math.min(ENTER_MS, actor.phaseMs) : ENTER_MS;
    return { ...actor, phase: "exit", phaseMs: ENTER_MS - done, leaving: actor.goal, goal, dwellUntil: null };
  }
  return startWalk(sim, actor, goal);
}

function desiredGoals(sim: StudioSim, actors: readonly SimActor[]): Map<string, Goal | null> {
  const layout = sim.layout;
  const desks = assignDesks(layout, actors);
  const taken = new Set<string>();
  const out = new Map<string, Goal | null>();
  for (const actor of actors) {
    if (actor.state === "offline") {
      out.set(actor.id, null);
      continue;
    }
    if (actor.state !== "working") continue;
    const ws = desks.get(actor.id);
    const seat = ws ? workSlotOf(ws) : undefined;
    if (!seat) continue;
    taken.add(seat.key);
    out.set(actor.id, { ...slotGoal(seat, actor.sitFront, false), activity: "sit_work", workstation: ws?.id ?? "" });
  }
  const activeHuddleIds = new Set((sim.huddles ?? []).filter((h) => h.members.length >= 2).map((h) => h.id));
  for (const actor of actors) {
    if (out.has(actor.id)) continue;
    if (
      actor.huddleId &&
      activeHuddleIds.has(actor.huddleId) &&
      actor.goal?.activity === "chat" &&
      (actor.state === "idle" || actor.state === "waiting")
    ) {
      out.set(actor.id, actor.goal);
      continue;
    }
    const current = actor.goal?.slotKey ? layout.slots.find((s) => s.key === actor.goal?.slotKey) : undefined;
    const keep = current && !taken.has(current.key) && !current.actions.includes("work") ? current : null;
    const slot = keep ?? pickIdleSlot(layout, actor.id, actor.visits, taken, null, actor.sitFront);
    if (!slot) {
      const post = nearestFreeTile(layout.grid, layout.spawn);
      out.set(actor.id, {
        slotKey: null,
        tile: post,
        approach: post,
        facing: "down",
        sit: false,
        activity: actor.state === "waiting" ? "alert" : "idle",
        seatZ: null,
        seatDrop: 0,
        dwellMs: null,
      });
      continue;
    }
    taken.add(slot.key);
    out.set(actor.id, slotGoal(slot, actor.sitFront, actor.state === "idle" || actor.state === "waiting"));
  }
  return out;
}

function placeAt(actor: SimActor, goal: Goal | null, timeMs: number): SimActor {
  if (!goal) return { ...actor, goal: null, phase: "hidden", path: [] };
  return {
    ...actor,
    goal,
    leaving: null,
    pos: { ...goal.tile },
    facing: goal.facing,
    phase: "dwell",
    phaseMs: 0,
    path: [],
    runDone: 0,
    runLen: 0,
    walked: 0,
    cornerMs: 0,
    blockedMs: 0,
    stuckMs: 0,
    dwellUntil: dwellEnd(actor, goal, timeMs),
  };
}

function freshActor(actor: StudioActor, layout: ResolvedLayout, sitFront: boolean): SimActor {
  return {
    ...actor,
    pos: { ...layout.spawn },
    facing: "down",
    phase: "hidden",
    phaseMs: 0,
    path: [],
    runDone: 0,
    runLen: 0,
    walked: 0,
    cornerMs: 0,
    blockedMs: 0,
    stuckMs: 0,
    goal: null,
    leaving: null,
    visits: 0,
    dwellUntil: null,
    sitFront,
    clip: "idle",
    clipStart: 0,
  };
}

export function syncStudio(
  layout: ResolvedLayout,
  actors: readonly StudioActor[],
  prev?: StudioSim | null,
  options: SyncOptions = {},
): StudioSim {
  const before = new Map((prev?.actors ?? []).map((a) => [a.id, a]));
  const timeMs = prev?.timeMs ?? 0;
  const sim: StudioSim = { layout, timeMs, actors: [], huddles: [] };
  const merged: SimActor[] = actors.map((actor) => {
    const sitFront = options.sitFront?.(actor) ?? false;
    const old = before.get(actor.id);
    if (!old) return freshActor(actor, layout, sitFront);
    const celebrate = old.state === "working" && actor.state === "idle";
    const next: SimActor = { ...old, ...actor, sitFront };
    if (!actor.node) delete next.node;
    if (!actor.inbox) delete next.inbox;
    if (!actor.unread) delete next.unread;
    if (!actor.handoffTo) delete next.handoffTo;
    if (actor.state === "working" || actor.state === "offline") delete next.huddleId;
    if (celebrate) next.pendingJump = true;
    return next;
  });
  const byId = new Map(merged.map((a) => [a.id, a]));
  const survivingHuddles: ChatHuddle[] = [];
  for (const h of prev?.huddles ?? []) {
    const members = h.members.filter((id) => {
      const m = byId.get(id);
      return m && m.huddleId === h.id && (m.state === "idle" || m.state === "waiting") && m.goal?.activity === "chat";
    });
    const stillAlive = h.untilMs === null || timeMs < h.untilMs;
    if (members.length >= 2 && stillAlive) {
      const slots: Record<string, HuddleSlot> = {};
      for (const id of members) {
        if (h.slots[id]) slots[id] = { tile: { ...h.slots[id]!.tile }, facing: h.slots[id]!.facing };
      }
      survivingHuddles.push({ ...cloneHuddle(h), members, slots });
    } else {
      for (const id of h.members) {
        const m = byId.get(id);
        if (m && m.huddleId === h.id) delete m.huddleId;
      }
    }
  }
  sim.huddles = survivingHuddles;
  sim.actors = merged;
  const goals = desiredGoals(sim, merged);
  sim.actors = merged.map((actor) => {
    const goal = goals.get(actor.id) ?? null;
    const old = before.get(actor.id);
    if (!prev || !old) {
      if (!prev || !goal) return placeAt(actor, goal, timeMs);
      return retarget(sim, actor, goal);
    }
    return retarget(sim, actor, goal);
  });
  sim.actors = sim.actors.map((a) => {
    const clip = clipOf(a, timeMs);
    return clip === a.clip ? a : { ...a, clip, clipStart: timeMs };
  });
  return sim;
}

export function settleStudio(sim: StudioSim): StudioSim {
  const actors = sim.actors.map((a) => {
    const placed = placeAt(a, a.goal, sim.timeMs);
    delete placed.reaction;
    delete placed.pendingJump;
    delete placed.huddleId;
    return { ...placed, clip: clipOf(placed, sim.timeMs), clipStart: sim.timeMs };
  });
  return { ...sim, actors, huddles: [] };
}

function walkStep(sim: StudioSim, actor: SimActor, dtMs: number): SimActor {
  const grid = sim.layout.grid;
  let a: SimActor = { ...actor, pos: { ...actor.pos }, path: [...actor.path] };
  let budget = dtMs;
  if (a.cornerMs > 0) {
    const used = Math.min(a.cornerMs, budget);
    a.cornerMs -= used;
    budget -= used;
    if (a.cornerMs > 0) return a;
  }
  let guard = 0;
  while (budget > 1e-9 && a.path.length > 0 && guard < 16) {
    guard += 1;
    const next = a.path[0] as Tile;
    if (atCenter(a.pos)) {
      const holder = heldTiles(sim, a.id).get(tileIdx(grid, next));
      if (holder) {
        const here = roundTile(a.pos);
        const headOn = holder.phase === "walk" && holder.path[0] !== undefined && same(holder.path[0], here);
        const clearing = holder.phase === "walk" && holder.blockedMs === 0 && !headOn;
        a.blockedMs += budget;
        a.stuckMs = (a.stuckMs ?? 0) + budget;
        const timeUp = a.blockedMs >= BLOCK_WAIT_MS;
        if ((headOn && a.id < holder.id) || (timeUp && !clearing)) {
          const path = a.goal ? detour(sim, a, here, a.goal) : null;
          if (path && path.length > 0 && !same(path[0] as Tile, next)) {
            a.path = path;
            a.runDone = 0;
            a.runLen = runLength(here, path);
            a.facing = dirOf(here, path[0] as Tile);
            a.blockedMs = 0;
            continue;
          }
          const side = sidestepTile(sim, a, here, holder, next);
          if (side) {
            const tail = a.goal ? routeTo(sim, a, side, a.goal) : [];
            const stepped = [side, ...tail];
            a.path = stepped;
            a.runDone = 0;
            a.runLen = runLength(here, stepped);
            a.facing = dirOf(here, side);
            a.blockedMs = 0;
            continue;
          }
        }
        if (
          (a.stuckMs ?? 0) >= STUCK_REPICK_MS &&
          (a.state === "idle" || a.state === "waiting") &&
          (a.huddleId || a.goal?.dwellMs !== null)
        ) {
          if (a.huddleId) return leaveHuddle(sim, a, sim.timeMs);
          const alt = pickDifferentLoungeGoal(sim, a, a.goal?.slotKey ?? null);
          if (alt) return retarget(sim, { ...a, visits: a.visits + 1, stuckMs: 0 }, alt);
          a.stuckMs = 0;
        }
        if (timeUp) a.blockedMs = 0;
        return a;
      }
      a.blockedMs = 0;
      a.stuckMs = 0;
    }
    const speed = WALK_TILES_PER_S * speedFactor(a.runDone, a.runLen);
    const step = (speed * budget) / 1000;
    const remaining = Math.abs(next.x - a.pos.x) + Math.abs(next.z - a.pos.z);
    if (step >= remaining) {
      a.pos = { x: next.x, z: next.z };
      a.path.shift();
      a.runDone += remaining;
      a.walked += remaining;
      a.stuckMs = 0;
      budget -= (remaining / speed) * 1000;
      const after = a.path[0];
      if (!after) return arrive(a, sim.timeMs);
      const dir = dirOf(next, after);
      if (dir !== a.facing) {
        a.facing = dir;
        a.cornerMs = CORNER_MS;
        a.runDone = 0;
        a.runLen = runLength(next, a.path);
        const used = Math.min(CORNER_MS, budget);
        a.cornerMs -= used;
        budget -= used;
        if (a.cornerMs > 0) return a;
      }
    } else {
      a.pos = {
        x: a.pos.x + Math.sign(next.x - a.pos.x) * step,
        z: a.pos.z + Math.sign(next.z - a.pos.z) * step,
      };
      a.runDone += step;
      a.walked += step;
      budget = 0;
    }
  }
  return a;
}

function lerpTile(a: Tile, b: Tile, t: number): { x: number; z: number } {
  return { x: a.x + (b.x - a.x) * t, z: a.z + (b.z - a.z) * t };
}

function stepActor(sim: StudioSim, actor: SimActor, dt: number, timeMs: number): SimActor {
  if (actor.phase === "hidden") return actor;
  if (reacting(actor, timeMs)) return actor;
  let a: SimActor = actor.reaction ? { ...actor } : actor;
  if (a.reaction) delete a.reaction;
  if (a.pendingJump && !isSeated(a) && a.phase !== "walk" && a.phase !== "exit") {
    a = { ...a, reaction: { kind: "jump", startMs: timeMs, untilMs: timeMs + JUMP_MS } };
    delete a.pendingJump;
    return a;
  }
  const goal = a.goal;
  switch (a.phase) {
    case "walk":
      return walkStep(sim, a, dt);
    case "approach_pause": {
      const phaseMs = a.phaseMs + dt;
      if (phaseMs < APPROACH_PAUSE_MS) return { ...a, phaseMs };
      const nextFacing = goal ? resolveInteractionFacing(goal, a.facing) : a.facing;
      return { ...a, phase: "turn", phaseMs: phaseMs - APPROACH_PAUSE_MS, facing: nextFacing };
    }
    case "turn": {
      const phaseMs = a.phaseMs + dt;
      if (phaseMs < TURN_MS) return { ...a, phaseMs };
      if (goal && !same(goal.tile, goal.approach)) return { ...a, phase: "enter", phaseMs: 0 };
      const entered: SimActor = { ...a, phase: "dwell", phaseMs: 0, dwellUntil: goal ? dwellEnd(a, goal, timeMs) : null };
      return syncCoLocatedFurnitureDwell(sim, entered, timeMs);
    }
    case "enter": {
      if (!goal) return { ...a, phase: "dwell", phaseMs: 0 };
      const phaseMs = a.phaseMs + dt;
      if (phaseMs >= ENTER_MS) {
        const entered: SimActor = { ...a, phase: "dwell", phaseMs: 0, pos: { ...goal.tile }, dwellUntil: dwellEnd(a, goal, timeMs) };
        return syncCoLocatedFurnitureDwell(sim, entered, timeMs);
      }
      return { ...a, phaseMs, pos: lerpTile(goal.approach, goal.tile, easeInOut(phaseMs / ENTER_MS)) };
    }
    case "exit": {
      const from = a.leaving;
      const phaseMs = a.phaseMs + dt;
      if (!from || phaseMs >= ENTER_MS) {
        if (from) {
          const blocker = heldTiles(sim, a.id).get(tileIdx(sim.layout.grid, from.approach));
          if (blocker && blocker.phase === "walk" && atCenter(blocker.pos) && same(roundTile(blocker.pos), from.approach)) {
            return { ...a, phaseMs: ENTER_MS, pos: lerpTile(from.tile, from.approach, 0.92) };
          }
        }
        const out: SimActor = { ...a, leaving: null, phaseMs: 0, pos: from ? { ...from.approach } : roundTile(a.pos), phase: "turn" };
        if (out.pendingJump) {
          out.reaction = { kind: "jump", startMs: timeMs, untilMs: timeMs + JUMP_MS };
          delete out.pendingJump;
        }
        return a.goal ? startWalk(sim, out, a.goal) : { ...out, phase: "hidden" };
      }
      return { ...a, phaseMs, pos: lerpTile(from.tile, from.approach, easeInOut(phaseMs / ENTER_MS)) };
    }
    case "dwell": {
      const phaseMs = a.phaseMs + dt;
      if (a.huddleId || (a.state !== "idle" && a.state !== "waiting") || a.dwellUntil === null || timeMs < a.dwellUntil) {
        return { ...a, phaseMs };
      }
      if (a.goal?.activity === "browse" && isReadingBook(actorSeed(a), phaseMs, 4) && timeMs < a.dwellUntil + 10_000) {
        return { ...a, phaseMs };
      }
      const visits = a.visits + 1;
      const counted: SimActor = { ...a, visits, phaseMs };
      if (timeMs >= (a.chatCooldownUntil ?? 0)) {
        const openHuddle = (sim.huddles ?? []).find(
          (h) =>
            h.members.length >= 2 &&
            h.members.length < HUDDLE_MAX_MEMBERS &&
            (h.phase === "forming" || (h.phase === "chatting" && (h.farewellAtMs ?? 0) - timeMs >= 5000)),
        );
        if (openHuddle && mix(actorSeed(a) ^ hashString(openHuddle.id), visits) % 100 < 45) {
          const joinSlot = findHuddleJoinSlot(sim, openHuddle, a);
          if (joinSlot) {
            openHuddle.members = [...openHuddle.members, a.id];
            openHuddle.slots[a.id] = joinSlot;
            const joined: SimActor = { ...counted, huddleId: openHuddle.id };
            return retarget(sim, joined, chatGoalAt(joinSlot.tile, joinSlot.facing));
          }
        }
      }
      const taken = new Set(
        sim.actors.filter((o) => o.id !== a.id && o.goal?.slotKey).map((o) => o.goal?.slotKey as string),
      );
      const slot = pickIdleSlot(sim.layout, a.id, visits, taken, a.goal?.slotKey ?? null, a.sitFront);
      if (!slot) return { ...counted, dwellUntil: null };
      return retarget(sim, counted, slotGoal(slot, a.sitFront, true));
    }
    default:
      return a;
  }
}

function updateHuddles(sim: StudioSim, timeMs: number): void {
  const prevHuddles = (sim.huddles ?? []).map(cloneHuddle);
  const active: ChatHuddle[] = [];
  const idxOf = (id: string) => sim.actors.findIndex((x) => x.id === id);

  const dissolve = (h: ChatHuddle) => {
    for (const id of h.members) {
      const i = idxOf(id);
      if (i < 0) continue;
      const m = sim.actors[i] as SimActor;
      if (m.huddleId === h.id) {
        const left = leaveHuddle(sim, m, timeMs);
        const clip = clipOf(left, timeMs);
        sim.actors[i] = clip === left.clip ? left : { ...left, clip, clipStart: timeMs };
      }
    }
  };

  for (const h of prevHuddles) {
    const members = h.members.filter((id) => {
      const i = idxOf(id);
      if (i < 0) return false;
      const m = sim.actors[i] as SimActor;
      return (
        m.huddleId === h.id &&
        (m.state === "idle" || m.state === "waiting") &&
        m.phase !== "hidden" &&
        m.goal?.activity === "chat"
      );
    });
    if (members.length < 2) {
      dissolve(h);
      continue;
    }
    h.members = members;
    for (const key of Object.keys(h.slots)) {
      if (!members.includes(key)) delete h.slots[key];
    }

    const arrived: string[] = [];
    for (const id of members) {
      const i = idxOf(id);
      const m = sim.actors[i] as SimActor;
      const slot = h.slots[id];
      if (!slot) continue;
      if (m.phase === "dwell" && same(roundTile(m.pos), slot.tile)) {
        arrived.push(id);
        if (m.facing !== slot.facing || (m.goal && m.goal.facing !== slot.facing)) {
          const locked: SimActor = {
            ...m,
            facing: slot.facing,
            goal: m.goal ? { ...m.goal, facing: slot.facing } : m.goal,
          };
          const clip = clipOf(locked, timeMs);
          sim.actors[i] = clip === locked.clip ? locked : { ...locked, clip, clipStart: timeMs };
        }
      }
    }

    if (h.phase === "forming") {
      const allArrived = arrived.length === members.length;
      const timedOut = timeMs - h.createdMs >= HUDDLE_FORMING_TIMEOUT_MS;
      if (allArrived || (timedOut && arrived.length >= 2)) {
        if (!allArrived) {
          for (const id of members) {
            if (arrived.includes(id)) continue;
            const i = idxOf(id);
            if (i >= 0) {
              const left = leaveHuddle(sim, sim.actors[i] as SimActor, timeMs);
              const clip = clipOf(left, timeMs);
              sim.actors[i] = clip === left.clip ? left : { ...left, clip, clipStart: timeMs };
            }
            delete h.slots[id];
          }
          h.members = arrived;
        }
        const duration = seededIn(hashString(h.id), 300, [HUDDLE_MIN_MS, HUDDLE_MAX_MS]);
        h.phase = "chatting";
        h.chatStartedMs = timeMs;
        h.farewellAtMs = timeMs + duration;
        h.untilMs = h.farewellAtMs + HUDDLE_FAREWELL_MS;
      } else if (timedOut) {
        dissolve(h);
        continue;
      }
    } else if (h.phase === "chatting") {
      const start = h.chatStartedMs ?? h.createdMs;
      const cap = start + HUDDLE_MAX_TOTAL_MS;
      for (const id of arrived) {
        const m = sim.actors[idxOf(id)] as SimActor;
        if (m.phaseMs <= 120 && h.farewellAtMs !== null) {
          const extended = Math.min(cap, Math.max(h.farewellAtMs, timeMs + HUDDLE_JOIN_FLOOR_MS));
          h.farewellAtMs = extended;
          h.untilMs = extended + HUDDLE_FAREWELL_MS;
        }
      }
      if (h.farewellAtMs !== null && timeMs >= h.farewellAtMs) {
        h.phase = "farewell";
      }
    } else if (h.phase === "farewell") {
      if (h.untilMs !== null && timeMs >= h.untilMs) {
        dissolve(h);
        continue;
      }
    }
    active.push(h);
  }

  for (const h of active) {
    if (h.members.length >= HUDDLE_MAX_MEMBERS) continue;
    if (h.phase === "farewell") continue;
    if (h.phase === "chatting" && (h.farewellAtMs ?? 0) - timeMs < 5000) continue;
    for (let i = 0; i < sim.actors.length; i += 1) {
      if (h.members.length >= HUDDLE_MAX_MEMBERS) break;
      const a = sim.actors[i] as SimActor;
      if (!canSocialize(a, timeMs) || a.phase !== "walk" || !atCenter(a.pos)) continue;
      const here = roundTile(a.pos);
      const dist = Math.abs(here.x - h.center.x) + Math.abs(here.z - h.center.z);
      if (dist > 3.5) continue;
      const roll = mix(actorSeed(a) ^ hashString(h.id), a.visits) % 100;
      if (roll >= 70) {
        sim.actors[i] = { ...a, chatCooldownUntil: timeMs + 3500 };
        continue;
      }
      const alreadyAdj = h.members.some((id) => {
        const mt = h.slots[id]?.tile;
        return mt && Math.abs(mt.x - here.x) + Math.abs(mt.z - here.z) === 1;
      });
      const occupied = h.members.some((id) => h.slots[id] && same(h.slots[id]!.tile, here));
      const joinSlot: HuddleSlot | null =
        alreadyAdj && !occupied && !isProtectedWorkApproach(sim, here)
          ? { tile: here, facing: faceToward(here, h.center) }
          : findHuddleJoinSlot(sim, h, a);
      if (!joinSlot) continue;
      h.members = [...h.members, a.id];
      h.slots[a.id] = joinSlot;
      const goal = chatGoalAt(joinSlot.tile, joinSlot.facing);
      const tagged: SimActor = { ...a, huddleId: h.id, visits: a.visits + 1, stuckMs: 0 };
      const joined = same(here, joinSlot.tile)
        ? { ...tagged, goal, leaving: null, path: [], phase: "turn" as const, phaseMs: 0, facing: goal.facing, walked: 0, blockedMs: 0, cornerMs: 0, dwellUntil: null }
        : retarget(sim, tagged, goal);
      const clip = clipOf(joined, timeMs);
      sim.actors[i] = clip === joined.clip ? joined : { ...joined, clip, clipStart: timeMs };
    }
  }

  if (active.length < HUDDLE_MAX_GROUPS) {
    for (let i = 0; i < sim.actors.length && active.length < HUDDLE_MAX_GROUPS; i += 1) {
      const a = sim.actors[i] as SimActor;
      if (!canSocialize(a, timeMs) || a.phase !== "walk" || !atCenter(a.pos)) continue;
      const ta = roundTile(a.pos);
      if (isProtectedWorkApproach(sim, ta)) continue;
      for (let j = i + 1; j < sim.actors.length && active.length < HUDDLE_MAX_GROUPS; j += 1) {
        const b = sim.actors[j] as SimActor;
        if (!canSocialize(b, timeMs) || b.phase !== "walk" || !atCenter(b.pos)) continue;
        const tb = roundTile(b.pos);
        if (same(ta, tb) || isProtectedWorkApproach(sim, tb)) continue;
        const dist = Math.abs(ta.x - tb.x) + Math.abs(ta.z - tb.z);
        if (dist > 2) continue;
        const headOn =
          dist === 1 &&
          ((a.path[0] !== undefined && same(a.path[0], tb)) || (b.path[0] !== undefined && same(b.path[0], ta)));
        const inlineApproaching =
          dist === 2 &&
          (ta.x === tb.x || ta.z === tb.z) &&
          a.facing === faceToward(ta, tb) &&
          b.facing === faceToward(tb, ta);
        if (dist === 2 && !inlineApproaching) continue;
        const pairSeed = hashString(a.id < b.id ? `${a.id}|${b.id}` : `${b.id}|${a.id}`);
        const threshold = headOn ? 80 : dist === 1 ? 55 : 30;
        if (mix(pairSeed, a.visits + b.visits) % 100 >= threshold) {
          sim.actors[i] = { ...a, chatCooldownUntil: timeMs + 3500 };
          break;
        }
        const { slotA, slotB, center } = buildPairFormation(sim, a, ta, b, tb);
        const h: ChatHuddle = {
          id: `huddle:${a.id < b.id ? `${a.id}:${b.id}` : `${b.id}:${a.id}`}:${Math.floor(timeMs)}`,
          phase: "forming",
          center,
          members: [a.id, b.id],
          slots: { [a.id]: slotA, [b.id]: slotB },
          createdMs: timeMs,
          chatStartedMs: null,
          farewellAtMs: null,
          untilMs: null,
        };
        const ga = chatGoalAt(slotA.tile, slotA.facing);
        const gb = chatGoalAt(slotB.tile, slotB.facing);
        const bindActor = (orig: SimActor, posTile: Tile, g: Goal): SimActor => {
          const tagged: SimActor = { ...orig, huddleId: h.id, visits: orig.visits + 1, stuckMs: 0 };
          return same(posTile, g.tile)
            ? { ...tagged, goal: g, leaving: null, path: [], phase: "turn", phaseMs: 0, facing: g.facing, walked: 0, blockedMs: 0, cornerMs: 0, dwellUntil: null }
            : retarget(sim, tagged, g);
        };
        const nextA = bindActor(a, ta, ga);
        const nextB = bindActor(b, tb, gb);
        const clipA = clipOf(nextA, timeMs);
        const clipB = clipOf(nextB, timeMs);
        sim.actors[i] = clipA === nextA.clip ? nextA : { ...nextA, clip: clipA, clipStart: timeMs };
        sim.actors[j] = clipB === nextB.clip ? nextB : { ...nextB, clip: clipB, clipStart: timeMs };
        active.push(h);
        break;
      }
    }
  }

  sim.huddles = active;
}

export function stepStudioSimulation(state: StudioSim, dtMs: number): StudioSim {
  const dt = Math.max(0, Number.isFinite(dtMs) ? dtMs : 0);
  const timeMs = state.timeMs + dt;
  const sim: StudioSim = {
    ...state,
    timeMs,
    actors: [...state.actors],
    huddles: (state.huddles ?? []).map(cloneHuddle),
  };
  for (let i = 0; i < sim.actors.length; i += 1) {
    const moved = stepActor(sim, sim.actors[i] as SimActor, dt, timeMs);
    const clip = clipOf(moved, timeMs);
    sim.actors[i] = clip === moved.clip ? moved : { ...moved, clip, clipStart: timeMs };
  }
  updateHuddles(sim, timeMs);
  return sim;
}

export function activeChatBubble(sim: StudioSim, actor: SimActor): ChatBubbleState | null {
  if (actor.phase !== "dwell" || actor.state === "working" || actor.state === "offline") return null;
  if (actor.huddleId) {
    const h = (sim.huddles ?? []).find((x) => x.id === actor.huddleId);
    if (!h || h.phase === "forming") return null;
    const dwelling = sim.actors
      .filter((m) => m.huddleId === h.id && m.phase === "dwell")
      .sort((a, b) => a.id.localeCompare(b.id));
    if (dwelling.length < 2) return null;
    const side: -1 | 1 = actor.facing === "left" ? -1 : 1;
    if (h.phase === "farewell") {
      const start = h.farewellAtMs ?? sim.timeMs;
      const phase = Math.max(0, Math.min(1, (sim.timeMs - start) / HUDDLE_FAREWELL_MS));
      return { role: "farewell", speaking: true, motif: 1, side, peerCount: dwelling.length, turnPhase: phase };
    }
    const elapsed = Math.max(0, sim.timeMs - (h.chatStartedMs ?? h.createdMs));
    const turn = Math.floor(elapsed / HUDDLE_TURN_MS);
    const turnPhase = (elapsed % HUDDLE_TURN_MS) / HUDDLE_TURN_MS;
    const speakerIdx = turn % dwelling.length;
    const responderIdx = (turn + 1) % dwelling.length;
    const motif = (mix(hashString(h.id), turn) % 4) as 0 | 1 | 2 | 3;
    if (dwelling[speakerIdx]?.id === actor.id) {
      return { role: "speak", speaking: true, motif, side, peerCount: dwelling.length, turnPhase };
    }
    if (dwelling[responderIdx]?.id === actor.id && turnPhase >= 0.52 && turnPhase <= 0.92) {
      const reactMotif = (((motif + 1) % 3) + 1) as 1 | 2 | 3;
      return {
        role: "react",
        speaking: false,
        motif: reactMotif,
        side,
        peerCount: dwelling.length,
        turnPhase: (turnPhase - 0.52) / 0.4,
      };
    }
    return null;
  }
  const slotKey = actor.goal?.slotKey;
  if (!slotKey) return null;
  const slot = sim.layout.slots.find((s) => s.key === slotKey);
  if (!slot || !slot.actions.includes("chat")) return null;
  const groupPrefix = `${slot.placementId}:`;
  const peers = sim.actors
    .filter((m) => m.phase === "dwell" && !m.huddleId && m.goal?.slotKey?.startsWith(groupPrefix))
    .sort((a, b) => a.id.localeCompare(b.id));
  if (peers.length < 2) return null;
  const cycle = Math.max(0, sim.timeMs);
  const turn = Math.floor(cycle / FURNITURE_CHAT_TURN_MS);
  const phase = (cycle % FURNITURE_CHAT_TURN_MS) / FURNITURE_CHAT_TURN_MS;
  const speakerIdx = turn % peers.length;
  const responderIdx = (turn + 1) % peers.length;
  const groupSeed = hashString(`furniture:${slot.placementId}`);
  const motif = (mix(groupSeed, turn) % 4) as 0 | 1 | 2 | 3;
  const side: -1 | 1 = actor.facing === "left" ? -1 : 1;
  if (peers[speakerIdx]?.id === actor.id && phase < 0.78) {
    return { role: "speak", speaking: true, motif, side, peerCount: peers.length, turnPhase: Math.min(1, phase / 0.78) };
  }
  if (peers[responderIdx]?.id === actor.id && phase >= 0.48 && phase <= 0.84) {
    const reactMotif = (((motif + 1) % 3) + 1) as 1 | 2 | 3;
    return { role: "react", speaking: false, motif: reactMotif, side, peerCount: peers.length, turnPhase: (phase - 0.48) / 0.36 };
  }
  return null;
}

export function runStudio(sim: StudioSim, totalMs: number, stepMs = 1000 / 60): StudioSim {
  let s = sim;
  for (let t = 0; t + 1e-6 < totalMs; t += stepMs) s = stepStudioSimulation(s, Math.min(stepMs, totalMs - t));
  return s;
}

export function pokeActor(sim: StudioSim, id: string, kind: ReactionKind = "wave"): StudioSim {
  let changed = false;
  const actors = sim.actors.map((a) => {
    if (a.id !== id || a.state !== "idle" || a.phase !== "dwell" || reacting(a, sim.timeMs)) return a;
    changed = true;
    const until = sim.timeMs + (kind === "wave" ? WAVE_MS : JUMP_MS);
    return { ...a, reaction: { kind, startMs: sim.timeMs, untilMs: until }, clip: kind, clipStart: sim.timeMs };
  });
  return changed ? { ...sim, actors } : sim;
}

function standingClip(facing: Facing): ClipName {
  switch (facing) {
    case "up":
      return "idle_back";
    case "left":
      return "idle_left";
    case "right":
      return "idle_right";
    default:
      return "idle";
  }
}

export function clipOf(actor: SimActor, timeMs: number): ClipName {
  const reaction = reacting(actor, timeMs);
  if (reaction) return reaction.kind;
  switch (actor.phase) {
    case "hidden":
      return "idle";
    case "walk":
      if (actor.blockedMs > 0 || (actor.stuckMs ?? 0) > 0 || actor.cornerMs > 0 || actor.path.length === 0) {
        return standingClip(actor.facing);
      }
      return `walk_${actor.facing}` as ClipName;
    case "approach_pause":
    case "turn":
      return standingClip(actor.facing);
    default: {
      const g = actor.phase === "exit" ? actor.leaving : actor.goal;
      if (!g) return standingClip(actor.facing);
      if (g.sit && (actor.phase === "enter" || actor.phase === "exit")) {
        const progress = actor.phase === "enter" ? easeInOut(actor.phaseMs / ENTER_MS) : 1 - easeInOut(actor.phaseMs / ENTER_MS);
        if (progress < 0.5) return standingClip(actor.facing);
      }
      if (actor.phase === "dwell" && !same(roundTile(actor.pos), g.tile) && atCenter(actor.pos)) return standingClip(actor.facing);
      if (actor.state === "waiting" && actor.phase === "dwell" && g.activity !== "sit_work" && g.activity !== "chat") {
        const reading = g.activity === "browse" && isReadingBook(actorSeed(actor), actor.phaseMs, 4);
        if (!reading && waitingWaveActive(actorSeed(actor), actor.phaseMs)) return "alert";
      }
      const facing = actor.facing;
      switch (g.activity) {
        case "sit_work":
          return actor.state === "working" || actor.phase !== "dwell" ? "sit_work" : "sit_back";
        case "sit_front":
          if (facing === "right") return "sit_right";
          if (facing === "left") return "sit_left";
          if (facing === "up") return "sit_back";
          return "sit_front";
        case "tea_sip":
          return facing === "down" ? "tea_sip" : standingClip(facing);
        case "browse":
          return facing === "up" ? "browse" : standingClip(facing);
        case "gaze":
          return facing === "up" ? "gaze" : standingClip(facing);
        case "alert":
          return "alert";
        default:
          return standingClip(facing);
      }
    }
  }
}

export interface ActorPlacement {
  x: number;
  z: number;
  sink: number;
  sortKey: number;
  seated: boolean;
}

export function actorPlacement(actor: SimActor): ActorPlacement {
  const x = actor.pos.x + 0.5;
  const z = actor.pos.z + 0.5;
  const g = actor.phase === "exit" ? actor.leaving : actor.goal;
  if (!g || !g.sit || !isSeated(actor)) return { x, z, sink: 0, sortKey: z, seated: false };
  let progress = 1;
  if (actor.phase === "enter") progress = easeInOut(actor.phaseMs / ENTER_MS);
  if (actor.phase === "exit") progress = 1 - easeInOut(actor.phaseMs / ENTER_MS);
  const sortKey = progress >= 0.5 && g.seatZ !== null ? g.seatZ : z;
  return { x, z, sink: g.seatDrop * progress, sortKey, seated: progress >= 0.5 };
}

export function actorSeed(actor: Pick<StudioActor, "id">): number {
  return hashString(actor.id);
}
