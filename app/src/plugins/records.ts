import type {
  DeadRecord,
  ErrorRecord,
  FrameRecord,
  GateReadyRecord,
  InitedRecord,
  ReadyRecord,
  ViolationCode,
  ViolationRecord,
} from "./v1";
import { CHAR_H } from "../studio/projection";

export const MAX_BITMAP_DIMENSION = 4096;
export const MAX_BITMAP_AREA = 16_000_000;
export const MAX_FRAME_BITMAPS = 4;
export const MAX_FRAME_AREA = 24_000_000;
export const MAX_FRAME_METADATA_BYTES = 16 * 1024;
export const MAX_SOCKET_COORDINATE = 4 * CHAR_H;
export const MAX_ACTOR_SOCKETS = 8;
export const MAX_ACTOR_EVENTS = 4;

export interface BitmapLike {
  readonly width: number;
  readonly height: number;
  close: () => void;
}

export interface ValidFrame extends Omit<FrameRecord, "bitmaps"> {
  bitmaps: BitmapLike[];
}

export type ValidatedGateRecord =
  | GateReadyRecord
  | ReadyRecord
  | InitedRecord
  | ValidFrame
  | ErrorRecord
  | ViolationRecord
  | DeadRecord;

export interface RecordContext {
  actorCount: number;
  stageDeviceArea: number;
  outstanding?: { seq: number; epoch: number };
  expectedApi?: number;
  expectedReadySlots?: readonly number[];
  initSlotCount?: number;
  vocabularySizes?: { rigs: number; sockets: number; events: number };
  allowedSockets?: ReadonlySet<number>;
  allowedEvents?: ReadonlySet<number>;
}

export type RecordResult =
  | { ok: true; record: ValidatedGateRecord }
  | { ok: false; code: ViolationCode };

function object(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function exact(value: Record<string, unknown>, keys: readonly string[]): boolean {
  const actual = Object.keys(value).sort();
  return actual.length === keys.length && actual.every((key, index) => key === [...keys].sort()[index]);
}

function integer(value: unknown, min = 0, max = Number.MAX_SAFE_INTEGER): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= min && value <= max;
}

function finite(value: unknown): value is number {
  return typeof value === "number" && Number.isFinite(value);
}

function closeBitmaps(value: unknown): void {
  if (!object(value) || !Array.isArray(value.bitmaps)) return;
  for (const bitmap of value.bitmaps) {
    if (object(bitmap) && typeof bitmap.close === "function") {
      try {
        bitmap.close();
      } catch {
      }
    }
  }
}

function rejected(value: unknown, code: ViolationCode): RecordResult {
  closeBitmaps(value);
  return { ok: false, code };
}

function validBitmap(value: unknown): value is BitmapLike {
  if (!object(value)) return false;
  return (
    integer(value.width, 1, MAX_BITMAP_DIMENSION) &&
    integer(value.height, 1, MAX_BITMAP_DIMENSION) &&
    value.width * value.height <= MAX_BITMAP_AREA &&
    typeof value.close === "function"
  );
}

function finiteArray(value: unknown): boolean {
  return (
    (value instanceof Float32Array || value instanceof Float64Array || value instanceof Uint16Array) &&
    Array.from(value).every(Number.isFinite)
  );
}

