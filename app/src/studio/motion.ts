import { CHAR_H } from "./projection";
import type { SheetCell, SheetRig, SheetRow } from "./sprites";

export type ClipName =
  | "idle"
  | "idle_back"
  | "idle_left"
  | "idle_right"
  | "walk_left"
  | "walk_right"
  | "walk_up"
  | "walk_down"
  | "sit_work"
  | "sit_back"
  | "sit_front"
  | "sit_left"
  | "sit_right"
  | "tea_sip"
  | "browse"
  | "gaze"
  | "alert"
  | "wave"
  | "jump";

export type ClipMode = "hold" | "loop" | "pingpong" | "once";

export interface ClipFrame {
  col: number;
  ms: number;
}

export const BLINK_MS = 130;
export const BLINK_GAP_MS = 180;
export const BLINK_MIN_MS = 4000;
export const BLINK_MAX_MS = 6000;
export const DOUBLE_BLINK_PCT = 12;
export const BREATH_Y = 0.012;
export const BREATH_X = 0.006;
export const BREATH_MIN_MS = 3600;
export const BREATH_MAX_MS = 4400;
export const SEATED_BREATH = 0.6;
export const SWAY_RAD = (0.5 * Math.PI) / 180;
export const SWAY_MS = 7000;
export const WALK_CYCLE_TILES = 1.2;
export const STEP_TILES = WALK_CYCLE_TILES / 2;
export const STEP_LIFT = 0.012 * CHAR_H;
export const TYPE_FRAME_MS = 170;
export const TYPE_BURST_MS: [number, number] = [2200, 4200];
export const THINK_MS: [number, number] = [900, 2000];
export const TEA_SIP: readonly ClipFrame[] = [
  { col: 0, ms: 1600 },
  { col: 1, ms: 400 },
  { col: 2, ms: 1400 },
  { col: 1, ms: 400 },
  { col: 3, ms: 900 },
];
export const TEA_SIP_SMOOTH: readonly ClipFrame[] = [
  { col: 0, ms: 1450 },
  { col: 1, ms: 150 },
  { col: 2, ms: 250 },
  { col: 3, ms: 150 },
  { col: 4, ms: 1400 },
  { col: 3, ms: 150 },
  { col: 2, ms: 250 },
  { col: 5, ms: 150 },
  { col: 6, ms: 750 },
];
export const TEA_SIP_MS = TEA_SIP.reduce((sum, f) => sum + f.ms, 0);
export const TEA_REPEAT_MS: [number, number] = [14_000, 26_000];
export const WAVE_FRAME_MS = 260;
export const WAVE_COLS = [0, 1, 0, 1] as const;
export const WAVE_FRAME_SMOOTH_MS = 130;
export const WAVE_COLS_SMOOTH = [0, 1, 2, 1, 0, 1, 2, 3] as const;
export const ALERT_HOLD_MS = 1200;
export const ALERT_REPEAT_MS: [number, number] = [7000, 10_000];
export const ALERT_BURST_MS = WAVE_COLS.length * WAVE_FRAME_MS + ALERT_HOLD_MS;
export const WAITING_WAVE_PERIOD_MS: [number, number] = [10_000, 14_000];

export const BROWSE_PAUSE_MS: [number, number] = [1400, 2200];
export const BROWSE_REACH_MS = 520;
export const BROWSE_READ_MS: [number, number] = [5800, 9200];
export const BROWSE_PAGE_MS = 2200;
export const BROWSE_RETURN_MS = 450;
export const WAVE_MS = 1300;
export const JUMP_SQUASH_MS = 120;
export const JUMP_AIR_MS = 420;
export const JUMP_LAND_MS = 120;
export const JUMP_SETTLE_MS = 240;
export const JUMP_MS = JUMP_SQUASH_MS + JUMP_AIR_MS + JUMP_LAND_MS + JUMP_SETTLE_MS;
export const JUMP_PEAK = 0.1 * CHAR_H;
export const JUMP_SQUASH = 0.94;

