import type { RoomProp } from "../api/types";
import type { Character } from "./fsm";
import { CELL_BLOCKED, CELL_LOW, CELL_SEAT, type Tile } from "./grid";
import type { ResolvedLayout, ResolvedPart } from "./layout";
import type { ActorPose } from "./motion";
import { CHAR_H, project, REF_H, REF_W, SHELL_BLEED, SHELL_W, TD, TH, TW, WALL_UNITS, Y_H } from "./projection";
import type { Lighting, Spotlight } from "./scene";
import type { SheetCell, SheetLayout } from "./sprites";

type Ctx = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;

const images = new Map<string, HTMLImageElement | "error">();
const listeners = new Set<() => void>();

export function onImageLoad(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function loadImage(url: string | null | undefined): HTMLImageElement | null {
  if (!url || typeof Image === "undefined") return null;
  const hit = images.get(url);
  if (hit === "error") return null;
  if (hit) return hit.complete && hit.naturalWidth > 0 ? hit : null;
  const img = new Image();
  img.onerror = () => images.set(url, "error");
  img.onload = () => listeners.forEach((fn) => fn());
  img.src = url;
  images.set(url, img);
  return null;
}

export const SALON = {
  oak: "#c58e5a",
  oakHi: "#d9a873",
  oakLo: "#9a6a3e",
  walnut: "#6b4329",
  walnutLo: "#4a2c1a",
  ivory: "#f4ead8",
  brass: "#c9a45c",
  brassHi: "#f1d595",
  brassLo: "#8c6a2e",
  amber: "#ffc77a",
  pearl: "#eef1f7",
  silver: "#c9cfdb",
  celadon: "#bfe3d6",
  indigo: "#2c3470",
  lavender: "#b9a6ff",
  starGold: "#f7d05c",
  navy: "#1d2a4f",
  tile: "#f7f9fc",
  seaGlass: "#7cb8fa",
  ink: "#2b2018",
  leaf: "#5f9a52",
  leafHi: "#86bd6f",
  terracotta: "#c9755a",
  rose: "#e7b7a8",
} as const;

type Swatch = keyof typeof SALON;

function hexRgb(hex: string): [number, number, number] {
  const h = hex.replace("#", "");
  return [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16)];
}

export function mixHex(a: string, b: string, t: number): string {
  const [ar, ag, ab] = hexRgb(a);
  const [br, bg, bb] = hexRgb(b);
  const c = (x: number, y: number) => Math.round(x + (y - x) * t).toString(16).padStart(2, "0");
  return `#${c(ar, br)}${c(ag, bg)}${c(ab, bb)}`;
}

const NIGHT_SHADE = "#1a1d3a";

export function tone(swatch: Swatch | string, lighting: Lighting, amount = 0.42): string {
  const hex = swatch in SALON ? SALON[swatch as Swatch] : swatch;
  return lighting === "night" ? mixHex(hex, NIGHT_SHADE, amount) : hex;
}

function shade(hex: string, t: number): string {
  return t >= 0 ? mixHex(hex, "#ffffff", t) : mixHex(hex, "#000000", -t);
}

function y(z: number, h = 0): number {
  return Y_H + z * TD - h * TH;
}

function rect(ctx: Ctx, x: number, top: number, w: number, h: number, fill: string) {
  ctx.fillStyle = fill;
  ctx.fillRect(x, top, w, h);
}

function roundRect(ctx: Ctx, x: number, top: number, w: number, h: number, r: number) {
  ctx.beginPath();
  if (typeof ctx.roundRect === "function") ctx.roundRect(x, top, w, h, r);
  else ctx.rect(x, top, w, h);
}

function ellipse(ctx: Ctx, cx: number, cy: number, rx: number, ry: number, fill: string) {
  ctx.fillStyle = fill;
  ctx.beginPath();
  ctx.ellipse(cx, cy, Math.max(0.1, rx), Math.max(0.1, ry), 0, 0, Math.PI * 2);
  ctx.fill();
}

function linear(ctx: Ctx, x0: number, y0: number, x1: number, y1: number, stops: [number, string][]): CanvasGradient | string {
  const g = typeof ctx.createLinearGradient === "function" ? ctx.createLinearGradient(x0, y0, x1, y1) : null;
  if (!g || typeof g.addColorStop !== "function") return stops[0]?.[1] ?? "#000";
  for (const [at, color] of stops) g.addColorStop(at, color);
  return g;
}

function radial(ctx: Ctx, cx: number, cy: number, r: number, stops: [number, string][]): CanvasGradient | string {
  const g = typeof ctx.createRadialGradient === "function" ? ctx.createRadialGradient(cx, cy, 0, cx, cy, r) : null;
  if (!g || typeof g.addColorStop !== "function") return stops[0]?.[1] ?? "#000";
  for (const [at, color] of stops) g.addColorStop(at, color);
  return g;
}

function floorGlow(ctx: Ctx, cx: number, cy: number, rx: number, inner: string, outer: string) {
  ctx.save();
  ctx.translate(cx, cy);
  ctx.scale(1, 1 / 3);
  ctx.fillStyle = radial(ctx, 0, 0, rx, [
    [0, inner],
    [1, outer],
  ]);
  ctx.beginPath();
  ctx.arc(0, 0, rx, 0, Math.PI * 2);
  ctx.fill();
  ctx.restore();
}

function box(ctx: Ctx, x0: number, x1: number, zBack: number, zFront: number, h0: number, h1: number, top: string, front: string) {
  const left = x0 * TW;
  const width = (x1 - x0) * TW;
  const topY = y(zBack, h1);
  const frontY = y(zFront, h1);
  if (zFront > zBack) rect(ctx, left, topY, width, frontY - topY, top);
  rect(ctx, left, frontY, width, y(zFront, h0) - frontY, front);
}

export const SHADOW_ALPHA: Record<Lighting, number> = { day: 0.22, night: 0.3 };

export function drawContactShadow(ctx: Ctx, s: Spotlight, lighting: Lighting, scale = 1) {
  ellipse(ctx, s.cx, s.cy, s.rx * scale, s.ry * scale, `rgba(60, 36, 20, ${SHADOW_ALPHA[lighting]})`);
}

export function actorShadow(feetX: number, feetY: number): Spotlight {
  const rx = 0.34 * TW;
  return { cx: feetX + 0.08 * TW, cy: feetY + 0.15 * TD, rx, ry: rx / 3 };
}

export interface ShellView {
  left: number;
  right: number;
}

export const SALON_WINDOWS = [
  { cx: 288, w: 192 },
  { cx: 768, w: 288 },
  { cx: 1248, w: 192 },
] as const;
const WINDOW_TOP = 74;
const WINDOW_SILL = 286;
const WAINSCOT_UNITS = 0.9;
const CORNICE = 22;

function stars(seed: number, count: number, x0: number, x1: number, y0: number, y1: number) {
  const out: { x: number; y: number; r: number }[] = [];
  let h = seed >>> 0;
  for (let i = 0; i < count; i += 1) {
    h = Math.imul(h ^ (h >>> 15), 2246822507) >>> 0;
    const a = (h % 10_000) / 10_000;
    h = Math.imul(h ^ (h >>> 13), 3266489909) >>> 0;
    const b = (h % 10_000) / 10_000;
    out.push({ x: x0 + a * (x1 - x0), y: y0 + b * (y1 - y0), r: 0.8 + ((h >>> 8) % 100) / 60 });
  }
  return out;
}

function archPath(ctx: Ctx, x: number, top: number, w: number, bottom: number) {
  const r = w / 2;
  ctx.beginPath();
  ctx.moveTo(x, bottom);
  ctx.lineTo(x, top + r);
  ctx.arc(x + r, top + r, r, Math.PI, 0);
  ctx.lineTo(x + w, bottom);
  ctx.closePath();
}

