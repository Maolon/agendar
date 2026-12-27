import type { Harness, SpriteLayout, ThemePack } from "../api/types";

export type SheetFormat = SpriteLayout["format"];

export interface SheetRow {
  row: number;
  frames: number;
}

export interface SheetHold {
  row: number;
  col: number;
}

export interface SheetRig {
  idle: SheetRow;
  blinkCol: number | null;
  idleRight: SheetHold | null;
  idleLeft: SheetHold | null;
  back: SheetHold;
  walkLeft: SheetRow;
  walkRight: SheetRow;
  walkUp: SheetRow | null;
  walkDown: SheetRow | null;
  sitWork: SheetRow;
  sitBack: SheetHold;
  sitFront: SheetRow | null;
  sitRight: SheetHold | null;
  sitLeft: SheetHold | null;
  teaSip: SheetRow | null;
  browse: SheetHold;
  gaze: SheetHold;
  alert: SheetRow;
  wave: SheetRow;
  jump: SheetHold;
  nativeJump: SheetRow | null;
}

export interface SheetLayout {
  format: SheetFormat;
  cols: number;
  rows: number;
  cellW: number;
  cellH: number;
  footPad: number;
  rig: SheetRig;
  gaze?: { row: number; perRow: number; sectors: number };
}

export interface SheetCell {
  col: number;
  row: number;
  mirror: boolean;
}

export const GAZE_SECTORS = 16;
export const DEFAULT_FOOT_PAD = 0.06;
export const V2_FRAMES = [8, 8, 8, 8, 8, 6, 6, 6, 6, 4, 6, 6] as const;

interface SheetSize {
  naturalWidth?: number;
  naturalHeight?: number;
  width?: number;
  height?: number;
}

function positiveInt(value: unknown): number | null {
  return typeof value === "number" && Number.isFinite(value) && value >= 1 ? Math.floor(value) : null;
}

function rowOf(row: number, frames: number, cols: number, rows: number): SheetRow {
  return { row: Math.min(row, rows - 1), frames: Math.max(1, Math.min(frames, cols)) };
}

function holdOf(row: number, col: number, cols: number, rows: number): SheetHold {
  return { row: Math.min(row, rows - 1), col: Math.min(col, cols - 1) };
}

function passingCol(row: SheetRow): number {
  return row.frames >= 8 ? 2 : row.frames >= 2 ? 1 : 0;
}

function rigOf(format: SheetFormat, cols: number, rows: number, frames?: readonly number[]): SheetRig {
  const r = (row: number, n: number) => rowOf(row, frames?.[row] ?? n, cols, rows);
  const h = (row: number, col: number) => holdOf(row, col, cols, rows);
  switch (format) {
    case "studio-chibi-v2": {
      const idle = r(0, V2_FRAMES[0]);
      const hasSideIdle = idle.frames >= 8;
      const walkUp = r(2, V2_FRAMES[2]);
      const sitFront = r(6, V2_FRAMES[6]);
      const hasSideSit = sitFront.frames >= 8;
      return {
        idle,
        blinkCol: 2,
        idleRight: hasSideIdle ? h(0, 4) : null,
        idleLeft: hasSideIdle ? h(0, 6) : null,
        back: h(2, passingCol(walkUp)),
        walkDown: r(1, V2_FRAMES[1]),
        walkUp,
        walkRight: r(3, V2_FRAMES[3]),
        walkLeft: r(4, V2_FRAMES[4]),
        sitWork: r(5, V2_FRAMES[5]),
        sitBack: h(5, 0),
        sitFront,
        sitRight: hasSideSit ? h(6, 4) : null,
        sitLeft: hasSideSit ? h(6, 6) : null,
        teaSip: r(7, V2_FRAMES[7]),
        browse: h(8, 0),
        gaze: h(9, 0),
        alert: r(10, V2_FRAMES[10]),
        wave: r(10, V2_FRAMES[10]),
        jump: h(11, 0),
        nativeJump: null,
      };
    }
    case "codex-pet-v1":
    case "codex-pet-v2":
      return {
        idle: r(0, 6),
        blinkCol: null,
        idleRight: null,
        idleLeft: null,
        back: h(0, 0),
        walkRight: r(1, 8),
        walkLeft: r(2, 8),
        walkUp: r(7, 6),
        walkDown: r(7, 6),
        sitWork: r(8, 6),
        sitBack: h(8, 0),
        sitFront: null,
        sitRight: null,
        sitLeft: null,
        teaSip: null,
        browse: h(0, 0),
        gaze: h(0, 0),
        alert: r(6, 6),
        wave: r(3, 4),
        jump: h(4, 0),
        nativeJump: r(4, 5),
      };
    case "studio-chibi-v1":
    default:
      return {
        idle: r(0, 4),
        blinkCol: 2,
        idleRight: null,
        idleLeft: null,
        back: h(3, 0),
        walkRight: r(1, 4),
        walkLeft: r(2, 4),
        walkUp: null,
        walkDown: null,
        sitWork: r(3, 4),
        sitBack: h(3, 0),
        sitFront: null,
        sitRight: null,
        sitLeft: null,
        teaSip: r(5, 4),
        browse: h(3, 0),
        gaze: h(3, 0),
        alert: r(4, 4),
        wave: r(4, 4),
        jump: h(4, 3),
        nativeJump: null,
      };
  }
}

function footPadOf(value: unknown): number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 && value < 0.5 ? value : DEFAULT_FOOT_PAD;
}