export function hashString(text: string): number {
  let h = 2166136261;
  for (let i = 0; i < text.length; i += 1) {
    h ^= text.charCodeAt(i);
    h = Math.imul(h, 16777619);
  }
  return h >>> 0;
}

export function mix(seed: number, k: number): number {
  let h = (seed ^ Math.imul(k + 1, 0x9e3779b1)) >>> 0;
  h = Math.imul(h ^ (h >>> 16), 0x85ebca6b) >>> 0;
  h = Math.imul(h ^ (h >>> 13), 0xc2b2ae35) >>> 0;
  return (h ^ (h >>> 16)) >>> 0;
}

export function seededIn(seed: number, k: number, [min, max]: readonly [number, number]): number {
  return min + (mix(seed, k) % (max - min + 1));
}

export interface Breath {
  scaleX: number;
  scaleY: number;
}

export function breathing(seed: number, timeMs: number, seated: boolean): Breath {
  const period = seededIn(seed, 11, [BREATH_MIN_MS, BREATH_MAX_MS]);
  const phase = ((seed % 1000) / 1000) * Math.PI * 2;
  const amp = seated ? SEATED_BREATH : 1;
  const s = Math.sin((2 * Math.PI * timeMs) / period + phase);
  return { scaleX: 1 - BREATH_X * amp * s, scaleY: 1 + BREATH_Y * amp * s };
}

export function microSway(seed: number, timeMs: number): number {
  const phase = ((mix(seed, 3) % 1000) / 1000) * Math.PI * 2;
  return SWAY_RAD * Math.sin((2 * Math.PI * timeMs) / SWAY_MS + phase);
}

export function blinkClosed(seed: number, timeMs: number): boolean {
  const period = seededIn(seed, 21, [BLINK_MIN_MS, BLINK_MAX_MS]);
  const t = Math.max(0, timeMs) + (mix(seed, 22) % period);
  const cycle = Math.floor(t / period);
  const phase = t - cycle * period;
  if (phase < BLINK_MS) return true;
  const double = mix(seed, 100 + cycle) % 100 < DOUBLE_BLINK_PCT;
  return double && phase >= BLINK_MS + BLINK_GAP_MS && phase < 2 * BLINK_MS + BLINK_GAP_MS;
}

export function walkFrame(walked: number, frames: number): number {
  const n = Math.max(1, Math.floor(frames));
  const per = WALK_CYCLE_TILES / n;
  return Math.floor(Math.max(0, walked) / per + 1e-9) % n;
}

export function stepBounce(walked: number): number {
  const p = (Math.max(0, walked) % STEP_TILES) / STEP_TILES;
  return STEP_LIFT * 4 * p * (1 - p);
}

const SUPER = 8;

export function typingCol(seed: number, elapsedMs: number, frames: number): number {
  const n = Math.max(1, frames);
  const cycles: [number, number][] = [];
  let total = 0;
  for (let k = 0; k < SUPER; k += 1) {
    const burst = seededIn(seed, 40 + k, TYPE_BURST_MS);
    const pause = seededIn(seed, 60 + k, THINK_MS);
    cycles.push([burst, pause]);
    total += burst + pause;
  }
  let t = Math.max(0, elapsedMs) % total;
  for (const [burst, pause] of cycles) {
    if (t < burst) {
      if (n === 1) return 0;
      const span = 2 * (n - 1);
      const frameMs = n > 4 ? Math.max(60, Math.round((TYPE_FRAME_MS * 3) / (n - 1))) : TYPE_FRAME_MS;
      const i = Math.floor(t / frameMs) % span;
      return i < n ? i : span - i;
    }
    t -= burst;
    if (t < pause) return 0;
    t -= pause;
  }
  return 0;
}

export function teaSipCol(seed: number, elapsedMs: number, frames = 4): number | null {
  const sequence = frames >= 7 ? TEA_SIP_SMOOTH : TEA_SIP;
  const cycles: number[] = [];
  let total = 0;
  for (let k = 0; k < 4; k += 1) {
    const len = seededIn(seed, 80 + k, TEA_REPEAT_MS);
    cycles.push(len);
    total += len;
  }
  let t = Math.max(0, elapsedMs) % total;
  for (const len of cycles) {
    if (t < len) {
      if (t >= TEA_SIP_MS) return null;
      for (const frame of sequence) {
        if (t < frame.ms) return frame.col;
        t -= frame.ms;
      }
      return null;
    }
    t -= len;
  }
  return null;
}