function drawWindow(ctx: Ctx, cx: number, w: number, lighting: Lighting, index: number) {
  const x = cx - w / 2;
  ctx.fillStyle = tone("oakLo", lighting, 0.3);
  archPath(ctx, x - 10, WINDOW_TOP - 10, w + 20, WINDOW_SILL + 8);
  ctx.fill();
  ctx.fillStyle =
    lighting === "day"
      ? linear(ctx, 0, WINDOW_TOP, 0, WINDOW_SILL, [
          [0, "#9fd3f0"],
          [0.65, "#d8eef6"],
          [1, "#fff1cf"],
        ])
      : linear(ctx, 0, WINDOW_TOP, 0, WINDOW_SILL, [
          [0, "#111538"],
          [0.7, SALON.indigo],
          [1, "#4a3f86"],
        ]);
  archPath(ctx, x, WINDOW_TOP, w, WINDOW_SILL);
  ctx.fill();
  ctx.save();
  archPath(ctx, x, WINDOW_TOP, w, WINDOW_SILL);
  if (typeof ctx.clip === "function") ctx.clip();
  if (lighting === "day") {
    ellipse(ctx, x + w * 0.3, WINDOW_TOP + 120, w * 0.22, 14, "rgba(255,255,255,0.75)");
    ellipse(ctx, x + w * 0.62, WINDOW_TOP + 150, w * 0.18, 10, "rgba(255,255,255,0.6)");
  } else {
    for (const s of stars(7919 * (index + 1), 26, x, x + w, WINDOW_TOP, WINDOW_SILL - 30)) {
      ellipse(ctx, s.x, s.y, s.r, s.r, index === 2 && s.r > 1.9 ? SALON.starGold : "rgba(255,248,224,0.9)");
    }
    if (index === 2) {
      ellipse(ctx, x + w * 0.68, WINDOW_TOP + 70, 18, 18, "#fdf3c8");
      ellipse(ctx, x + w * 0.68 + 7, WINDOW_TOP + 64, 15, 15, "#252a5e");
    }
  }
  ctx.restore();
  const bar = tone("ivory", lighting, 0.5);
  rect(ctx, cx - 3, WINDOW_TOP + 4, 6, WINDOW_SILL - WINDOW_TOP - 4, bar);
  rect(ctx, x, WINDOW_TOP + w / 2 + 6, w, 5, bar);
  rect(ctx, x, (WINDOW_TOP + w / 2 + WINDOW_SILL) / 2 + 10, w, 5, bar);
  rect(ctx, x - 16, WINDOW_SILL + 6, w + 32, 10, tone("oakHi", lighting, 0.35));
  rect(ctx, x - 16, WINDOW_SILL + 16, w + 32, 4, tone("brass", lighting, 0.35));
}

function drawSconce(ctx: Ctx, cx: number, lighting: Lighting) {
  const cy = 196;
  if (lighting === "night") {
    ctx.fillStyle = radial(ctx, cx, cy, 110, [
      [0, "rgba(255,199,122,0.42)"],
      [1, "rgba(255,199,122,0)"],
    ]);
    ctx.fillRect(cx - 110, cy - 110, 220, 220);
  }
  roundRect(ctx, cx - 9, cy - 4, 18, 34, 5);
  ctx.fillStyle = tone("brass", lighting, 0.25);
  ctx.fill();
  roundRect(ctx, cx - 13, cy - 26, 26, 24, 9);
  ctx.fillStyle = lighting === "night" ? "#ffe2a8" : "#f6ecd6";
  ctx.fill();
}

function drawCurtain(ctx: Ctx, x: number, w: number, lighting: Lighting) {
  const top = CORNICE;
  const bottom = y(0) - 2;
  const base = tone("#8e3f4f", lighting, 0.35);
  rect(ctx, x, top, w, bottom - top, base);
  for (let i = 0; i < 4; i += 1) rect(ctx, x + (i + 0.5) * (w / 4) - 3, top, 6, bottom - top, shade(base, i % 2 ? 0.12 : -0.12));
  rect(ctx, x - 4, top, w + 8, 10, tone("brass", lighting, 0.3));
}

export function drawSalonShell(ctx: Ctx, lighting: Lighting, view: ShellView) {
  const left = Math.min(-SHELL_BLEED, Math.floor(view.left / TW) * TW - TW);
  const right = Math.max(REF_W + SHELL_BLEED, Math.ceil(view.right / TW) * TW + TW);
  const width = right - left;
  const wallTop = y(0, WALL_UNITS);
  ctx.fillStyle =
    lighting === "day"
      ? linear(ctx, 0, 0, 0, Y_H, [
          [0, "#efe2c9"],
          [1, SALON.ivory],
        ])
      : linear(ctx, 0, 0, 0, Y_H, [
          [0, "#23264f"],
          [1, "#3a3866"],
        ]);
  ctx.fillRect(left, 0, width, Y_H);
  rect(ctx, left, 0, width, Math.max(CORNICE, wallTop), tone("oakLo", lighting, 0.35));
  rect(ctx, left, Math.max(CORNICE, wallTop) - 4, width, 4, tone("brass", lighting, 0.3));
  for (let x = Math.ceil(left / (TW * 4)) * TW * 4; x <= right; x += TW * 4) {
    if (SALON_WINDOWS.some((w) => Math.abs(w.cx - x) < w.w / 2 + 24)) continue;
    rect(ctx, x - 10, CORNICE, 20, Y_H - CORNICE, tone("#eadcc0", lighting, 0.4));
    rect(ctx, x - 14, CORNICE, 28, 8, tone("oakHi", lighting, 0.35));
  }
  SALON_WINDOWS.forEach((w, i) => drawWindow(ctx, w.cx, w.w, lighting, i));
  for (const cx of [528, 1008]) drawSconce(ctx, cx, lighting);
  drawCurtain(ctx, -6, 54, lighting);
  drawCurtain(ctx, REF_W - 48, 54, lighting);
  const wainTop = y(0, WAINSCOT_UNITS);
  rect(ctx, left, wainTop, width, Y_H - wainTop, tone("oak", lighting));
  for (let x = Math.floor(left / TW) * TW; x < right; x += TW) {
    rect(ctx, x + 10, wainTop + 12, TW - 20, Y_H - wainTop - 26, tone("oakHi", lighting, 0.4));
    rect(ctx, x - 2, wainTop, 4, Y_H - wainTop, tone("oakLo", lighting, 0.4));
  }
  rect(ctx, left, wainTop - 6, width, 8, tone("brass", lighting, 0.3));
  rect(ctx, left, Y_H - 9, width, 9, tone("walnut", lighting, 0.3));
  ctx.fillStyle =
    lighting === "day"
      ? linear(ctx, 0, Y_H, 0, REF_H, [
          [0, "#b98452"],
          [1, "#d29d66"],
        ])
      : linear(ctx, 0, Y_H, 0, REF_H, [
          [0, "#3b2c2a"],
          [1, "#5a4033"],
        ]);
  ctx.fillRect(left, Y_H, width, REF_H - Y_H + 2);
  const col0 = Math.floor(left / TW);
  for (let c = col0; c * TW < right; c += 1) {
    const x = c * TW;
    const variant = ((c * 2654435761) >>> 0) % 3;
    if (variant !== 0) {
      ctx.fillStyle = variant === 1 ? "rgba(255, 235, 200, 0.07)" : "rgba(60, 30, 10, 0.06)";
      ctx.fillRect(x, Y_H, TW, REF_H - Y_H + 2);
    }
    rect(ctx, x - 1, Y_H, 2, REF_H - Y_H + 2, lighting === "day" ? "rgba(92, 54, 26, 0.34)" : "rgba(10, 6, 20, 0.45)");
    const offset = (((c * 7) % 5) + 5) % 5;
    for (let z = offset * 1.3 + 1; z < 20; z += 6.5) {
      rect(ctx, x + 1, y(z) - 1, TW - 2, 2, lighting === "day" ? "rgba(92, 54, 26, 0.22)" : "rgba(10, 6, 20, 0.35)");
    }
  }
  if (lighting === "day") {
    for (const w of SALON_WINDOWS) floorGlow(ctx, w.cx + w.w * 0.55, Y_H + 150, w.w * 1.4, "rgba(255, 214, 140, 0.30)", "rgba(255, 214, 140, 0)");
  } else {
    for (const cx of [528, 1008]) floorGlow(ctx, cx, Y_H + 40, 260, "rgba(255,199,122,0.16)", "rgba(255,199,122,0)");
  }
  rect(ctx, left, REF_H, width, SHELL_W, lighting === "day" ? "#d29d66" : "#5a4033");
}