function layoutOf(
  format: SheetFormat,
  cols: number,
  rows: number,
  cellW: number,
  cellH: number,
  extra: { footPad?: number; frames?: readonly number[] } = {},
): SheetLayout {
  const frames = extra.frames?.every((n) => Number.isInteger(n) && n >= 1) ? extra.frames : undefined;
  return {
    format,
    cols,
    rows,
    cellW,
    cellH,
    footPad: footPadOf(extra.footPad),
    rig: rigOf(format, cols, rows, frames),
    ...(format === "codex-pet-v2" && rows >= 11 ? { gaze: { row: 9, perRow: 8, sectors: GAZE_SECTORS } } : {}),
  };
}

const TALL_ASPECT = 208 / 192;
const NATIVE_CELL_W = 192;

function nearly(a: number, b: number): boolean {
  return Math.abs(a - b) <= 0.04 * b;
}

const KNOWN_FORMATS: readonly SheetFormat[] = ["studio-chibi-v1", "studio-chibi-v2", "codex-pet-v1", "codex-pet-v2"];

export function resolveSpriteSheetLayout(sheet: SheetSize | null | undefined, explicit?: SpriteLayout | null): SheetLayout | null {
  if (explicit) {
    const cols = positiveInt(explicit.cols);
    const rows = positiveInt(explicit.rows);
    const cellW = positiveInt(explicit.cell_w);
    const cellH = positiveInt(explicit.cell_h);
    if (KNOWN_FORMATS.includes(explicit.format) && cols && rows && cellW && cellH) {
      return layoutOf(explicit.format, cols, rows, cellW, cellH, {
        ...(explicit.foot_pad !== undefined ? { footPad: explicit.foot_pad } : {}),
        ...(explicit.frames ? { frames: explicit.frames } : {}),
      });
    }
  }
  const w = positiveInt(sheet?.naturalWidth) ?? positiveInt(sheet?.width) ?? 0;
  const h = positiveInt(sheet?.naturalHeight) ?? positiveInt(sheet?.height) ?? 0;
  if (w <= 0 || h <= 0) return null;
  if (w % 8 === 0) {
    const cellW = w / 8;
    if (h % 11 === 0 && nearly(h / 11 / cellW, TALL_ASPECT)) return layoutOf("codex-pet-v2", 8, 11, cellW, h / 11);
    if (h % 9 === 0 && nearly(h / 9 / cellW, TALL_ASPECT)) return layoutOf("codex-pet-v1", 8, 9, cellW, h / 9);
  }
  const v2 = w % 8 === 0 && h % 12 === 0 && nearly(h / 12 / (w / 8), TALL_ASPECT);
  const v1 = h >= 600 && w % 4 === 0 && h % 6 === 0;
  if (v2 && (!v1 || Math.abs(w / 8 - NATIVE_CELL_W) <= Math.abs(w / 4 - NATIVE_CELL_W))) {
    return layoutOf("studio-chibi-v2", 8, 12, w / 8, h / 12);
  }
  if (v1) return layoutOf("studio-chibi-v1", 4, 6, w / 4, h / 6);
  return null;
}

export function hasSitFront(layout: SheetLayout | null | undefined): boolean {
  return Boolean(layout?.rig.sitFront);
}

export function gazeSector(dx: number, dy: number, sectors = GAZE_SECTORS): number {
  if (!Number.isFinite(dx) || !Number.isFinite(dy) || (dx === 0 && dy === 0)) return 0;
  const deg = ((Math.atan2(dx, -dy) * 180) / Math.PI + 360) % 360;
  return Math.round(deg / (360 / sectors)) % sectors;
}

export function gazeCell(layout: SheetLayout, sector: number): SheetCell | null {
  if (!layout.gaze || !Number.isFinite(sector)) return null;
  const s = ((Math.floor(sector) % layout.gaze.sectors) + layout.gaze.sectors) % layout.gaze.sectors;
  return { col: s % layout.gaze.perRow, row: layout.gaze.row + Math.floor(s / layout.gaze.perRow), mirror: false };
}

const DATA_URL = /^data:image\/(png|webp);base64,[A-Za-z0-9+/=]+$/;

export function isImageDataUrl(value: unknown): value is string {
  return typeof value === "string" && DATA_URL.test(value);
}

export const CANONICAL_CHARACTERS = ["claude_code", "codex", "gemini", "dsh"] as const;

export function canonicalFor(harness: string | undefined): (typeof CANONICAL_CHARACTERS)[number] {
  switch (harness) {
    case "codex":
      return "codex";
    case "gemini":
    case "agy":
      return "gemini";
    case "dsh":
      return "dsh";
    default:
      return "claude_code";
  }
}

export function spriteKeysFor(character: string, harness?: Harness | string): string[] {
  const keys = [harness, character, canonicalFor(harness ?? character), "default", "fallback"].filter(
    (key): key is string => typeof key === "string" && key.length > 0,
  );
  return [...new Set(keys)];
}

export function packSpriteEntry(
  pack: ThemePack | null | undefined,
  character: string,
  harness?: Harness | string,
): { key: string; url: string; layout?: SpriteLayout } | null {
  const sprites = pack?.sprites;
  if (!sprites) return null;
  for (const key of spriteKeysFor(character, harness)) {
    const url = sprites[key];
    if (isImageDataUrl(url)) {
      const layout = pack?.sprite_layouts?.[key];
      return layout ? { key, url, layout } : { key, url };
    }
  }
  return null;
}
