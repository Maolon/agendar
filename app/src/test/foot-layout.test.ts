// @vitest-environment node
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const LAYOUT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../styles/layout.css");

function rule(css: string, selector: string): string {
  const start = css.indexOf(`\n${selector} {`);
  if (start < 0) throw new Error(`no rule ${selector}`);
  const open = css.indexOf("{", start);
  return css.slice(open + 1, css.indexOf("}", open));
}

describe("sidebar footer layout", () => {
  it("never wraps, so a status tag change cannot make the footer taller", async () => {
    const css = await readFile(LAYOUT, "utf8");
    const row = rule(css, ".foot-status");
    expect(row).toMatch(/flex-wrap:\s*nowrap/);
    expect(row).toMatch(/white-space:\s*nowrap/);
    expect(css).not.toMatch(/\.foot-status\s*\{[^}]*flex-wrap:\s*wrap/);
    expect(rule(css, ".foot-item .foot-text")).toMatch(/text-overflow:\s*ellipsis/);
  });

  it("lets the agents label give way first: the status tag never shrinks beside it", async () => {
    const css = await readFile(LAYOUT, "utf8");
    const agents = rule(css, ".foot-item.foot-agents");
    expect(agents).toMatch(/flex:\s*0 1 auto/);
    expect(agents).toMatch(/overflow:\s*hidden/);
    expect(rule(css, ".foot-item.foot-tag")).toMatch(/flex:\s*0 0 auto/);
    expect(rule(css, ".foot-tag")).toMatch(/max-width:\s*100%/);
    for (const match of css.matchAll(/([^{}]*\.foot-(?:tag|agents)[^{}]*)\{([^}]*)\}/g)) {
      const [, selector, body] = match;
      if (/\bflex(-shrink)?:/.test(body!)) {
        expect(`${selector!.trim()} {${body}}`).toMatch(
          /foot-agents[^{]*\{[^}]*flex:\s*0 1 auto|foot-tag[^{]*\{[^}]*flex:\s*0 0 auto/,
        );
      }
    }
  });
});