const WING_TILE_W = 192;

export function drawShellImage(ctx: Ctx, img: CanvasImageSource, view: ShellView, lighting: Lighting) {
  const leftBound = Math.min(-SHELL_BLEED, view.left - TW);
  const rightBound = Math.max(REF_W + SHELL_BLEED, view.right + TW);
  rect(ctx, leftBound, 0, rightBound - leftBound, Y_H, lighting === "day" ? SALON.ivory : "#2c3470");
  rect(ctx, leftBound, Y_H, rightBound - leftBound, REF_H * 2, lighting === "day" ? "#c9935e" : "#5a4033");
  ctx.imageSmoothingEnabled = true;
  if ("imageSmoothingQuality" in ctx) ctx.imageSmoothingQuality = "high";

  const srcW = (img as { naturalWidth?: number; width?: number }).naturalWidth || (img as { width?: number }).width || 0;
  const srcH = (img as { naturalHeight?: number; height?: number }).naturalHeight || (img as { height?: number }).height || 0;
  const canTile = srcW >= WING_TILE_W * 2 && srcH > 0;

  if (canTile) {
    const srcStripW = Math.min(WING_TILE_W, Math.floor(srcW * 0.12));
    const destTileW = (srcStripW / srcW) * SHELL_W;

    const roomLeft = -SHELL_BLEED;
    if (leftBound < roomLeft) {
      let x = roomLeft;
      let flip = true;
      while (x > leftBound) {
        const dx = x - destTileW;
        ctx.save();
        if (flip) {
          ctx.translate(x, 0);
          ctx.scale(-1, 1);
          ctx.drawImage(img, 0, 0, srcStripW, srcH, 0, 0, destTileW + 0.5, REF_H);
        } else {
          ctx.drawImage(img, 0, 0, srcStripW, srcH, dx, 0, destTileW + 0.5, REF_H);
        }
        ctx.restore();
        x = dx;
        flip = !flip;
      }
      const vigL = linear(ctx, leftBound, 0, roomLeft, 0, [
        [0, lighting === "night" ? "rgba(12, 14, 30, 0.34)" : "rgba(56, 36, 18, 0.12)"],
        [1, "rgba(12, 14, 30, 0)"],
      ]);
      ctx.fillStyle = vigL;
      ctx.fillRect(leftBound, 0, roomLeft - leftBound, REF_H);
    }

    const roomRight = REF_W + SHELL_BLEED;
    if (rightBound > roomRight) {
      let x = roomRight;
      let flip = true;
      while (x < rightBound) {
        ctx.save();
        if (flip) {
          ctx.translate(x + destTileW, 0);
          ctx.scale(-1, 1);
          ctx.drawImage(img, srcW - srcStripW, 0, srcStripW, srcH, 0, 0, destTileW + 0.5, REF_H);
        } else {
          ctx.drawImage(img, srcW - srcStripW, 0, srcStripW, srcH, x, 0, destTileW + 0.5, REF_H);
        }
        ctx.restore();
        x += destTileW;
        flip = !flip;
      }
      const vigR = linear(ctx, roomRight, 0, rightBound, 0, [
        [0, "rgba(12, 14, 30, 0)"],
        [1, lighting === "night" ? "rgba(12, 14, 30, 0.34)" : "rgba(56, 36, 18, 0.12)"],
      ]);
      ctx.fillStyle = vigR;
      ctx.fillRect(roomRight, 0, rightBound - roomRight, REF_H);
    }
  }

  ctx.drawImage(img, -SHELL_BLEED, 0, SHELL_W, REF_H);
}

export type ScreenState = "off" | "working" | "waiting";

export interface PartPaint {
  lighting: Lighting;
  timeMs: number;
  still: boolean;
  screen?: ScreenState;
  gold?: boolean;
  seed?: number;
}

export function deskScreenRect(ox: number, oz: number): { x: number; y: number; w: number; h: number } {
  const top = y(oz - 0.75, 2.28);
  const bottom = y(oz - 0.75, 1.52);
  return { x: (ox - 0.56) * TW, y: top, w: 1.12 * TW, h: bottom - top };
}

export function drawScreenGlow(ctx: Ctx, r: { x: number; y: number; w: number; h: number }, state: ScreenState, timeMs: number, still: boolean, seed = 0) {
  if (state === "off") {
    rect(ctx, r.x, r.y, r.w, r.h, "#2a3040");
    rect(ctx, r.x + r.w * 0.08, r.y + r.h * 0.12, r.w * 0.22, r.h * 0.08, "rgba(255,255,255,0.08)");
    return;
  }
  const toneColor = state === "working" ? "#7ff0b0" : "#ffc35a";
  ctx.save();
  ctx.fillStyle = state === "working" ? "rgba(18, 52, 40, 0.96)" : "rgba(64, 42, 12, 0.96)";
  ctx.shadowColor = toneColor;
  ctx.shadowBlur = still ? 6 : 10 + 3 * Math.sin(timeMs / 600);
  ctx.fillRect(r.x, r.y, r.w, r.h);
  ctx.shadowBlur = 0;
  ctx.fillStyle = toneColor;
  const lines = 5;
  const shift = still ? 0 : Math.floor(timeMs / 420);
  for (let line = 0; line < lines; line += 1) {
    const k = (line * 7 + (shift + seed) * 5) % 11;
    const len = (0.25 + k / 16) * (r.w - 10);
    ctx.globalAlpha = line === shift % lines ? 1 : 0.7;
    ctx.fillRect(r.x + 5 + (line % 2) * 6, r.y + 4 + line * ((r.h - 8) / lines), Math.min(len, r.w - 12), Math.max(1.5, r.h / 20));
  }
  ctx.restore();
}

