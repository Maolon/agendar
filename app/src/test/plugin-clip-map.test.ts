import { describe, expect, it } from "vitest";
import type { CardinalFacing } from "../api/types";
import type { VocabV1 } from "../plugins/v1";
import vocabJson from "../plugins/vocab-v1.json";
import { CLIP_MAP_V1, mapSimClip, type SimClipState } from "../plugins/clipMap";

const vocab = vocabJson as VocabV1;
const SIM_CLIPS = [
  "idle", "idle_back", "idle_left", "idle_right", "walk_left", "walk_right", "walk_up", "walk_down", "sit_work", "sit_back",
  "sit_front", "sit_left", "sit_right", "tea_sip", "browse", "gaze", "alert", "wave", "jump",
];
const FACINGS: CardinalFacing[] = ["up", "down", "left", "right"];
const at = (s: Partial<SimClipState> & Pick<SimClipState, "clip">): SimClipState => ({
  facing: "left", seated: false, talking: false, reading: false, ...s,
});

describe("studio.actors/1 clip mapping (host data, Appendix A)", () => {
  it("covers every simulation clip and only targets vocabulary clips", () => {
    expect(CLIP_MAP_V1.format).toBe("agendar-plugin-clipmap/1");
    expect(CLIP_MAP_V1.vocab).toBe(vocab.format);
    expect(Object.keys(CLIP_MAP_V1.simClips).sort()).toEqual([...SIM_CLIPS].sort());
    const clips = new Set(vocab.clips.map((c) => c.name));
    for (const rule of Object.values(CLIP_MAP_V1.simClips)) {
      for (const r of [rule, rule.seated, rule.reading]) {
        if (!r) continue;
        expect(clips.has(r.clip)).toBe(true);
        if (r.talking) expect(clips.has(r.talking)).toBe(true);
      }
    }
  });

  it("maps cell clips to semantic clips with the Appendix A facings", () => {
    expect(mapSimClip(at({ clip: "idle_back", talking: true }))).toEqual({ clip: "chat", facing: "up", posture: "stand" });
    expect(mapSimClip(at({ clip: "walk_right" }))).toEqual({ clip: "walk", facing: "right", posture: "stand" });
    expect(mapSimClip(at({ clip: "sit_work", seated: true, talking: true }))).toEqual({ clip: "sit_work", facing: "up", posture: "sit" });
    expect(mapSimClip(at({ clip: "sit_front", seated: true, talking: true }))).toEqual({ clip: "sit_chat", facing: "down", posture: "sit" });
    expect(mapSimClip(at({ clip: "tea_sip", facing: "right" }))).toEqual({ clip: "tea", facing: "right", posture: "stand" });
    expect(mapSimClip(at({ clip: "jump", facing: "up" }))).toEqual({ clip: "jump", facing: "down", posture: "stand" });
  });

  it("reads a book sideways while browsing, else browses facing up", () => {
    expect(mapSimClip(at({ clip: "browse", reading: true, facing: "left" })).clip).toBe("read");
    expect(mapSimClip(at({ clip: "browse", reading: true, facing: "left" })).facing).toBe("left");
    expect(mapSimClip(at({ clip: "browse", reading: true, facing: "up" })).facing).toBe("right");
    expect(mapSimClip(at({ clip: "browse", facing: "left" }))).toEqual({ clip: "browse", facing: "up", posture: "stand" });
  });

  it("keeps a seated alert or wave seated, waving, and never facing away", () => {
    for (const facing of FACINGS) {
      const standing = mapSimClip(at({ clip: "alert", facing }));
      expect(standing).toEqual({ clip: "alert", facing: "down", posture: "stand" });
      const seated = mapSimClip(at({ clip: "alert", facing, seated: true }));
      expect(seated).toEqual({ clip: "wave", facing: facing === "up" ? "down" : facing, posture: "sit" });
      expect(mapSimClip(at({ clip: "wave", facing }))).toEqual({ clip: "wave", facing, posture: "stand" });
      expect(mapSimClip(at({ clip: "wave", facing, seated: true })).facing).toBe(facing === "up" ? "down" : facing);
    }
  });

  it("idles in place on an unknown clip", () => {
    expect(mapSimClip(at({ clip: "bogus" as never, facing: "right", talking: true }))).toEqual({ clip: "idle", facing: "right", posture: "stand" });
  });
});
