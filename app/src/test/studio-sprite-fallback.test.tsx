import { render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThemePack } from "../api/types";
import { AgentStudio } from "../components/AgentStudio";
import { fakeContext, studioPackFixture, studioSnapshot } from "./studioFixtures";

const SHEET = (key: string) => `data:image/webp;base64,${btoa(`sheet-${key}`)}`;

class DecodedImage {
  complete = true;
  naturalWidth = 8 * 192;
  naturalHeight = 12 * 208;
  width = this.naturalWidth;
  height = this.naturalHeight;
  onload: (() => void) | null = null;
  onerror: (() => void) | null = null;
  private url = "";
  get src() {
    return this.url;
  }
  set src(url: string) {
    this.url = url;
    queueMicrotask(() => this.onload?.());
  }
}

describe("Studio after the in-tree skeletal engine was removed", () => {
  let drawn: string[];

  beforeEach(() => {
    drawn = [];
    const ctx = fakeContext() as unknown as Record<string, unknown>;
    ctx.drawImage = (img: unknown) => {
      if (img instanceof DecodedImage) drawn.push(img.src);
    };
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(ctx as never);
    vi.stubGlobal("Image", DecodedImage);
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("draws the static sprites of an ai-chan-studio pack that still carries a `rigs` key", async () => {
    const sprites = { claude_code: SHEET("claude_code"), codex: SHEET("codex"), gemini: SHEET("gemini"), dsh: SHEET("dsh") };
    const pack = { ...studioPackFixture({ sprites }), rigs: { codex: { manifest: {}, pages: ["data:image/webp;base64,AA=="] } } } as ThemePack;
    render(<AgentStudio mode="room" snapshot={studioSnapshot()} motion={false} activePack={pack} onSelect={vi.fn()} />);
    await waitFor(() => expect(drawn).toContain(sprites.claude_code));
    expect(drawn.some((src) => src.includes("AA=="))).toBe(false);
  });
});