function drawDesk(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  box(ctx, ox - 1.25, ox + 1.25, oz - 0.82, oz - 0.78, 0.18, 1.08, tone("oakLo", L), tone("oakLo", L));
  box(ctx, ox - 1.36, ox - 1.24, oz - 0.2, oz - 0.12, 0, 1.08, tone("walnut", L), tone("walnut", L));
  box(ctx, ox + 1.24, ox + 1.36, oz - 0.2, oz - 0.12, 0, 1.08, tone("walnut", L), tone("walnut", L));
  box(ctx, ox - 1.42, ox + 1.42, oz - 0.95, oz - 0.1, 1.08, 1.2, tone("oakHi", L), tone("oak", L));
  rect(ctx, (ox - 1.42) * TW, y(oz - 0.1, 1.2) - 1, 2.84 * TW, 3, tone("brass", L, 0.3));
  box(ctx, ox - 0.07, ox + 0.07, oz - 0.72, oz - 0.66, 1.2, 1.46, tone("brassLo", L), tone("brassLo", L));
  rect(ctx, (ox - 0.3) * TW, y(oz - 0.62, 1.22), 0.6 * TW, 5, tone("brassLo", L));
  const bezelTop = y(oz - 0.75, 2.36);
  const bezelBottom = y(oz - 0.75, 1.44);
  roundRect(ctx, (ox - 0.62) * TW, bezelTop, 1.24 * TW, bezelBottom - bezelTop, 6);
  ctx.fillStyle = SALON.ink;
  ctx.fill();
  drawScreenGlow(ctx, deskScreenRect(ox, oz), p.screen ?? "off", p.timeMs, p.still, p.seed ?? 0);
  const lx = (ox - 1.12) * TW;
  if (L === "night") floorGlow(ctx, lx, y(oz - 0.5, 1.2), 90, "rgba(255,199,122,0.55)", "rgba(255,199,122,0)");
  rect(ctx, lx - 2, y(oz - 0.6, 1.95), 4, y(oz - 0.6, 1.2) - y(oz - 0.6, 1.95), tone("brass", L, 0.25));
  ctx.fillStyle = L === "night" ? "#ffd99a" : tone("brassHi", L);
  ctx.beginPath();
  ctx.moveTo(lx - 16, y(oz - 0.6, 1.95) + 12);
  ctx.lineTo(lx + 16, y(oz - 0.6, 1.95) + 12);
  ctx.lineTo(lx + 9, y(oz - 0.6, 1.95) - 4);
  ctx.lineTo(lx - 9, y(oz - 0.6, 1.95) - 4);
  ctx.closePath();
  ctx.fill();
  rect(ctx, (ox + 0.75) * TW, y(oz - 0.55, 1.2) - 4, 34, 10, tone("ivory", L, 0.35));
  rect(ctx, (ox + 1.12) * TW, y(oz - 0.45, 1.2) - 16, 12, 16, tone("terracotta", L));
}

function drawChairSeat(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  ellipse(ctx, ox * TW, y(oz - 0.48), 0.4 * TW, 0.4 * TD, tone("brassLo", L, 0.35));
  box(ctx, ox - 0.04, ox + 0.04, oz - 0.52, oz - 0.48, 0.06, 0.72, tone("brassLo", L), tone("brassLo", L));
  box(ctx, ox - 0.38, ox + 0.38, oz - 0.86, oz - 0.2, 0.72, 0.84, tone("#8a5a3a", L), tone("#6b4329", L));
}

function drawChairBack(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  ellipse(ctx, ox * TW, y(oz + 0.16), 0.38 * TW, 0.38 * TD, tone("brassLo", L, 0.35));
  for (const dx of [-0.32, 0, 0.32]) ellipse(ctx, (ox + dx) * TW, y(oz + 0.24) + 2, 4.5, 3.5, SALON.ink);
  box(ctx, ox - 0.04, ox + 0.04, oz + 0.0, oz + 0.04, 0.05, 0.24, tone("brassLo", L), tone("brassLo", L));
  const top = y(oz + 0.02, 0.94);
  const bottom = y(oz + 0.02, 0.14);
  roundRect(ctx, (ox - 0.37) * TW, top, 0.74 * TW, bottom - top, 12);
  ctx.fillStyle = tone("#7a4a30", L);
  ctx.fill();
  roundRect(ctx, (ox - 0.31) * TW, top + 6, 0.62 * TW, bottom - top - 13, 9);
  ctx.fillStyle = tone("#946043", L);
  ctx.fill();
  rect(ctx, (ox - 0.37) * TW, bottom - 5, 0.74 * TW, 3, tone("brass", L, 0.3));
}

function drawSofaBack(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  box(ctx, ox - 1.48, ox + 1.48, oz - 1.0, oz - 0.72, 0.3, 1.62, tone("silver", L), tone("pearl", L));
  for (const dx of [-0.95, 0, 0.95]) {
    roundRect(ctx, (ox + dx - 0.42) * TW, y(oz - 0.7, 1.5), 0.84 * TW, y(oz - 0.7, 0.8) - y(oz - 0.7, 1.5), 16);
    ctx.fillStyle = tone("#f6f8fb", L);
    ctx.fill();
  }
  roundRect(ctx, (ox - 1.15) * TW, y(oz - 0.66, 1.15), 0.5 * TW, 38, 10);
  ctx.fillStyle = tone("celadon", L);
  ctx.fill();
  roundRect(ctx, (ox + 0.7) * TW, y(oz - 0.66, 1.15), 0.5 * TW, 38, 10);
  ctx.fillStyle = tone("lavender", L);
  ctx.fill();
}

function drawSofaFront(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  box(ctx, ox - 1.34, ox + 1.34, oz - 0.76, oz - 0.08, 0.32, 0.78, tone("#f8fafc", L), tone("pearl", L));
  rect(ctx, (ox - 1.34) * TW, y(oz - 0.08, 0.32), 2.68 * TW, y(oz - 0.08, 0.02) - y(oz - 0.08, 0.32), tone("silver", L));
  for (const dx of [-1.5, 1.34]) box(ctx, ox + dx, ox + dx + 0.16, oz - 0.98, oz - 0.04, 0, 1.06, tone("#f8fafc", L), tone("silver", L));
  rect(ctx, (ox - 1.34) * TW, y(oz - 0.08, 0.78), 2.68 * TW, 3, tone("celadon", L, 0.3));
}

function drawTeaCounter(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  box(ctx, ox - 1.3, ox + 1.3, oz - 0.92, oz - 0.84, 1.2, 1.9, tone("navy", L, 0.3), tone("navy", L, 0.3));
  for (let i = 0; i < 6; i += 1) {
    const jx = (ox - 1.15 + i * 0.45) * TW;
    rect(ctx, jx, y(oz - 0.84, 1.78), 22, 26, i % 2 ? tone("seaGlass", L) : tone("tile", L, 0.35));
  }
  box(ctx, ox - 1.46, ox + 1.46, oz - 0.86, oz - 0.06, 0, 1.1, tone("navy", L, 0.3), tone("navy", L, 0.3));
  const fx = (ox - 1.34) * TW;
  const fy = y(oz - 0.06, 0.98);
  const fw = 2.68 * TW;
  const fh = y(oz - 0.06, 0.12) - fy;
  rect(ctx, fx, fy, fw, fh, tone("tile", L, 0.38));
  ctx.fillStyle = L === "day" ? "rgba(124,184,250,0.45)" : "rgba(30,40,80,0.55)";
  for (let gx = fx; gx <= fx + fw; gx += 24) ctx.fillRect(gx, fy, 1.5, fh);
  for (let gy = fy; gy <= fy + fh; gy += 18) ctx.fillRect(fx, gy, fw, 1.5);
  box(ctx, ox - 1.5, ox + 1.5, oz - 0.9, oz - 0.04, 1.1, 1.2, tone("tile", L, 0.35), tone("seaGlass", L));
  const tx = (ox - 0.3) * TW;
  const ty = y(oz - 0.5, 1.2);
  ellipse(ctx, tx, ty - 18, 22, 18, tone("tile", L, 0.3));
  rect(ctx, tx + 18, ty - 26, 16, 5, tone("tile", L, 0.3));
  ellipse(ctx, tx, ty - 37, 7, 4, tone("seaGlass", L));
  for (const dx of [0.45, 0.85]) {
    rect(ctx, (ox + dx) * TW, ty - 14, 16, 14, tone("tile", L, 0.3));
    rect(ctx, (ox + dx) * TW, ty - 14, 16, 3, tone("seaGlass", L));
  }
}

