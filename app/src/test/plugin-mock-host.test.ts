import { describe, expect, it, vi } from "vitest";
import { MockPluginHost, type MockViewport } from "../../plugin-kit/mockHost";
import type { MockFault } from "../../plugin-kit/mockGate";
import type { SentinelStorage } from "../plugins/sentinel";
import { buildStudioScene } from "../studio/scene";
import { deriveActors, settleStudio, syncStudio } from "../studio/fsm";
import { studioSnapshot } from "./studioFixtures";

class MemoryStorage implements SentinelStorage {
  values = new Map<string, string>();
  getItem(key: string) { return this.values.get(key) ?? null; }
  setItem(key: string, value: string) { this.values.set(key, value); }
  removeItem(key: string) { this.values.delete(key); }
}

const bitmapFactory = () => ({ width: 96, height: 128, close: vi.fn() });
const viewport: MockViewport = {
  cssW: 1200,
  cssH: 800,
  dpr: 1,
  stage: { s: 1, ox: 0, oy: 0 },
  viewLeft: 0,
  viewRight: 1536,
};

function simulation() {
  const snapshot = studioSnapshot();
  const actors = deriveActors(snapshot);
  const scene = buildStudioScene(snapshot, actors, null);
  return settleStudio(syncStudio(scene.layout, actors));
}

function host(storage = new MemoryStorage()) {
  return new MockPluginHost({ storage, bitmapFactory, digest: "mock-v1" });
}

describe("in-process mock host", () => {
  it("produces valid box frames through actor building, credits and validation", () => {
    const mock = host();
    mock.advance(0, simulation(), viewport);
    const paint = mock.paint(0);
    expect(paint).not.toBeNull();
    expect(paint!.actorIds.length).toBeGreaterThan(0);
    expect(paint!.record.bitmaps.length).toBeLessThanOrEqual(4);
    expect(mock.isOff).toBe(false);
    mock.dispose(true);
  });

  it("turns hostile mock records off and falls back without serving their bitmaps", () => {
    const faults: MockFault[] = ["wrong-seq", "wrong-epoch", "extra-key", "bad-geometry", "bitmap-cap", "duplicate", "extra-credit"];
    for (const fault of faults) {
      const mock = host();
      mock.advance(0, simulation(), viewport);
      mock.failNext(fault);
      mock.advance(20, simulation(), viewport);
      expect(mock.isOff, fault).toBe(true);
      expect(mock.paint(20), fault).toBeNull();
    }
  });

  it("retains crash marks across host instances and clears them on clean disposal", () => {
    const storage = new MemoryStorage();
    host(storage).dispose(true);
    const running = host(storage);
    running.advance(0, simulation(), viewport);
    expect(host(storage).isOff).toBe(true);
    running.dispose(true);
    const restarted = host(storage);
    expect(restarted.isOff).toBe(false);
    restarted.dispose(true);
  });
});