export function browseCol(seed: number, elapsedMs: number, frames: number): number {
  const n = Math.max(1, frames);
  if (n === 1) return 0;
  let t = Math.max(0, elapsedMs);
  for (let k = 0; k < 16; k += 1) {
    const inspect = seededIn(seed, 75 + k * 4, BROWSE_PAUSE_MS);
    const doublePick = k > 0 && mix(seed, 77 + k * 4) % 100 < 35;
    const extraPickMs = doublePick ? BROWSE_REACH_MS + 700 : 0;
    const readMs = n >= 3 ? seededIn(seed, 76 + k * 4, BROWSE_READ_MS) : 0;
    const returnMs = n >= 3 ? BROWSE_RETURN_MS : 0;
    const total = inspect + extraPickMs + BROWSE_REACH_MS + readMs + returnMs;
    if (t >= total && k < 15) {
      t -= total;
      continue;
    }
    if (t >= total) t = t % total;
    if (t < inspect) return 0;
    t -= inspect;
    if (doublePick) {
      if (t < BROWSE_REACH_MS) return 1;
      t -= BROWSE_REACH_MS;
      if (t < 700) return 0;
      t -= 700;
    }
    if (t < BROWSE_REACH_MS) return 1;
    t -= BROWSE_REACH_MS;
    if (n >= 3 && t < readMs) {
      if (n >= 4) return Math.floor(t / BROWSE_PAGE_MS) % 2 === 0 ? 2 : 3;
      return 2;
    }
    t -= readMs;
    if (n >= 3 && t < returnMs) return 1;
    return 0;
  }
  return 0;
}

export function isReadingBook(seed: number, elapsedMs: number, frames = 4): boolean {
  return browseCol(seed, elapsedMs, frames) >= 2;
}

export function waitingWaveActive(seed: number, dwellMs: number): boolean {
  const period = seededIn(seed, 95, WAITING_WAVE_PERIOD_MS);
  const t = Math.max(0, dwellMs) % period;
  return t >= period - ALERT_BURST_MS;
}

export function alertCol(seed: number, elapsedMs: number, frames = 4): number | null {
  const smooth = frames >= 5;
  const cols = smooth ? WAVE_COLS_SMOOTH : WAVE_COLS;
  const frameMs = smooth ? WAVE_FRAME_SMOOTH_MS : WAVE_FRAME_MS;
  const holdCol = smooth ? 4 : 2;
  const repeat = seededIn(seed, 90, ALERT_REPEAT_MS);
  const t = Math.max(0, elapsedMs) % repeat;
  const waveMs = cols.length * frameMs;
  if (t < waveMs) return cols[Math.floor(t / frameMs)] as number;
  if (t < waveMs + ALERT_HOLD_MS) return holdCol;
  return null;
}

export function waveCol(elapsedMs: number, frames = 4): number {
  const smooth = frames >= 5;
  const cols = smooth ? WAVE_COLS_SMOOTH : WAVE_COLS;
  const frameMs = smooth ? WAVE_FRAME_SMOOTH_MS : WAVE_FRAME_MS;
  const holdCol = smooth ? 4 : 2;
  const t = Math.max(0, elapsedMs);
  const waveMs = cols.length * frameMs;
  return t < waveMs ? (cols[Math.floor(t / frameMs)] as number) : holdCol;
}