function drawBookshelf(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  box(ctx, ox - 0.96, ox + 0.96, oz - 0.58, oz - 0.06, 0, 3.6, tone("walnut", L), tone("walnut", L));
  const inner = { x0: (ox - 0.86) * TW, x1: (ox + 0.86) * TW };
  const shelves = 5;
  const colors = ["oak", "celadon", "lavender", "seaGlass", "rose", "brass", "indigo", "pearl"] as const;
  for (let s = 0; s < shelves; s += 1) {
    const h0 = 0.2 + s * 0.66;
    const top = y(oz - 0.06, h0 + 0.6);
    const bottom = y(oz - 0.06, h0);
    rect(ctx, inner.x0, top, inner.x1 - inner.x0, bottom - top, tone("walnutLo", L));
    let x = inner.x0 + 4;
    let k = s * 3 + (p.seed ?? 0);
    while (x < inner.x1 - 10) {
      const w = 9 + (k % 4) * 3;
      const h = (bottom - top) * (0.62 + ((k * 7) % 5) * 0.07);
      rect(ctx, x, bottom - h, Math.min(w, inner.x1 - 4 - x), h, tone(colors[k % colors.length] as Swatch, L));
      x += w + 2;
      k += 1;
    }
    rect(ctx, inner.x0 - 4, bottom - 2, inner.x1 - inner.x0 + 8, 5, tone("oakHi", L, 0.35));
  }
  rect(ctx, (ox - 1.02) * TW, y(oz - 0.58, 3.6) - 8, 2.04 * TW, 10, tone("brass", L, 0.3));
}

function drawCollabTable(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  for (const dx of [-0.86, 0.78]) box(ctx, ox + dx, ox + dx + 0.08, oz - 0.2, oz - 0.12, 0, 1.18, tone("walnut", L), tone("walnut", L));
  box(ctx, ox - 0.98, ox + 0.98, oz - 0.92, oz - 0.1, 1.18, 1.3, tone("oakHi", L), tone("oak", L));
  rect(ctx, (ox - 0.98) * TW, y(oz - 0.1, 1.3) - 1, 1.96 * TW, 3, tone("brass", L, 0.3));
  const lx = (ox - 0.2) * TW;
  const ly = y(oz - 0.55, 1.3);
  rect(ctx, lx - 26, ly - 30, 52, 30, SALON.ink);
  rect(ctx, lx - 22, ly - 27, 44, 24, L === "night" ? "#4d6a9f" : "#9ec9ff");
  rect(ctx, lx - 30, ly - 2, 60, 5, tone("silver", L));
  rect(ctx, (ox + 0.45) * TW, ly - 6, 34, 8, tone("ivory", L, 0.35));
}

function drawStool(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  const cx = ox * TW;
  for (const dx of [-0.2, 0.2]) rect(ctx, (ox + dx) * TW - 2, y(oz - 0.5, 0.72), 4, y(oz - 0.5, 0) - y(oz - 0.5, 0.72), tone("brassLo", L));
  rect(ctx, cx - 0.22 * TW, y(oz - 0.5, 0.3), 0.44 * TW, 3, tone("brass", L, 0.3));
  ellipse(ctx, cx, y(oz - 0.5, 0.76), 0.3 * TW, 0.3 * TD, tone("#8a5a3a", L));
  ellipse(ctx, cx, y(oz - 0.5, 0.79), 0.26 * TW, 0.26 * TD, tone("#a06c48", L));
}

function drawStarLamp(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  const cx = ox * TW;
  const headY = y(oz - 0.5, 2.8);
  if (L === "night" || !p.still) {
    ctx.fillStyle = radial(ctx, cx, headY, L === "night" ? 150 : 60, [
      [0, L === "night" ? "rgba(185,166,255,0.5)" : "rgba(247,208,92,0.25)"],
      [1, "rgba(185,166,255,0)"],
    ]);
    ctx.fillRect(cx - 150, headY - 150, 300, 300);
  }
  ellipse(ctx, cx, y(oz - 0.5), 0.26 * TW, 0.26 * TD, tone("brassLo", L, 0.3));
  rect(ctx, cx - 3, headY, 6, y(oz - 0.5) - headY, tone("brass", L, 0.25));
  ctx.fillStyle = L === "night" ? "#ffe7a0" : tone("starGold", L);
  ctx.beginPath();
  for (let i = 0; i < 10; i += 1) {
    const r = i % 2 ? 13 : 30;
    const a = -Math.PI / 2 + (i * Math.PI) / 5;
    const px = cx + r * Math.cos(a);
    const py = headY + r * Math.sin(a);
    if (i === 0) ctx.moveTo(px, py);
    else ctx.lineTo(px, py);
  }
  ctx.closePath();
  ctx.fill();
}

function drawPlant(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  const cx = ox * TW;
  const leaves: [number, number, number, number][] = [
    [-0.28, 1.15, 0.26, 0.5],
    [0.28, 1.25, 0.26, 0.5],
    [-0.12, 1.75, 0.24, 0.48],
    [0.16, 1.9, 0.22, 0.42],
    [0, 1.35, 0.3, 0.55],
    [-0.3, 1.6, 0.18, 0.36],
    [0.32, 1.65, 0.18, 0.36],
  ];
  leaves.forEach(([dx, h, rw, rh], i) =>
    ellipse(ctx, cx + dx * TW, y(oz - 0.5, h), rw * TW, rh * TH * 0.55, tone(i % 2 ? "leafHi" : "leaf", L)),
  );
  rect(ctx, cx - 2, y(oz - 0.5, 1.2), 4, y(oz - 0.5, 0.55) - y(oz - 0.5, 1.2), tone("#4a6b33", L));
  box(ctx, ox - 0.3, ox + 0.3, oz - 0.8, oz - 0.2, 0, 0.58, tone("#e7d6bb", L), tone("ivory", L, 0.4));
  rect(ctx, (ox - 0.3) * TW, y(oz - 0.2, 0.46), 0.6 * TW, 4, tone("brass", L, 0.3));
}

function drawTrophyStand(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  const cx = ox * TW;
  if (p.gold) {
    ctx.fillStyle = radial(ctx, cx, y(oz - 0.5, 1.6), 110, [
      [0, "rgba(255,214,102,0.45)"],
      [1, "rgba(255,214,102,0)"],
    ]);
    ctx.fillRect(cx - 110, y(oz - 0.5, 1.6) - 110, 220, 220);
  }
  box(ctx, ox - 0.32, ox + 0.32, oz - 0.82, oz - 0.18, 0, 1.16, tone("oakLo", L), tone("walnut", L));
  rect(ctx, cx - 14, y(oz - 0.18, 0.8), 28, 12, tone("brass", L, 0.25));
  const base = y(oz - 0.5, 1.16);
  rect(ctx, cx - 16, base - 10, 32, 10, tone("brassLo", L, 0.25));
  rect(ctx, cx - 4, base - 30, 8, 20, tone("brass", L, 0.2));
  ctx.fillStyle = tone("starGold", L, 0.2);
  ctx.beginPath();
  ctx.moveTo(cx - 24, base - 70);
  ctx.lineTo(cx + 24, base - 70);
  ctx.lineTo(cx + 14, base - 32);
  ctx.lineTo(cx - 14, base - 32);
  ctx.closePath();
  ctx.fill();
}

function drawRug(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  const c = project(ox, oz);
  const rx = 2 * TW;
  const ry = 1.5 * TD;
  ellipse(ctx, c.x, c.y, rx, ry, tone("celadon", L));
  ellipse(ctx, c.x, c.y, rx - 10, ry - 4, tone("pearl", L));
  ellipse(ctx, c.x, c.y, rx - 22, ry - 8, tone("brass", L, 0.3));
  ellipse(ctx, c.x, c.y, rx - 28, ry - 10, tone("rose", L));
  ellipse(ctx, c.x, c.y, rx * 0.45, ry * 0.45, tone("pearl", L));
}

