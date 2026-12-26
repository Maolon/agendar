import { readdir, readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const STYLES = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../styles");
const SCENE = new Set(["agent-studio.css", "studio-shell.css"]);

describe("cursor", () => {
  it("keeps the native arrow on rows, cards and buttons; only text links show the hand", async () => {
    const offenders: string[] = [];
    for (const file of (await readdir(STYLES)).filter((name) => name.endsWith(".css") && !SCENE.has(name))) {
      const css = await readFile(path.join(STYLES, file), "utf8");
      for (const match of css.matchAll(/([^{}]*)\{([^{}]*)\}/g)) {
        const [, selector = "", body = ""] = match;
        if (/cursor:\s*pointer/.test(body) && !selector.includes("link") && !/text-decoration:\s*underline/.test(body)) offenders.push(`${file}: ${selector.trim()}`);
      }
    }
    expect(offenders).toEqual([]);
  });
});
