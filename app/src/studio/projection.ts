export const REF_W = 1536;
export const REF_H = 1024;
export const SHELL_W = 2048;
export const SHELL_BLEED = (SHELL_W - REF_W) / 2;
export const TW = 96;
export const TD = 32;
export const TH = 90.5;
export const Y_H = 384;
export const CHAR_H = 0.2 * REF_H;
export const GRID_COLS = 16;
export const GRID_ROWS = 20;
export const WALL_UNITS = 4;

export interface ScreenPoint {
  x: number;
  y: number;
}

export interface FloorPoint {
  x: number;
  z: number;
}

export function project(x: number, z: number, h = 0): ScreenPoint {
  return { x: x * TW, y: Y_H + z * TD - h * TH };
}

export function unprojectFloor(sx: number, sy: number): FloorPoint {
  return { x: sx / TW, z: (sy - Y_H) / TD };
}

export interface StageTransform {
  s: number;
  ox: number;
  oy: number;
  safeW: number;
  safeH: number;
  viewLeft: number;
  viewRight: number;
}

export function stageTransform(canvasW: number, canvasH: number): StageTransform {
  const w = Number.isFinite(canvasW) && canvasW > 0 ? canvasW : REF_W;
  const h = Number.isFinite(canvasH) && canvasH > 0 ? canvasH : REF_H;
  const s = Math.min(w / REF_W, h / REF_H);
  const safeW = REF_W * s;
  const safeH = REF_H * s;
  const ox = (w - safeW) / 2;
  const oy = (h - safeH) / 2;
  return { s, ox, oy, safeW, safeH, viewLeft: -ox / s, viewRight: (w - ox) / s };
}