function drawWindowBench(ctx: Ctx, ox: number, oz: number, p: PartPaint) {
  const L = p.lighting;
  box(ctx, ox - 0.96, ox + 0.96, oz - 0.86, oz - 0.1, 0, 0.6, tone("oakHi", L), tone("oak", L));
  for (const dx of [-0.48, 0.48]) rect(ctx, (ox + dx - 0.32) * TW, y(oz - 0.1, 0.5), 0.64 * TW, y(oz - 0.1, 0.12) - y(oz - 0.1, 0.5), tone("oakHi", L, 0.35));
  box(ctx, ox - 0.92, ox + 0.92, oz - 0.84, oz - 0.14, 0.6, 0.78, tone("#cbbdfd", L), tone("lavender", L));
  roundRect(ctx, (ox - 0.8) * TW, y(oz - 0.8, 1.2), 0.5 * TW, 36, 10);
  ctx.fillStyle = tone("pearl", L);
  ctx.fill();
  roundRect(ctx, (ox + 0.3) * TW, y(oz - 0.8, 1.2), 0.5 * TW, 36, 10);
  ctx.fillStyle = tone("starGold", L, 0.3);
  ctx.fill();
}

type PieceFn = (ctx: Ctx, ox: number, oz: number, p: PartPaint) => void;

const PIECES: Record<string, PieceFn> = {
  desk: drawDesk,
  chair_seat: drawChairSeat,
  chair_back: drawChairBack,
  sofa_back: drawSofaBack,
  sofa_front: drawSofaFront,
  tea_counter: drawTeaCounter,
  bookshelf: drawBookshelf,
  collab_table: drawCollabTable,
  stool: drawStool,
  star_lamp: drawStarLamp,
  plant: drawPlant,
  trophy_stand: drawTrophyStand,
  rug: drawRug,
  window_bench: drawWindowBench,
};

export function hasCodePiece(prop: string): boolean {
  return prop in PIECES;
}

function drawFallbackBlock(ctx: Ctx, part: ResolvedPart, p: PartPaint) {
  const w = Math.max(0.6, part.footprint.w - 0.2);
  box(ctx, part.x - w / 2, part.x + w / 2, part.z - Math.max(0.5, part.footprint.d - 0.1), part.z - 0.05, 0, 1, tone("oakHi", p.lighting), tone("oak", p.lighting));
}

const nightPropCache = new WeakMap<CanvasImageSource, Map<string, HTMLCanvasElement>>();

function nightGradedProp(img: CanvasImageSource, propKey: string): CanvasImageSource {
  if (typeof document === "undefined") return img;
  const w = "naturalWidth" in img ? img.naturalWidth : "width" in img ? Number(img.width) : 0;
  const h = "naturalHeight" in img ? img.naturalHeight : "height" in img ? Number(img.height) : 0;
  if (!w || !h) return img;
  let byKey = nightPropCache.get(img);
  const hit = byKey?.get(propKey);
  if (hit) return hit;
  try {
    const off = document.createElement("canvas");
    off.width = w;
    off.height = h;
    const octx = off.getContext("2d");
    if (!octx) return img;
    octx.drawImage(img, 0, 0, w, h);
    octx.globalCompositeOperation = "source-atop";
    const strength = propKey === "rug" ? 0.36 : propKey === "star_lamp" ? 0.12 : 0.28;
    octx.fillStyle = `rgba(20, 24, 58, ${strength})`;
    octx.fillRect(0, 0, w, h);
    octx.globalCompositeOperation = "source-over";
    if (!byKey) {
      byKey = new Map();
      nightPropCache.set(img, byKey);
    }
    byKey.set(propKey, off);
    return off;
  } catch {
    return img;
  }
}

export function drawPropImage(ctx: Ctx, img: CanvasImageSource, prop: RoomProp, part: ResolvedPart, lighting: Lighting = "day") {
  const src = lighting === "night" ? nightGradedProp(img, part.prop) : img;
  const w = prop.w * REF_W;
  const h = prop.h * REF_H;
  const foot = project(part.x, part.z);
  const top = foot.y - prop.foot_y * h;
  ctx.imageSmoothingEnabled = true;
  if ("imageSmoothingQuality" in ctx) ctx.imageSmoothingQuality = "high";
  if (part.mirror) {
    ctx.save();
    ctx.translate(foot.x + w / 2, top);
    ctx.scale(-1, 1);
    ctx.drawImage(src, 0, 0, w, h);
    ctx.restore();
  } else {
    ctx.drawImage(src, foot.x - w / 2, top, w, h);
  }
  return { x: foot.x - w / 2, y: top, w, h };
}

export function drawPart(ctx: Ctx, part: ResolvedPart, paint: PartPaint, image?: { img: CanvasImageSource; prop: RoomProp } | null) {
  if (image) {
    if (part.prop === "star_lamp" && paint.lighting === "night") {
      const foot = project(part.x, part.z);
      const h = image.prop.h * REF_H;
      const shadeY = foot.y - image.prop.foot_y * h + h * 0.28;
      ctx.fillStyle = radial(ctx, foot.x, shadeY, 150, [
        [0, "rgba(255,214,132,0.44)"],
        [0.45, "rgba(185,166,255,0.22)"],
        [1, "rgba(185,166,255,0)"],
      ]);
      ctx.fillRect(foot.x - 150, shadeY - 150, 300, 300);
      floorGlow(ctx, foot.x, foot.y, 120, "rgba(255,204,120,0.24)", "rgba(255,204,120,0)");
    } else if (part.prop === "trophy_stand" && paint.gold) {
      const foot = project(part.x, part.z);
      const h = image.prop.h * REF_H;
      const cupY = foot.y - image.prop.foot_y * h + h * 0.26;
      ctx.fillStyle = radial(ctx, foot.x, cupY, 105, [
        [0, "rgba(255,214,102,0.42)"],
        [1, "rgba(255,214,102,0)"],
      ]);
      ctx.fillRect(foot.x - 105, cupY - 105, 210, 210);
    }
    const box2 = drawPropImage(ctx, image.img, image.prop, part, paint.lighting);
    if (part.screen && paint.screen && paint.screen !== "off") {
      const [sx, sy, sw, sh] = part.screen;
      const fx = part.mirror ? 1 - sx - sw : sx;
      drawScreenGlow(ctx, { x: box2.x + fx * box2.w, y: box2.y + sy * box2.h, w: sw * box2.w, h: sh * box2.h }, paint.screen, paint.timeMs, paint.still, paint.seed);
    }
    return;
  }
  const piece = PIECES[part.prop];
  if (!piece) {
    drawFallbackBlock(ctx, part, paint);
    return;
  }
  if (part.mirror) {
    ctx.save();
    ctx.translate(2 * part.x * TW, 0);
    ctx.scale(-1, 1);
    piece(ctx, part.x, part.z, paint);
    ctx.restore();
    return;
  }
  piece(ctx, part.x, part.z, paint);
}

export function drawSheetCell(ctx: Ctx, sheet: CanvasImageSource, layout: SheetLayout, cell: SheetCell, x: number, top: number, w: number, h: number) {
  ctx.imageSmoothingEnabled = true;
  if ("imageSmoothingQuality" in ctx) ctx.imageSmoothingQuality = "high";
  const sx = cell.col * layout.cellW;
  const sy = cell.row * layout.cellH;
  if (cell.mirror) {
    ctx.save();
    ctx.translate(x + w, top);
    ctx.scale(-1, 1);
    ctx.drawImage(sheet, sx, sy, layout.cellW, layout.cellH, 0, 0, w, h);
    ctx.restore();
    return;
  }
  ctx.drawImage(sheet, sx, sy, layout.cellW, layout.cellH, x, top, w, h);
}

function atFeet(ctx: Ctx, feetX: number, feetY: number, pose: Omit<ActorPose, "cell">, draw: () => void) {
  ctx.save();
  ctx.translate(feetX, feetY - pose.lift);
  if (pose.rotate) ctx.rotate(pose.rotate);
  ctx.scale(pose.scaleX, pose.scaleY);
  draw();
  ctx.restore();
}

