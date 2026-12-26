import { afterEach, describe, expect, it, vi } from "vitest";
import { paintRoom, type PaintFrame } from "../components/AgentStudio";
import type { ValidFrame } from "../plugins/records";
import { buildStudioScene } from "../studio/scene";
import { actorPlacement, deriveActors, settleStudio, syncStudio } from "../studio/fsm";
import { CHAR_H, project } from "../studio/projection";
import { StaticLayerCache } from "../studio/paint";
import { fakeContext, studioPackFixture, studioSnapshot } from "./studioFixtures";

function setup() {
  const snapshot = studioSnapshot();
  const actors = deriveActors(snapshot);
  const scene = buildStudioScene(snapshot, actors, null);
  const settled = settleStudio(syncStudio(scene.layout, actors));
  const actor = settled.actors.find((entry) => entry.phase !== "hidden")!;
  return { sim: { ...settled, actors: [actor] }, scene, actor };
}

function frame(actorId: string, record: ValidFrame): PaintFrame {
  const { sim, scene } = setup();
  return {
    sim,
    scene,
    pack: null,
    lighting: "day",
    still: true,
    highlight: null,
    showGrid: false,
    pointer: null,
    epoch: 1,
    plugin: { epoch: 1, scale: 2, actorIds: [actorId], record },
  };
}

function cache(): StaticLayerCache {
  return {
    blit: (
      ctx: CanvasRenderingContext2D,
      _key: string,
      _w: number,
      _h: number,
      paint: (layer: CanvasRenderingContext2D) => void,
    ) => paint(ctx),
  } as unknown as StaticLayerCache;
}

describe("plugin compositing in paintRoom", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("draws the returned src at current feet minus anchor/scale", () => {
    const { sim, actor } = setup();
    const bitmap = { width: 96, height: 128, close: vi.fn() };
    const record = {
      t: "frame",
      seq: 1,
      epoch: 1,
      bitmaps: [bitmap],
      actors: new Float32Array([0, 0, 0, 96, 128, 48, 124, 0]),
      sockets: new Float32Array(),
      events: new Uint16Array(),
      stats: new Float32Array(4),
    } as ValidFrame;
    const calls: unknown[][] = [];
    const ctx = fakeContext();
    ctx.drawImage = vi.fn((...args: unknown[]) => { calls.push(args); });
    paintRoom(ctx, cache(), 1200, 800, 1, frame(actor.id, record));

    const call = calls.find((args) => args[0] === bitmap);
    const place = actorPlacement(sim.actors[0]!);
    const feet = project(place.x, place.z);
    feet.y += place.sink * CHAR_H;
    expect(call).toEqual([bitmap, 0, 0, 96, 128, feet.x - 48 / 2, feet.y - 124 / 2, 96 / 2, 128 / 2]);
    expect(bitmap.close).not.toHaveBeenCalled();
  });

  it("uses the static sprite for declined, missing or stale plugin output", async () => {
    class DecodedImage {
      complete = true;
      naturalWidth = 8 * 192;
      naturalHeight = 12 * 208;
      width = this.naturalWidth;
      height = this.naturalHeight;
      onload: (() => void) | null = null;
      onerror: (() => void) | null = null;
      src = "";
    }
    vi.stubGlobal("Image", DecodedImage);
    const { sim, scene, actor } = setup();
    const url = `data:image/webp;base64,${btoa("plugin-fallback")}`;
    const pack = studioPackFixture({ sprites: { claude_code: url } });
    const bitmap = { width: 96, height: 128, close: vi.fn() };
    const record = {
      t: "frame",
      seq: 1,
      epoch: 1,
      bitmaps: [bitmap],
      actors: new Float32Array(8),
      sockets: new Float32Array(),
      events: new Uint16Array(),
      stats: new Float32Array(4),
    } as ValidFrame;
    record.actors[7] = 1;
    const calls: unknown[][] = [];
    const ctx = fakeContext();
    ctx.drawImage = vi.fn((...args: unknown[]) => { calls.push(args); });
    const paint = frame(actor.id, record);
    paint.sim = sim;
    paint.scene = scene;
    paint.pack = pack;
    paintRoom(ctx, cache(), 1200, 800, 1, paint);
    paintRoom(ctx, cache(), 1200, 800, 1, paint);
    await Promise.resolve();
    paintRoom(ctx, cache(), 1200, 800, 1, paint);
    expect(calls.some((args) => args[0] instanceof DecodedImage)).toBe(true);
    expect(calls.some((args) => args[0] === bitmap)).toBe(false);
  });
});
