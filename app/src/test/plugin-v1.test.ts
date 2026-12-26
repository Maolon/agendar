import { describe, expect, it } from "vitest";
import type {
  ActorOut,
  FrameRecord,
  GateToHost,
  Hello,
  PluginManifest,
  PluginModule,
  StandalonePluginPack,
  Tick,
  VocabV1,
} from "../plugins/v1";
import vocabJson from "../plugins/vocab-v1.json";

const vocab = vocabJson as VocabV1;
const names = (list: { name: string }[]) => list.map((entry) => entry.name);

describe("plugin interface v1 vocabulary", () => {
  it("lists the host vocabularies in their frozen index order", () => {
    expect(vocab.format).toBe("agendar-plugin-vocab/1");
    expect(names(vocab.postures)).toEqual(["stand", "sit"]);
    expect(names(vocab.facings)).toEqual(["up", "down", "left", "right"]);
    expect(names(vocab.clips)).toEqual([
      "idle", "chat", "walk", "sit_work", "sit_idle", "sit_chat", "tea", "read", "browse", "gaze", "alert", "wave", "jump",
    ]);
    expect(names(vocab.events)).toEqual(["tea_steam", "steam", "footstep", "step", "dust", "sparkle", "glint", "star"]);
    expect(names(vocab.sockets)).toEqual(["hand_r", "hand_l", "head_top", "mouth", "back", "feet", "bubble"]);
    expect(vocab.props).toEqual([]);
    expect(names(vocab.rigKeys)).toEqual([
      "claude_code", "codex", "dsh", "gemini", "agy", "generic", "pi", "herdr", "opencode", "cursor", "default", "fallback",
    ]);
    expect(vocab.rigPrecedence).toEqual(["character", "harness", "default", "fallback"]);
  });

  it("keeps every list unique and within the 32-entry vocabulary cap", () => {
    for (const list of [vocab.clips, vocab.events, vocab.sockets, vocab.props, vocab.rigKeys]) {
      expect(new Set(names(list)).size).toBe(list.length);
      expect(list.length).toBeLessThanOrEqual(32);
    }
    expect(vocab.postures.every((entry) => entry.status === "v1-frozen")).toBe(true);
    expect(vocab.facings.every((entry) => entry.status === "v1-frozen")).toBe(true);
  });

  it("maps every event to a socket in the vocabulary", () => {
    const sockets = new Set(names(vocab.sockets));
    for (const event of vocab.events) expect(sockets.has(event.defaultSocket)).toBe(true);
  });
});

describe("plugin interface v1 declarations", () => {
  it("type-check the manifest, messages and entry point", () => {
    const manifest = {
      id: "example.engine",
      version: "1.0.0",
      api: 1,
      slots: { "studio.actors": 1 },
      entry: "plugin/main.mjs",
      files: { "plugin/main.mjs": "0".repeat(64) },
      capabilities: ["webgl2"],
    } satisfies PluginManifest;
    const pack = { format: "agendar-plugin-pack/1", plugin: manifest } satisfies StandalonePluginPack;
    const hello = {
      t: "hello",
      nonce: "0".repeat(32),
      api: [1],
      slots: { "studio.actors": [1] },
      host: { version: "0.2.0", platform: "macos" },
      manifest: { id: manifest.id, version: manifest.version, api: 1, slots: manifest.slots, entry: manifest.entry },
      grants: ["webgl2"],
      files: { "plugin/main.mjs": "agendar-plugin://localhost/m/f" },
    } satisfies Hello;
    const tick = {
      t: "tick",
      seq: 0,
      epoch: 0,
      timeMs: 0,
      dtMs: 16,
      viewport: { cssW: 900, cssH: 600, dpr: 2, stage: { s: 0.5, ox: 0, oy: 0 }, viewLeft: 0, viewRight: 1536 },
      lighting: "day",
      still: false,
      slots: { "studio.actors": { actors: [] } },
    } satisfies Tick;
    const outputs: ActorOut[] = [{ declined: true }, { bitmap: 0, src: [0, 0, 64, 64], anchor: [32, 60] }];
    const dead: GateToHost = { t: "dead" };
    const record = (rec: FrameRecord) => rec.actors.length / 8;
    const plugin: PluginModule = { activate: () => undefined };
    expect(pack.plugin.id).toBe(hello.manifest.id);
    expect(tick.slots["studio.actors"].actors).toHaveLength(0);
    expect(outputs).toHaveLength(2);
    expect(dead.t).toBe("dead");
    expect(typeof record).toBe("function");
    expect(typeof plugin.activate).toBe("function");
  });
});