export function drawActorSheet(ctx: Ctx, sheet: CanvasImageSource, layout: SheetLayout, pose: ActorPose, feetX: number, feetY: number, height = CHAR_H) {
  const cellH = height / (1 - layout.footPad);
  const cellW = (cellH * layout.cellW) / layout.cellH;
  atFeet(ctx, feetX, feetY, pose, () => drawSheetCell(ctx, sheet, layout, pose.cell, -cellW / 2, -(1 - layout.footPad) * cellH, cellW, cellH));
}

const PAWN_ACCENT: Record<Character, string> = {
  claude_code: SALON.oak,
  codex: SALON.celadon,
  gemini: SALON.lavender,
  dsh: SALON.seaGlass,
  agy: SALON.lavender,
  default: SALON.brass,
};

const PAWN_INITIAL: Record<Character, string> = {
  claude_code: "C",
  codex: "X",
  gemini: "G",
  dsh: "D",
  agy: "A",
  default: "•",
};

export function pawnInitial(character: Character, harness?: string): string {
  if (character !== "default") return PAWN_INITIAL[character];
  const first = (harness ?? "").replace(/[^a-z]/gi, "").charAt(0);
  return first ? first.toUpperCase() : PAWN_INITIAL.default;
}

export function pawnAccent(character: Character): string {
  return PAWN_ACCENT[character];
}

export function drawEnamelPawn(ctx: Ctx, character: Character, initial: string, feetX: number, feetY: number, pose: Omit<ActorPose, "cell">, lighting: Lighting, height = CHAR_H * 0.78) {
  const accent = PAWN_ACCENT[character];
  const L = lighting;
  atFeet(ctx, feetX, feetY, pose, () => {
    const h = height;
    const baseRx = h * 0.24;
    ellipse(ctx, 0, -h * 0.03, baseRx, baseRx / 3, tone("brassLo", L, 0.25));
    ellipse(ctx, 0, -h * 0.06, baseRx * 0.94, baseRx / 3.2, tone("brass", L, 0.25));
    ctx.fillStyle = linear(ctx, -h * 0.2, 0, h * 0.2, 0, [
      [0, tone("#fff8ea", L, 0.3)],
      [1, tone("#e6d9bf", L, 0.3)],
    ]);
    ctx.beginPath();
    ctx.moveTo(-h * 0.19, -h * 0.07);
    ctx.quadraticCurveTo(-h * 0.17, -h * 0.42, -h * 0.08, -h * 0.58);
    ctx.lineTo(h * 0.08, -h * 0.58);
    ctx.quadraticCurveTo(h * 0.17, -h * 0.42, h * 0.19, -h * 0.07);
    ctx.closePath();
    ctx.fill();
    rect(ctx, -h * 0.17, -h * 0.26, h * 0.34, h * 0.06, tone(accent, L, 0.3));
    ellipse(ctx, 0, -h * 0.6, h * 0.12, h * 0.035, tone("brass", L, 0.25));
    ellipse(ctx, 0, -h * 0.77, h * 0.17, h * 0.17, tone("brass", L, 0.25));
    ellipse(ctx, 0, -h * 0.77, h * 0.145, h * 0.145, tone("#fffaf0", L, 0.3));
    ctx.fillStyle = SALON.ink;
    ctx.font = `600 ${Math.round(h * 0.16)}px ui-serif, Georgia, serif`;
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    ctx.fillText(initial, 0, -h * 0.765);
  });
}

