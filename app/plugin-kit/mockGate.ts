import type { FrameRecord, Tick } from "../src/plugins/v1";
import type { BuiltActorInput } from "../src/plugins/actorInput";
import type { BitmapLike } from "../src/plugins/records";

export type MockFault =
  | "wrong-seq"
  | "wrong-epoch"
  | "extra-key"
  | "bad-geometry"
  | "bitmap-cap"
  | "duplicate"
  | "extra-credit";

export type BitmapFactory = (color: string, width?: number, height?: number) => BitmapLike;

const COLORS = ["#d4af37", "#5b8def", "#b668d7", "#58a66b"] as const;

export class MockGate {
  constructor(private readonly bitmapFactory: BitmapFactory = browserBitmap) {}

  frame(tick: Tick, actors: readonly BuiltActorInput[], fault?: MockFault): FrameRecord {
    const bitmaps = COLORS.map((color) => this.bitmapFactory(color));
    const rows = new Float32Array(actors.length * 8);
    actors.forEach((_, index) => {
      rows.set([index % bitmaps.length, 0, 0, 96, 128, 48, 124, 0], index * 8);
    });
    if (fault === "bad-geometry" && rows.length >= 4) rows[3] = 0;
    const record = {
      t: "frame",
      seq: fault === "wrong-seq" ? tick.seq + 1 : tick.seq,
      epoch: fault === "wrong-epoch" ? tick.epoch + 1 : tick.epoch,
      bitmaps,
      actors: rows,
      sockets: new Float32Array(),
      events: new Uint16Array(),
      stats: new Float32Array([0, actors.length, 0, 0]),
    } as unknown as FrameRecord;
    if (fault === "extra-key") (record as unknown as Record<string, unknown>).extra = 1;
    if (fault === "bitmap-cap") {
      closeAll(record.bitmaps);
      record.bitmaps = [this.bitmapFactory(COLORS[0], 4097, 1) as ImageBitmap];
    }
    return record;
  }
}

function closeAll(bitmaps: readonly ImageBitmap[]): void {
  for (const bitmap of bitmaps) bitmap.close();
}

export function browserBitmap(color: string, width = 96, height = 128): BitmapLike {
  if (typeof OffscreenCanvas === "undefined") throw new Error("The mock needs OffscreenCanvas");
  const canvas = new OffscreenCanvas(width, height);
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("The mock needs a 2D context");
  ctx.clearRect(0, 0, width, height);
  ctx.fillStyle = color;
  ctx.fillRect(4, 4, Math.max(1, width - 8), Math.max(1, height - 8));
  ctx.strokeStyle = "#fffaf0";
  ctx.lineWidth = 4;
  ctx.strokeRect(4, 4, Math.max(1, width - 8), Math.max(1, height - 8));
  return canvas.transferToImageBitmap();
}
