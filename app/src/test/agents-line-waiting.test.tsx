import { render } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { ClaimState, FeatureState, ProjectState, Snapshot } from "../api/types";
import { Sidebar } from "../components/Sidebar";
import { TrayPopover } from "../components/TrayPopover";
import { I18nProvider, type LanguagePreference } from "../i18n";
import { agentCounts, agentsLine } from "../state/project";
import { FakeClient, makeProject, makeSnapshot, ulid } from "./fixtures";

const AT = "2026-02-10T14:00:00.000Z";
const HELD: ClaimState = { state: "held", since: AT, last_word: AT };
const ONE = ulid(821);
const TWO = ulid(822);

function step(node: string, overrides: Partial<FeatureState>): FeatureState {
  const base = makeProject("alpha").features["core/one"]!;
  return { ...base, node, title: node, depends_on: [], unblocks: [], gate: "open", progress: "doing", ...overrides };
}

const asking = (session: string, node = "ask") =>
  step(node, { liveness: "live", session, claim: { ...HELD, waiting_on: ulid(830) } });
const atWork = (session: string) => step("work", { liveness: "live", session, claim: HELD });
const silent = (session: string) => step("late", { liveness: "live", session, claim: { ...HELD, state: "stalled" } });

function project(features: FeatureState[], active: number, slug = "alpha"): ProjectState {
  const value = makeProject(slug, { features: Object.fromEntries(features.map((item) => [item.node, item])) });
  value.summary = { ...value.summary, slug, title: slug, active_agents: active, needs_count: 0 };
  value.needs_you = [];
  return value;
}

function snapshotOf(...projects: ProjectState[]): Snapshot {
  const snapshot = makeSnapshot({ withRescue: false });
  snapshot.state.projects = Object.fromEntries(projects.map((value) => [value.summary.slug, value]));
  snapshot.needs = [];
  snapshot.brief.delivered = [];
  return snapshot;
}

function tray(snapshot: Snapshot) {
  const { container, unmount } = render(
    <ClientContext.Provider value={new FakeClient()}>
      <TrayPopover snapshot={snapshot} canMutate onOpen={vi.fn()} onAnswered={vi.fn()} onRefresh={vi.fn()} />
    </ClientContext.Provider>,
  );
  const status = container.querySelector(".pop-status")!;
  const seen = {
    status: status.getAttribute("title") ?? status.textContent,
    names: [...container.querySelectorAll(".tray-card .tray-card-name")].map((row) => row.textContent),
    stillNames: [...container.querySelectorAll("[data-testid='tray-still'] .tray-card-name")].map((row) => row.textContent),
    stillLines: [...container.querySelectorAll("[data-testid='tray-still'] .tray-quiet-line")].map((row) => row.textContent),
    quietNames: [...container.querySelectorAll(".tray-quiet-list .tray-card-name")].map((row) => row.textContent),
    toggle: container.querySelector(".tray-quiet-toggle")?.textContent ?? null,
    lines: [...container.querySelectorAll(".tray-card-step-t")].map((row) => row.textContent),
    quiet: container.querySelector(".pop-quiet") !== null,
  };
  unmount();
  return seen;
}

function sidebar(snapshot: Snapshot): string {
  const { container, unmount } = render(
    <Sidebar snapshot={snapshot} selection={null} quietOpen={false} onSelect={vi.fn()} onToggleQuiet={vi.fn()} />,
  );
  const text = container.querySelector(".foot-agents .foot-text")!.textContent!;
  unmount();
  return text;
}

function inLanguage<T>(preference: LanguagePreference, run: () => T): T {
  render(<I18nProvider preference={preference}>{null}</I18nProvider>);
  try {
    return run();
  } finally {
    render(<I18nProvider preference="en">{null}</I18nProvider>);
  }
}