export function drawActivityAccent(
  ctx: Ctx,
  clip: "tea_sip" | "browse" | "gaze",
  feetX: number,
  feetY: number,
  lighting: Lighting,
  timeMs: number,
  still: boolean,
  seed: number,
) {
  const t = still ? 0.35 : ((timeMs + (seed % 4000)) % 3600) / 3600;
  ctx.save();
  if (clip === "tea_sip") {
    const alpha = lighting === "night" ? 0.55 : 0.48;
    ctx.strokeStyle = lighting === "night" ? `rgba(255, 232, 194, ${alpha})` : `rgba(255, 250, 240, ${alpha})`;
    ctx.lineWidth = 2.2;
    ctx.lineCap = "round";
    for (let i = 0; i < 2; i += 1) {
      const p = (t + i * 0.45) % 1;
      const sx = feetX + (i === 0 ? -10 : 12);
      const sy = feetY - CHAR_H * 0.46 - p * 26;
      const fade = Math.sin(p * Math.PI);
      ctx.globalAlpha = still ? 0.55 : fade * 0.78;
      ctx.beginPath();
      ctx.moveTo(sx, sy + 14);
      ctx.bezierCurveTo(sx - 6, sy + 8, sx + 6, sy + 2, sx - 2, sy - 6);
      ctx.stroke();
    }
  } else if (clip === "browse") {
    const color = lighting === "night" ? "#ffd88a" : "#e5a54a";
    for (let i = 0; i < 2; i += 1) {
      const p = (t + i * 0.52) % 1;
      const gx = feetX + (i === 0 ? -24 : 26);
      const gy = feetY - CHAR_H * (0.72 + i * 0.14) - p * 12;
      const r = (still ? 4.5 : 3 + 3 * Math.sin(p * Math.PI)) * (i === 0 ? 1 : 0.78);
      ctx.globalAlpha = still ? 0.72 : Math.sin(p * Math.PI) * 0.85;
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.moveTo(gx, gy - r);
      ctx.lineTo(gx + r * 0.32, gy - r * 0.32);
      ctx.lineTo(gx + r, gy);
      ctx.lineTo(gx + r * 0.32, gy + r * 0.32);
      ctx.lineTo(gx, gy + r);
      ctx.lineTo(gx - r * 0.32, gy + r * 0.32);
      ctx.lineTo(gx - r, gy);
      ctx.lineTo(gx - r * 0.32, gy - r * 0.32);
      ctx.closePath();
      ctx.fill();
    }
  } else {
    const color = lighting === "night" ? "#ffe9a8" : "#fff7dc";
    for (let i = 0; i < 3; i += 1) {
      const p = (t + i * 0.33) % 1;
      const gx = feetX + (i - 1) * 20;
      const gy = feetY - CHAR_H * (0.85 + (i % 2) * 0.12) - p * 10;
      const r = still ? 3.5 : 2.2 + 2.4 * Math.sin(p * Math.PI);
      ctx.globalAlpha = still ? 0.65 : Math.sin(p * Math.PI) * 0.85;
      ctx.fillStyle = color;
      ctx.beginPath();
      ctx.arc(gx, gy, r * 0.65, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  ctx.restore();
}

export function drawChatBubbleAccent(
  ctx: Ctx,
  feetX: number,
  feetY: number,
  side: -1 | 1,
  motif: 0 | 1 | 2 | 3,
  turnPhase: number,
  lighting: Lighting,
  still: boolean,
  role: "speak" | "react" | "farewell" = "speak",
) {
  const phase = still ? 0.45 : Math.max(0, Math.min(1, turnPhase));
  const fadeIn = Math.min(1, phase / 0.14);
  const fadeOut = Math.min(1, (1 - phase) / 0.16);
  const env = still ? 0.92 : Math.min(fadeIn, fadeOut);
  if (env <= 0.02) return;
  const roleScale = role === "react" ? 0.78 : role === "farewell" ? 0.88 : 1;
  const scale = (still ? 1 : 0.84 + 0.16 * Math.sin(Math.min(1, fadeIn) * (Math.PI / 2))) * roleScale;
  const bob = still ? 0 : Math.sin(phase * Math.PI * 2) * (role === "farewell" ? 3.5 : 2.2);

  const bw = role === "react" ? 28 : 34;
  const bh = role === "react" ? 20 : 22;
  const cx = feetX + side * (role === "react" ? 30 : 34);
  const cy = feetY - CHAR_H * (role === "farewell" ? 0.84 : 0.78) - bob;
  const fill = role === "farewell"
    ? (lighting === "night" ? "#fff2c6" : "#fff9e2")
    : (lighting === "night" ? "#f7ecd6" : "#fffaf0");
  const border = lighting === "night" ? "#d6b067" : "#b89048";
  const ink = "#4b3424";
  const accent = lighting === "night" ? "#d48a28" : "#c47420";

  ctx.save();
  ctx.globalAlpha = env * (role === "react" ? 0.84 : 0.94);
  ctx.translate(cx, cy);
  ctx.scale(scale, scale);

  ctx.fillStyle = lighting === "night" ? "rgba(18, 16, 36, 0.34)" : "rgba(60, 36, 20, 0.16)";
  roundRect(ctx, -bw / 2, -bh / 2 + 2, bw, bh, 10);
  ctx.fill();

  ctx.fillStyle = fill;
  ctx.strokeStyle = border;
  ctx.lineWidth = 1.6;
  roundRect(ctx, -bw / 2, -bh / 2, bw, bh, 10);
  ctx.fill();
  ctx.stroke();

  const tx = -side * (bw / 2 - 6);
  ctx.beginPath();
  ctx.moveTo(tx, bh / 2 - 1);
  ctx.lineTo(tx - side * 5, bh / 2 + 5);
  ctx.lineTo(tx + side * 4, bh / 2 - 1);
  ctx.closePath();
  ctx.fillStyle = fill;
  ctx.fill();
  ctx.beginPath();
  ctx.moveTo(tx - side * 1, bh / 2);
  ctx.lineTo(tx - side * 5, bh / 2 + 5);
  ctx.lineTo(tx + side * 4, bh / 2);
  ctx.stroke();

  if (motif === 0) {
    ctx.fillStyle = ink;
    for (let i = 0; i < 3; i += 1) {
      const bounce = still ? 0 : Math.sin(phase * Math.PI * 4 - i * 0.9) * 2.1;
      ctx.beginPath();
      ctx.arc((i - 1) * 7, -bounce * 0.7, 2.2, 0, Math.PI * 2);
      ctx.fill();
    }
  } else if (motif === 1) {
    const r = 6.2;
    ctx.fillStyle = accent;
    ctx.beginPath();
    ctx.moveTo(0, -r);
    ctx.lineTo(r * 0.34, -r * 0.34);
    ctx.lineTo(r, 0);
    ctx.lineTo(r * 0.34, r * 0.34);
    ctx.lineTo(0, r);
    ctx.lineTo(-r * 0.34, r * 0.34);
    ctx.lineTo(-r, 0);
    ctx.lineTo(-r * 0.34, -r * 0.34);
    ctx.closePath();
    ctx.fill();
  } else if (motif === 2) {
    ctx.strokeStyle = accent;
    ctx.fillStyle = accent;
    ctx.lineWidth = 1.8;
    ctx.beginPath();
    ctx.ellipse(-2.5, 4.2, 3.1, 2.2, -0.3, 0, Math.PI * 2);
    ctx.fill();
    ctx.beginPath();
    ctx.moveTo(0.2, 3.8);
    ctx.lineTo(0.2, -5.5);
    ctx.quadraticCurveTo(5.8, -4.5, 5.4, -0.8);
    ctx.stroke();
  } else {
    ctx.strokeStyle = accent;
    ctx.fillStyle = accent;
    ctx.lineWidth = 2.4;
    ctx.lineCap = "round";
    ctx.beginPath();
    ctx.moveTo(0, -5.8);
    ctx.lineTo(0, 1.2);
    ctx.stroke();
    ctx.beginPath();
    ctx.arc(0, 5.2, 1.6, 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.restore();
}

export function drawSpotlight(ctx: Ctx, s: Spotlight) {
  floorGlow(ctx, s.cx, s.cy, s.rx, "rgba(255, 214, 140, 0.35)", "rgba(255, 214, 140, 0)");
}

export function drawSpotDim(ctx: Ctx, view: ShellView, s: Spotlight) {
  ctx.save();
  ctx.fillStyle = "rgba(48, 26, 10, 0.10)";
  ctx.beginPath();
  ctx.rect(view.left - TW, -TW, view.right - view.left + 2 * TW, REF_H + 2 * TW);
  ctx.ellipse(s.cx, s.cy - CHAR_H * 0.35, s.rx * 1.05, s.rx * 0.9, 0, 0, Math.PI * 2);
  ctx.fill("evenodd");
  ctx.restore();
}

export function drawGridOverlay(ctx: Ctx, layout: ResolvedLayout, paths: readonly { from: { x: number; z: number }; path: readonly Tile[] }[]) {
  const { grid } = layout;
  ctx.save();
  ctx.lineWidth = 1;
  for (let z = 0; z < grid.rows; z += 1) {
    for (let x = 0; x < grid.cols; x += 1) {
      const code = grid.mask[z * grid.cols + x];
      const left = x * TW;
      const top = y(z);
      if (code === CELL_BLOCKED) rect(ctx, left, top, TW, TD, "rgba(214, 64, 64, 0.28)");
      else if (code === CELL_LOW) rect(ctx, left, top, TW, TD, "rgba(232, 150, 40, 0.28)");
      else if (code === CELL_SEAT) {
        rect(ctx, left, top, TW, TD, "rgba(80, 140, 230, 0.26)");
        ctx.fillStyle = "rgba(30, 70, 160, 0.9)";
        ctx.font = "600 14px ui-monospace, monospace";
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText("S", left + TW / 2, top + TD / 2);
      }
      ctx.strokeStyle = "rgba(255, 255, 255, 0.35)";
      ctx.strokeRect(left + 0.5, top + 0.5, TW - 1, TD - 1);
    }
  }
  const spawn = project(layout.spawn.x + 0.5, layout.spawn.z + 0.5);
  ellipse(ctx, spawn.x, spawn.y, 14, 5, "rgba(60, 200, 120, 0.9)");
  ctx.strokeStyle = "rgba(255, 240, 120, 0.95)";
  ctx.lineWidth = 3;
  for (const { from, path } of paths) {
    if (path.length === 0) continue;
    ctx.beginPath();
    const start = project(from.x + 0.5, from.z + 0.5);
    ctx.moveTo(start.x, start.y);
    for (const t of path) {
      const p = project(t.x + 0.5, t.z + 0.5);
      ctx.lineTo(p.x, p.y);
    }
    ctx.stroke();
  }
  ctx.restore();
}

type LayerCanvas = HTMLCanvasElement | OffscreenCanvas;

function makeCanvas(w: number, h: number): LayerCanvas | null {
  try {
    if (typeof OffscreenCanvas !== "undefined") return new OffscreenCanvas(w, h);
    if (typeof document !== "undefined") {
      const c = document.createElement("canvas");
      c.width = w;
      c.height = h;
      return c;
    }
  } catch {
  }
  return null;
}

export class StaticLayerCache {
  private key = "";
  private canvas: LayerCanvas | null = null;
  rebuilds = 0;

  blit(
    ctx: CanvasRenderingContext2D,
    key: string,
    deviceW: number,
    deviceH: number,
    paintInto: (layer: Ctx) => void,
  ): void {
    if (key !== this.key || !this.canvas) {
      this.key = key;
      this.canvas = makeCanvas(deviceW, deviceH);
      const layerCtx = this.canvas ? (this.canvas.getContext("2d") as Ctx | null) : null;
      if (!layerCtx) {
        this.canvas = null;
      } else {
        this.rebuilds += 1;
        layerCtx.clearRect(0, 0, deviceW, deviceH);
        paintInto(layerCtx);
      }
    }
    if (this.canvas) {
      ctx.drawImage(this.canvas as CanvasImageSource, 0, 0);
      return;
    }
    paintInto(ctx);
  }

  invalidate(): void {
    this.key = "";
  }
}