export function jumpMotion(elapsedMs: number): { scaleY: number; lift: number } {
  const t = Math.max(0, elapsedMs);
  if (t < JUMP_SQUASH_MS) return { scaleY: JUMP_SQUASH, lift: 0 };
  if (t < JUMP_SQUASH_MS + JUMP_AIR_MS) {
    const p = (t - JUMP_SQUASH_MS) / JUMP_AIR_MS;
    return { scaleY: 1, lift: JUMP_PEAK * 4 * p * (1 - p) };
  }
  if (t < JUMP_SQUASH_MS + JUMP_AIR_MS + JUMP_LAND_MS) return { scaleY: JUMP_SQUASH, lift: 0 };
  if (t < JUMP_MS) {
    const p = (t - JUMP_SQUASH_MS - JUMP_AIR_MS - JUMP_LAND_MS) / JUMP_SETTLE_MS;
    return { scaleY: JUMP_SQUASH + (1 - JUMP_SQUASH) * p, lift: 0 };
  }
  return { scaleY: 1, lift: 0 };
}

export interface MotionInput {
  seed: number;
  clip: ClipName;
  clipMs: number;
  timeMs: number;
  walked: number;
  seated: boolean;
}

export interface ActorPose {
  cell: SheetCell;
  scaleX: number;
  scaleY: number;
  rotate: number;
  lift: number;
}

const WALKS: readonly ClipName[] = ["walk_left", "walk_right", "walk_up", "walk_down"];

export function isWalkClip(clip: ClipName): boolean {
  return WALKS.includes(clip);
}

export function microPose(m: MotionInput, still: boolean): Omit<ActorPose, "cell"> {
  if (still) return { scaleX: 1, scaleY: 1, rotate: 0, lift: 0 };
  if (isWalkClip(m.clip)) return { scaleX: 1, scaleY: 1, rotate: 0, lift: stepBounce(m.walked) };
  if (m.clip === "jump") {
    const j = jumpMotion(m.clipMs);
    return { scaleX: 1 + (1 - j.scaleY) * 0.5, scaleY: j.scaleY, rotate: 0, lift: j.lift };
  }
  const breath = breathing(m.seed, m.timeMs, m.seated);
  const sway =
    m.clip === "idle" ||
    m.clip === "idle_back" ||
    m.clip === "idle_left" ||
    m.clip === "idle_right" ||
    m.clip === "browse" ||
    m.clip === "gaze" ||
    m.clip === "tea_sip"
      ? microSway(m.seed, m.timeMs)
      : 0;
  return { ...breath, rotate: sway, lift: 0 };
}

function cellOf(row: SheetRow | { row: number; col: number }, col: number): SheetCell {
  return { row: row.row, col, mirror: false };
}

function idleCell(rig: SheetRig, m: MotionInput): SheetCell {
  const closed = rig.blinkCol !== null && blinkClosed(m.seed, m.timeMs);
  return cellOf(rig.idle, closed ? (rig.blinkCol as number) : 0);
}

function passingCol(row: SheetRow): number {
  return row.frames >= 8 ? 2 : row.frames >= 2 ? 1 : 0;
}