function validateFrame(value: Record<string, unknown>, context: RecordContext): RecordResult {
  if (!exact(value, ["t", "seq", "epoch", "bitmaps", "actors", "sockets", "events", "stats"])) {
    return rejected(value, 1);
  }
  if (!integer(value.seq) || !integer(value.epoch)) return rejected(value, 1);
  if (
    context.outstanding &&
    (value.seq !== context.outstanding.seq || value.epoch !== context.outstanding.epoch)
  ) {
    return rejected(value, 5);
  }
  if (!Array.isArray(value.bitmaps) || value.bitmaps.length > MAX_FRAME_BITMAPS) return rejected(value, 7);
  if (!value.bitmaps.every(validBitmap)) return rejected(value, 7);
  const bitmaps = value.bitmaps as BitmapLike[];
  if (!integer(context.actorCount, 0, 64) || !finite(context.stageDeviceArea) || context.stageDeviceArea <= 0) {
    return rejected(value, 1);
  }
  const area = bitmaps.reduce((sum, bitmap) => sum + bitmap.width * bitmap.height, 0);
  if (area > Math.min(MAX_FRAME_AREA, 2 * context.stageDeviceArea)) return rejected(value, 7);
  if (
    !(value.actors instanceof Float32Array) ||
    !(value.sockets instanceof Float32Array) ||
    !(value.events instanceof Uint16Array) ||
    !(value.stats instanceof Float32Array)
  ) {
    return rejected(value, 1);
  }
  const actors = value.actors;
  const sockets = value.sockets;
  const events = value.events;
  const stats = value.stats;
  if (
    actors.length !== context.actorCount * 8 ||
    sockets.length % 5 !== 0 ||
    events.length % 2 !== 0 ||
    stats.length !== 4 ||
    !finiteArray(actors) ||
    !finiteArray(sockets) ||
    !finiteArray(events) ||
    !finiteArray(stats)
  ) {
    return rejected(value, 1);
  }
  const metadataBytes = actors.byteLength + sockets.byteLength + events.byteLength + stats.byteLength;
  if (metadataBytes > MAX_FRAME_METADATA_BYTES) return rejected(value, 1);

  const allowedSockets = context.allowedSockets ?? new Set<number>();
  const allowedEvents = context.allowedEvents ?? new Set<number>();
  const socketCounts = new Map<number, number>();
  const eventCounts = new Map<number, number>();
  for (let row = 0; row < context.actorCount; row += 1) {
    const offset = row * 8;
    const bitmap = actors[offset]!;
    const sx = actors[offset + 1]!;
    const sy = actors[offset + 2]!;
    const sw = actors[offset + 3]!;
    const sh = actors[offset + 4]!;
    const ax = actors[offset + 5]!;
    const ay = actors[offset + 6]!;
    const flags = actors[offset + 7]!;
    if (!integer(flags, 0, 1)) return rejected(value, 1);
    if (flags === 1) {
      if ([bitmap, sx, sy, sw, sh, ax, ay].some((field) => field !== 0)) return rejected(value, 1);
      continue;
    }
    if (!integer(bitmap, 0, bitmaps.length - 1)) return rejected(value, 1);
    const source = bitmaps[bitmap]!;
    if (sw <= 0 || sh <= 0 || sx < 0 || sy < 0 || sx + sw > source.width || sy + sh > source.height) {
      return rejected(value, 8);
    }
    if (ax < 0 || ax > sw || ay < 0 || ay > sh) return rejected(value, 8);
  }
  const seenSockets = new Set<string>();
  for (let offset = 0; offset < sockets.length; offset += 5) {
    const actor = sockets[offset]!;
    const socket = sockets[offset + 1]!;
    const x = sockets[offset + 2]!;
    const y = sockets[offset + 3]!;
    const rot = sockets[offset + 4]!;
    if (!integer(actor, 0, context.actorCount - 1) || !integer(socket) || !allowedSockets.has(socket)) {
      return rejected(value, 1);
    }
    if (Math.abs(x) > MAX_SOCKET_COORDINATE || Math.abs(y) > MAX_SOCKET_COORDINATE || Math.abs(rot) > 2 * Math.PI) {
      return rejected(value, 8);
    }
    const key = `${actor}:${socket}`;
    if (seenSockets.has(key)) return rejected(value, 1);
    seenSockets.add(key);
    const count = (socketCounts.get(actor) ?? 0) + 1;
    if (count > MAX_ACTOR_SOCKETS) return rejected(value, 1);
    socketCounts.set(actor, count);
  }
  for (let offset = 0; offset < events.length; offset += 2) {
    const actor = events[offset]!;
    const event = events[offset + 1]!;
    if (!integer(actor, 0, context.actorCount - 1) || !integer(event) || !allowedEvents.has(event)) {
      return rejected(value, 1);
    }
    const count = (eventCounts.get(actor) ?? 0) + 1;
    if (count > MAX_ACTOR_EVENTS) return rejected(value, 1);
    eventCounts.set(actor, count);
  }
  return {
    ok: true,
    record: value as unknown as ValidFrame,
  };
}

function bitsetIndices(value: unknown, size: number): Set<number> | null {
  if (!(value instanceof Uint32Array) || value.length !== Math.ceil(size / 32)) return null;
  const indices = new Set<number>();
  for (let word = 0; word < value.length; word += 1) {
    const bits = value[word]!;
    for (let bit = 0; bit < 32; bit += 1) {
      const index = word * 32 + bit;
      if ((bits & (1 << bit)) !== 0) {
        if (index >= size) return null;
        indices.add(index);
      }
    }
  }
  return indices.size <= 32 ? indices : null;
}

export function validateGateRecord(value: unknown, context: RecordContext): RecordResult {
  if (!object(value) || typeof value.t !== "string") return rejected(value, 1);
  switch (value.t) {
    case "frame":
      return validateFrame(value, context);
    case "gate-ready":
    case "dead":
      return exact(value, ["t"]) ? { ok: true, record: value as unknown as GateReadyRecord | DeadRecord } : rejected(value, 1);
    case "ready": {
      if (!exact(value, ["t", "api", "slots"]) || !integer(value.api) || !(value.slots instanceof Uint8Array)) {
        return rejected(value, 1);
      }
      if (context.expectedApi !== undefined && value.api !== context.expectedApi) return rejected(value, 4);
      const expected = context.expectedReadySlots;
      if (expected && (value.slots.length !== expected.length || value.slots.some((slot, i) => slot !== expected[i]))) {
        return rejected(value, 4);
      }
      return { ok: true, record: value as unknown as ReadyRecord };
    }
    case "inited": {
      if (!exact(value, ["t", "slot", "rigs", "sockets", "events"]) || !integer(value.slot)) {
        return rejected(value, 1);
      }
      if (context.initSlotCount !== undefined && !integer(value.slot, 0, context.initSlotCount - 1)) {
        return rejected(value, 3);
      }
      const sizes = context.vocabularySizes;
      if (!sizes) return rejected(value, 1);
      const rigs = bitsetIndices(value.rigs, sizes.rigs);
      const sockets = bitsetIndices(value.sockets, sizes.sockets);
      const events = bitsetIndices(value.events, sizes.events);
      if (!rigs || !sockets || !events) return rejected(value, 1);
      return { ok: true, record: value as unknown as InitedRecord };
    }
    case "error":
      return exact(value, ["t", "code", "fatal"]) && integer(value.code, 0, 5) && typeof value.fatal === "boolean"
        ? { ok: true, record: value as unknown as ErrorRecord }
        : rejected(value, 1);
    case "violation":
      return exact(value, ["t", "code"]) && integer(value.code, 1, 9)
        ? { ok: true, record: value as unknown as ViolationRecord }
        : rejected(value, 1);
    default:
      return rejected(value, 1);
  }
}

export function closeFrame(frame: Pick<FrameRecord, "bitmaps"> | null | undefined): void {
  closeBitmaps(frame);
}