describe("an agent waiting on its own question is counted as waiting on the owner", () => {
  it("names the only agent as waiting on you, on the tray and the sidebar", () => {
    const value = project([asking(ONE)], 1);
    expect(agentCounts(value)).toEqual({ working: 0, stalled: 0, waiting: 1, idle: 0 });
    const seen = tray(snapshotOf(value));
    expect(seen.status).toBe("1 agent waiting on you");
    expect(seen.quiet).toBe(false);
    expect(seen.names).toEqual([]);
    expect(seen.stillLines).toEqual(["1 agent waiting on you"]);
    expect(sidebar(snapshotOf(value))).toBe("1 agent waiting on you");
  });

  it("lists only the moving project as moving, the waiting and idle ones under Not moving, the quiet one folded", () => {
    const idle = project([], 1, "aaa");
    const busy = project([atWork(TWO)], 1, "bbb");
    const waits = project([asking(ONE)], 1, "zzz");
    const hushed = project([], 0, "qqq");
    hushed.summary = { ...hushed.summary, variance: "quiet" };
    const seen = tray(snapshotOf(idle, busy, waits, hushed));
    expect(seen.names).toEqual(["bbb"]);
    expect(seen.lines).toEqual(["work"]);
    expect(seen.stillNames).toEqual(["aaa", "zzz"]);
    expect(seen.stillLines).toContain("1 agent waiting on you");
    expect(seen.toggle).toBe("1 quiet project");
    expect(seen.quietNames).toEqual([]);
    expect(seen.status).toBe("1 agent working · 1 agent waiting on you");
  });

  it("says it in three languages", () => {
    const one = { working: 0, stalled: 0, waiting: 1, idle: 0 };
    const mixed = { working: 1, stalled: 2, waiting: 2, idle: 1 };
    expect(agentsLine(one)).toBe("1 agent waiting on you");
    expect(agentsLine(mixed)).toBe("1 agent working · 2 agents waiting on you · 2 agents stalled");
    inLanguage("zh-Hans", () => {
      expect(agentsLine(one)).toBe("1 个 agent 在等你");
      expect(agentsLine(mixed)).toBe("1 个 agent 在工作 · 2 个 agent 在等你 · 2 个 agent 卡住了");
      expect(tray(snapshotOf(project([asking(ONE)], 1))).stillLines).toEqual(["1 个 agent 在等你"]);
    });
    inLanguage("zh-Hant", () => {
      expect(agentsLine(one)).toBe("1 個 agent 在等你");
      expect(agentsLine(mixed)).toBe("1 個 agent 運作中 · 2 個 agent 在等你 · 2 個 agent 卡住了");
    });
  });

  it("names one working and one waiting", () => {
    const value = project([atWork(ONE), asking(TWO)], 2);
    expect(agentCounts(value)).toEqual({ working: 1, stalled: 0, waiting: 1, idle: 0 });
    expect(sidebar(snapshotOf(value))).toBe("1 agent working · 1 agent waiting on you");
  });

  it("names waiting before stalled", () => {
    const value = project([silent(ONE), asking(TWO)], 2);
    expect(agentCounts(value)).toEqual({ working: 0, stalled: 1, waiting: 1, idle: 0 });
    expect(sidebar(snapshotOf(value))).toBe("1 agent waiting on you · 1 agent stalled");
    expect(tray(snapshotOf(value)).stillLines).toEqual(["1 agent waiting on you"]);
  });

  it("still says no agents are connected when none is", () => {
    for (const value of [project([], 0), project([asking(ONE)], 0), project([step("ask", { ...asking(ONE), liveness: "quiet" })], 0)]) {
      expect(agentCounts(value)).toEqual({ working: 0, stalled: 0, waiting: 0, idle: 0 });
      expect(sidebar(snapshotOf(value))).toBe("No agents connected");
      expect(tray(snapshotOf(value)).status).toBe("No agents connected");
    }
  });

  it("never counts more agents than are connected", () => {
    const cases: [FeatureState[], number][] = [
      [[asking(ONE)], 1],
      [[asking(ONE), asking(ONE, "ask2")], 1],
      [[asking(ONE), asking(TWO, "ask2")], 1],
      [[asking(ONE), asking(TWO, "ask2")], 2],
      [[asking(ONE), silent(TWO)], 1],
      [[asking(ONE), atWork(TWO)], 2],
      [[asking(ONE), atWork(TWO)], 1],
      [[asking(ONE), atWork(ONE)], 1],
      [[asking(ONE), silent(ONE)], 1],
      [[asking(ONE)], 4],
    ];
    for (const [features, active] of cases) {
      const counts = agentCounts(project(features, active));
      expect(Object.values(counts).every((n) => n >= 0)).toBe(true);
      expect(counts.working + counts.stalled + counts.waiting + counts.idle).toBeLessThanOrEqual(active);
    }
  });
});
