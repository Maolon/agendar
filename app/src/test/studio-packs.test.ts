import { describe, expect, it } from "vitest";
import type { ThemePack } from "../api/types";
import { DEFAULT_SALON_LAYOUT } from "../studio/defaultLayout";
import { resolveStudioPack, studioChromeTokens, studioPacks } from "../studio/packs";
import { selectLayout, selectRoomBackground, packPropFor } from "../studio/scene";
import { canonicalFor, gazeCell, gazeSector, packSpriteEntry, resolveSpriteSheetLayout, spriteKeysFor } from "../studio/sprites";
import { IMG, IMG_LIGHT, studioPackFixture } from "./studioFixtures";

const tokensOnly: ThemePack = { id: "pack:paper", slug: "paper", name: "Paper", tokens: { "--page": "#fff" }, plugins: [], plugin_errors: [] };

describe("studio_pack resolution", () => {
  it("auto picks the first local pack with sheets, preferring a v4 layout, then canonical sheets", () => {
    const plain = studioPackFixture({ id: "pack:a", slug: "a", name: "A", sprites: { mystery: IMG } });
    const canonical = studioPackFixture({ id: "pack:b", slug: "b", name: "B" });
    const v4 = studioPackFixture({ id: "pack:c", slug: "c", name: "C", layout: DEFAULT_SALON_LAYOUT });
    expect(resolveStudioPack("auto", [tokensOnly, plain, canonical, v4])?.id).toBe("pack:c");
    expect(resolveStudioPack(undefined, [tokensOnly, plain, canonical])?.id).toBe("pack:b");
    expect(resolveStudioPack("auto", [tokensOnly, plain])?.id).toBe("pack:a");
    expect(resolveStudioPack("auto", [tokensOnly])).toBeNull();
    expect(resolveStudioPack("auto", [])).toBeNull();
  });

  it("a saved built-in room means whichever pack is installed; pack:<slug> is that pack or nothing", () => {
    const pack = studioPackFixture();
    expect(resolveStudioPack("builtin:salon", [pack])).toBe(pack);
    expect(resolveStudioPack("builtin:salon", [])).toBeNull();
    expect(resolveStudioPack("pack:ai-chan-studio", [pack])).toBe(pack);
    expect(resolveStudioPack("pack:gone", [pack])).toBeNull();
    expect(resolveStudioPack("pack:paper", [tokensOnly])).toBeNull();
  });

  it("only a pack that brings a room, a layout, characters or a plugin is a layout", () => {
    const room: ThemePack = { ...tokensOnly, id: "pack:room", room: { background: IMG } };
    expect(studioPacks([tokensOnly, room, studioPackFixture()]).map((pack) => pack.id)).toEqual(["pack:room", "pack:ai-chan-studio"]);
    expect(resolveStudioPack("auto", [tokensOnly, room])?.id).toBe("pack:room");
    expect(studioPacks(null)).toEqual([]);
  });

  it("scopes only sanitized --st-* tokens to the shell", () => {
    const pack = studioPackFixture({ tokens: { "--page": "#101820", "--st-brass": "#d4af37", "--st-ink": "url(x)" } });
    expect(studioChromeTokens(pack)).toEqual({ "--st-brass": "#d4af37" });
    expect(studioChromeTokens(null)).toEqual({});
  });
});

describe("pack art only with a v4 layout", () => {
  it("uses the pack layout when valid, else the built-in salon with the errors surfaced", () => {
    expect(selectLayout(null)).toMatchObject({ source: "builtin", errors: [] });
    expect(selectLayout(studioPackFixture({ layout: DEFAULT_SALON_LAYOUT }))).toMatchObject({ source: "pack", errors: [] });
    const broken = studioPackFixture({ layout_errors: ['placements[3] "tea": approach (13,10) is blocked by "sofa"'] });
    expect(selectLayout(broken)).toMatchObject({ source: "builtin", errors: ['placements[3] "tea": approach (13,10) is blocked by "sofa"'] });
    const bad = structuredClone(DEFAULT_SALON_LAYOUT);
    bad.placements.push({ id: "x", type: "workstation", at: [1, 3] });
    const choice = selectLayout(studioPackFixture({ layout: bad }));
    expect(choice.source).toBe("builtin");
    expect(choice.errors.some((e) => e.includes("overlaps"))).toBe(true);
  });

  it("never draws a legacy one-point room image or v3 props into the parallel stage", () => {
    const legacy = studioPackFixture({ room: { modular: true, background: IMG, background_light: IMG_LIGHT, props: { desk: { image: IMG, w: 0.2, h: 0.2, foot_y: 0.9, layer: "sorted" } } } });
    expect(selectRoomBackground(legacy, { packArt: false }, "day")).toBeNull();
    expect(packPropFor(legacy, { packArt: false }, "desk")).toBeNull();
    expect(selectRoomBackground(legacy, { packArt: true }, "day")).toBe(IMG_LIGHT);
    expect(selectRoomBackground(legacy, { packArt: true }, "night")).toBe(IMG);
    expect(packPropFor(legacy, { packArt: true }, "desk")).toMatchObject({ image: IMG });
  });
});