export function actorPose(rig: SheetRig, m: MotionInput, still: boolean): ActorPose {
  const micro = microPose(m, still);
  const neutral = (cell: SheetCell): ActorPose => ({ cell, ...micro });
  switch (m.clip) {
    case "walk_left":
    case "walk_right": {
      const row = m.clip === "walk_left" ? rig.walkLeft : rig.walkRight;
      return neutral(cellOf(row, still ? passingCol(row) : walkFrame(m.walked, row.frames)));
    }
    case "walk_up":
      return rig.walkUp ? neutral(cellOf(rig.walkUp, still ? passingCol(rig.walkUp) : walkFrame(m.walked, rig.walkUp.frames))) : neutral(cellOf(rig.back, rig.back.col));
    case "walk_down":
      return rig.walkDown
        ? neutral(cellOf(rig.walkDown, still ? passingCol(rig.walkDown) : walkFrame(m.walked, rig.walkDown.frames)))
        : neutral(cellOf(rig.idle, 0));
    case "idle_back":
      return neutral(cellOf(rig.back, rig.back.col));
    case "idle_left":
      if (rig.idleLeft) {
        const blink = !still && rig.blinkCol !== null && blinkClosed(m.seed, m.timeMs);
        return neutral(cellOf(rig.idleLeft, blink ? Math.min(rig.idleLeft.col + 1, rig.idle.frames - 1) : rig.idleLeft.col));
      }
      return neutral(cellOf(rig.walkLeft, passingCol(rig.walkLeft)));
    case "idle_right":
      if (rig.idleRight) {
        const blink = !still && rig.blinkCol !== null && blinkClosed(m.seed, m.timeMs);
        return neutral(cellOf(rig.idleRight, blink ? Math.min(rig.idleRight.col + 1, rig.idle.frames - 1) : rig.idleRight.col));
      }
      return neutral(cellOf(rig.walkRight, passingCol(rig.walkRight)));
    case "sit_work":
      return neutral(cellOf(rig.sitWork, still ? 0 : typingCol(m.seed, m.clipMs, rig.sitWork.frames)));
    case "sit_back":
      return neutral(cellOf(rig.sitBack, rig.sitBack.col));
    case "sit_front":
      return rig.sitFront
        ? neutral(cellOf(rig.sitFront, !still && rig.blinkCol !== null && blinkClosed(m.seed, m.timeMs) ? Math.min(2, rig.sitFront.frames - 1) : 0))
        : neutral(still ? cellOf(rig.idle, 0) : idleCell(rig, m));
    case "sit_right":
      if (rig.sitRight) {
        const blink = !still && rig.blinkCol !== null && blinkClosed(m.seed, m.timeMs);
        return neutral(cellOf(rig.sitRight, blink ? Math.min(rig.sitRight.col + 1, (rig.sitFront?.frames ?? 8) - 1) : rig.sitRight.col));
      }
      return neutral(cellOf(rig.walkRight, passingCol(rig.walkRight)));
    case "sit_left":
      if (rig.sitLeft) {
        const blink = !still && rig.blinkCol !== null && blinkClosed(m.seed, m.timeMs);
        return neutral(cellOf(rig.sitLeft, blink ? Math.min(rig.sitLeft.col + 1, (rig.sitFront?.frames ?? 8) - 1) : rig.sitLeft.col));
      }
      return neutral(cellOf(rig.walkLeft, passingCol(rig.walkLeft)));
    case "tea_sip": {
      const col = still ? 0 : teaSipCol(m.seed, m.clipMs, rig.teaSip?.frames ?? 4);
      if (rig.teaSip && col !== null) return neutral(cellOf(rig.teaSip, Math.min(col, rig.teaSip.frames - 1)));
      return neutral(still ? cellOf(rig.idle, 0) : idleCell(rig, m));
    }
    case "browse": {
      if (still) return neutral(cellOf(rig.browse, rig.browse.col));
      const frames = rig.browse.row === rig.sitWork.row ? rig.sitWork.frames : 4;
      const col = Math.min(frames - 1, Math.max(rig.browse.col, browseCol(m.seed, m.clipMs, frames)));
      return neutral(cellOf(rig.browse, col));
    }
    case "gaze":
      return neutral(cellOf(rig.gaze, rig.gaze.col));
    case "alert": {
      const holdCol = rig.alert.frames >= 5 ? 4 : 2;
      const col = still ? holdCol : alertCol(m.seed, m.clipMs, rig.alert.frames);
      if (col === null) return neutral(idleCell(rig, m));
      return neutral(cellOf(rig.alert, Math.min(col, rig.alert.frames - 1)));
    }
    case "wave": {
      const holdCol = rig.wave.frames >= 5 ? 4 : 2;
      return neutral(cellOf(rig.wave, Math.min(still ? holdCol : waveCol(m.clipMs, rig.wave.frames), rig.wave.frames - 1)));
    }
    case "jump": {
      if (rig.nativeJump) {
        const n = rig.nativeJump.frames;
        const col = still ? 0 : Math.min(n - 1, Math.floor((m.clipMs / JUMP_MS) * n));
        return { cell: cellOf(rig.nativeJump, col), scaleX: 1, scaleY: 1, rotate: 0, lift: 0 };
      }
      return neutral(cellOf(rig.jump, rig.jump.col));
    }
    case "idle":
    default:
      return neutral(still ? cellOf(rig.idle, 0) : idleCell(rig, m));
  }
}
