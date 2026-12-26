import { describe, expect, it } from "vitest";
import { parseInline } from "../state/markdown";

describe("markdown report asset syntax", () => {
  it("parses safe asset:<name> references as asset nodes", () => {
    const nodes = parseInline("See ![hover loop](asset:demo.gif) and ![flow](asset:clip_01.mp4)");
    expect(nodes).toEqual([
      { kind: "text", text: "See " },
      { kind: "asset", alt: "hover loop", name: "demo.gif" },
      { kind: "text", text: " and " },
      { kind: "asset", alt: "flow", name: "clip_01.mp4" },
    ]);
  });

  it("rejects traversal and unsafe paths in asset: references", () => {
    const nodes = parseInline("![bad](asset:../secret.gif) ![slash](asset:dir/a.mp4)");
    expect(nodes).toEqual([
      { kind: "image", alt: "bad", href: null },
      { kind: "text", text: " " },
      { kind: "image", alt: "slash", href: null },
    ]);
  });
});