describe("character sheets", () => {
  it("falls back harness → character → nearest canonical in the same pack → default/fallback → none", () => {
    expect(canonicalFor("agy")).toBe("gemini");
    expect(canonicalFor("cursor")).toBe("claude_code");
    expect(spriteKeysFor("default", "opencode")).toEqual(["opencode", "default", "claude_code", "fallback"]);
    const pack = studioPackFixture({ sprites: { gemini: IMG, claude_code: IMG_LIGHT }, sprite_layouts: { gemini: { format: "studio-chibi-v2", cols: 8, rows: 12, cell_w: 192, cell_h: 208 } } });
    expect(packSpriteEntry(pack, "agy", "agy")).toMatchObject({ key: "gemini", url: IMG, layout: { format: "studio-chibi-v2" } });
    expect(packSpriteEntry(pack, "default", "pi")).toMatchObject({ key: "claude_code", url: IMG_LIGHT });
    expect(packSpriteEntry(studioPackFixture({ sprites: { fallback: IMG } }), "codex", "codex")?.key).toBe("fallback");
    expect(packSpriteEntry(studioPackFixture({ sprites: { codex: "https://evil.example/x.png" } }), "codex", "codex")).toBeNull();
    expect(packSpriteEntry(null, "codex", "codex")).toBeNull();
  });

  it("detects v1, v2 and Codex grids, honors explicit metadata, and rejects anything else", () => {
    expect(resolveSpriteSheetLayout({ naturalWidth: 768, naturalHeight: 1248 })).toMatchObject({ format: "studio-chibi-v1", cols: 4, rows: 6, cellW: 192, cellH: 208, footPad: 0.06 });
    expect(resolveSpriteSheetLayout({ naturalWidth: 1536, naturalHeight: 2496 })).toMatchObject({ format: "studio-chibi-v2", cols: 8, rows: 12, cellW: 192 });
    const pet2 = resolveSpriteSheetLayout({ naturalWidth: 1536, naturalHeight: 2288 })!;
    expect(pet2).toMatchObject({ format: "codex-pet-v2", rows: 11 });
    expect(pet2.gaze).toEqual({ row: 9, perRow: 8, sectors: 16 });
    expect(resolveSpriteSheetLayout({ naturalWidth: 1536, naturalHeight: 1872 })).toMatchObject({ format: "codex-pet-v1", rows: 9 });
    expect(resolveSpriteSheetLayout({ naturalWidth: 128, naturalHeight: 192 })).toBeNull();
    expect(resolveSpriteSheetLayout(null)).toBeNull();
    const explicit = resolveSpriteSheetLayout(null, { format: "studio-chibi-v2", cols: 8, rows: 12, cell_w: 192, cell_h: 208, foot_pad: 0.1, frames: [8, 8, 8, 8, 8, 4, 6, 6, 6, 4, 6, 6] })!;
    expect(explicit.footPad).toBe(0.1);
    expect(explicit.rig.sitWork).toEqual({ row: 5, frames: 4 });
    expect(explicit.rig.sitFront).toEqual({ row: 6, frames: 6 });
  });

  it("maps a pointer to 16 clockwise gaze sectors on Codex v2 sheets", () => {
    expect(gazeSector(0, -10)).toBe(0);
    expect(gazeSector(10, 0)).toBe(4);
    expect(gazeSector(0, 10)).toBe(8);
    expect(gazeSector(-10, 0)).toBe(12);
    const pet2 = resolveSpriteSheetLayout({ naturalWidth: 1536, naturalHeight: 2288 })!;
    expect(gazeCell(pet2, 9)).toEqual({ col: 1, row: 10, mirror: false });
    expect(gazeCell(resolveSpriteSheetLayout({ naturalWidth: 768, naturalHeight: 1248 })!, 3)).toBeNull();
  });
});
