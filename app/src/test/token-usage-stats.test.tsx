import { render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import type { ProjectStats, TokenUsage } from "../api/types";
import { formatClockTime } from "../api/format";
import { ProjectStatsRow } from "../components/ProjectStatsRow";
import { I18nProvider } from "../i18n";

const STATS: ProjectStats = {
  agents_running: 1,
  agents_idle: 0,
  agents_stalled: 0,
  finished_24h: 2,
  agent_ms_24h: 30 * 60000,
  median_step_ms: 12 * 60000,
  timed_steps: 2,
  instant_excluded: 0,
};

const DAY: TokenUsage = {
  input: 2_000_000,
  cache_write: 6_000_000,
  cache_read: 328_000_000,
  output: 1_500_000,
};

function tile(tokens: TokenUsage | undefined): HTMLElement {
  render(<ProjectStatsRow stats={{ ...STATS, ...(tokens ? { tokens } : {}) }} />);
  return document.querySelector<HTMLElement>('dl.pstats > [data-stat="tokens"]')!;
}

const value = (el: HTMLElement) => el.querySelector(".pstat-v")?.textContent;
const note = (el: HTMLElement) => el.querySelector(".pstat-n")?.textContent;

function inLanguage(language: string, tokens: TokenUsage): HTMLElement {
  render(
    <I18nProvider preference={language}>
      <ProjectStatsRow stats={{ ...STATS, tokens }} />
    </I18nProvider>,
  );
  return document.querySelector<HTMLElement>('dl.pstats > [data-stat="tokens"]')!;
}

afterEach(() => {
  render(<I18nProvider preference="en">{null}</I18nProvider>);
});

describe("tokens on the telemetry rail", () => {
  it("leads with new tokens (input + cache write + output), not the total", () => {
    const el = tile(DAY);
    expect(value(el)).toBe("9.5M");
    expect(el.querySelector("dt")?.textContent).toBe("new tokens · 24h");
    expect(el).not.toHaveAttribute("data-empty");
  });

  it("never adds reasoning on top of output", () => {
    const el = tile({ ...DAY, reasoning: 1_000_000 });
    expect(value(el)).toBe("9.5M");
  });

  it("puts the cache reads on the rail itself, not only in the hover text", () => {
    const el = tile(DAY);
    const n = el.querySelector(".pstat-n");
    expect(n?.textContent).toBe("+ 328M cached");
    expect(n?.closest("dd")).not.toBeNull();
  });

  it("says the cache note in Chinese", () => {
    const hans = inLanguage("zh-Hans", DAY);
    expect(note(hans)).toBe("另有缓存 328M");
    expect(hans.querySelector("dt")?.textContent).toBe("24 小时新增 tokens");
    expect(hans.getAttribute("title")).toContain("输入 2M · 缓存写入 6M · 输出 1.5M · 缓存读取 328M");
  });

  it("says the cache note in Traditional Chinese", () => {
    const hant = inLanguage("zh-Hant", DAY);
    expect(note(hant)).toBe("另有快取 328M");
    expect(hant.querySelector("dt")?.textContent).toBe("24 小時新增 tokens");
    expect(hant.getAttribute("title")).toContain("輸入 2M · 快取寫入 6M · 輸出 1.5M · 快取讀取 328M");
  });

  it("marks partial coverage with ≥ and names the reasons on hover", () => {
    const el = tile({ ...DAY, coverage: "partial", partial_reasons: ["agy db locked", "codex log truncated"] });
    expect(value(el)).toBe("≥9.5M");
    expect(el.getAttribute("title")).toContain("partial (agy db locked, codex log truncated)");
  });

  it("marks partial coverage without reasons too", () => {
    const el = tile({ ...DAY, coverage: "partial" });
    expect(value(el)).toBe("≥9.5M");
    expect(el.getAttribute("title")).toMatch(/ · partial$/);
  });

  it("does not prefix complete coverage", () => {
    const el = tile({ ...DAY, coverage: "complete" });
    expect(value(el)).toBe("9.5M");
    expect(el.getAttribute("title")).not.toContain("partial");
  });

  it("omits the cached note when nothing was read from the cache", () => {
    const el = tile({ ...DAY, cache_read: 0 });
    expect(value(el)).toBe("9.5M");
    expect(el.querySelector(".pstat-n")).toBeNull();
    expect(el.textContent).not.toContain("cached");
    expect(el.getAttribute("title")).toContain("0 cache read");
  });

  it("shows — with the no-logs note when there are no tokens", () => {
    const el = tile(undefined);
    expect(value(el)).toBe("—");
    expect(el).toHaveAttribute("data-empty", "true");
    expect(note(el)).toBe("no agent logs found");
  });

  it("shows — when coverage is unavailable and nothing was counted", () => {
    const el = tile({ input: 0, cache_write: 0, cache_read: 0, output: 0, coverage: "unavailable" });
    expect(value(el)).toBe("—");
    expect(el).toHaveAttribute("data-empty", "true");
    expect(note(el)).toBe("no agent logs found");
  });

  it("breaks the figure down fully on hover", () => {
    const through = "2026-11-27T08:40:00Z";
    const el = tile({
      ...DAY,
      reasoning: 400_000,
      through,
      by_harness: [
        { harness: "agy", input: 800_000, cache_write: 2_500_000, cache_read: 120_000_000, output: 500_000, requests: 40 },
        {
          harness: "claude",
          input: 1_200_000,
          cache_write: 3_500_000,
          cache_read: 208_000_000,
          output: 1_000_000,
          reasoning: 400_000,
          requests: 90,
        },
      ],
    });
    const title = el.getAttribute("title")!;
    expect(title.startsWith("new tokens · 24h: ")).toBe(true);
    expect(title).toContain("2M input");
    expect(title).toContain("6M cache write");
    expect(title).toContain("1.5M output (400K reasoning)");
    expect(title).toContain("328M cache read");
    expect(title).toContain("agy 3.8M, claude 5.7M");
    expect(title).toContain(`through ${formatClockTime(through)}`);
  });

  it("leaves reasoning, harnesses and through out when they are not reported", () => {
    const title = tile(DAY).getAttribute("title")!;
    expect(title).toBe("new tokens · 24h: 2M input · 6M cache write · 1.5M output · 328M cache read");
  });

});
