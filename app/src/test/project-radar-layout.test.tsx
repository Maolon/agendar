import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ClientContext } from "../api/store";
import type { Correction, FeatureState, ProjectState } from "../api/types";
import { NowCards } from "../components/NowCards";
import { ProjectStatsRow } from "../components/ProjectStatsRow";
import { Project } from "../views/Project";
import { EVALUATED_AT, FakeClient, makeNeed, makeProject, makeSnapshot, projectProps, ulid } from "./fixtures";

const here = path.dirname(fileURLToPath(import.meta.url));
const read = (file: string) => readFileSync(path.resolve(here, "..", file), "utf8");
function rule(css: string, selector: string): string {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return css.match(new RegExp(`(?:^|\\n)${escaped}\\s*\\{([^}]*)\\}`))?.[1] ?? "";
}

const SESSION = ulid(700);
const STATS = {
  agents_running: 1,
  agents_idle: 0,
  agents_stalled: 0,
  finished_24h: 4,
  agent_ms_24h: 95 * 60000,
  median_step_ms: 18 * 60000,
  timed_steps: 4,
  instant_excluded: 0,
};

function doing(node: string, overrides: Partial<FeatureState> = {}): FeatureState {
  return {
    ...makeProject("alpha").features["core/one"]!,
    node,
    title: node,
    progress: "doing",
    gate: "open",
    liveness: "live",
    session: SESSION,
    unblocks: [],
    claim: { state: "held", since: "2026-02-10T14:40:00.000Z", last_word: "2026-02-10T14:50:00.000Z" },
    eta: {
      agent_range: { min_s: 600, max_s: 1800 },
      anchor: "2026-02-10T14:40:00.000Z",
      paused_s: 0,
      agent_finish: { earliest: "2026-02-10T15:10:00.000Z", latest: "2026-02-10T15:30:00.000Z" },
      late_by_s: 0,
      paused: false,
    },
    ...overrides,
  };
}

function calibrated(node: string): FeatureState {
  const feature = doing(node);
  return {
    ...feature,
    eta: {
      ...feature.eta!,
      likely_finish: { earliest: "2026-02-10T15:20:00.000Z", latest: "2026-02-10T15:50:00.000Z" },
      ratio_milli: 1500,
    },
  };
}

function radarProject(): ProjectState {
  const base = makeProject("alpha");
  const correction: Correction = { rule: "silent", since: "2026-02-10T13:00:00.000Z", evidence: [] };
  return {
    ...base,
    summary: { ...base.summary, calibration: [{ harness: "claude_code", samples: 6, ratio_milli: 1500 }] },
    features: {
      "core/shipped": { ...base.features["core/one"]!, node: "core/shipped", title: "Shipped", progress: "verified", gate: "open" },
      "core/moving": calibrated("core/moving"),
      "core/fixed": { ...doing("core/fixed"), correction },
    },
    sessions: {
      [SESSION]: {
        id: SESSION,
        host: "h-fixture",
        harness: "claude_code",
        last_event: ulid(701),
        last_event_ts: "2026-02-10T14:50:00.000Z",
        liveness: "live",
        stalled_on: [],
      },
    },
    stats: STATS,
    needs_you: [makeNeed({ id: "need-radar", project: "alpha", node: "core/moving" })],
  };
}

function renderRadar(project: ProjectState = radarProject()) {
  const client = new FakeClient(makeSnapshot());
  return render(
    <ClientContext.Provider value={client}>
      <Project {...projectProps(project, client)} anchor={EVALUATED_AT} />
    </ClientContext.Provider>,
  );
}

function before(a: Element, b: Element): boolean {
  return Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
}

describe("project radar hierarchy", () => {
  it("puts one progress and telemetry band under the header, then Needs you, Now, then the calm sections", () => {
    const { container } = renderRadar();
    const view = container.querySelector(".view.pradar")!;
    const band = view.querySelector(":scope > .pband")!;
    const now = view.querySelector(":scope > .sec.sec-now")!;
    expect(before(view.querySelector(":scope > .phead")!, band)).toBe(true);
    const needs = band.nextElementSibling!;
    expect(needs.querySelector("h3")).toHaveTextContent("Needs you");
    expect(needs.querySelectorAll("[data-need]")).toHaveLength(1);
    expect(before(needs, now)).toBe(true);
    expect([...band.querySelectorAll("[data-stat]")].map((e) => e.getAttribute("data-stat"))).toEqual(["agents"]);
    expect([...band.children].map((child) => child.className)).toEqual(["overview", "pstats"]);
    const later = [...view.querySelectorAll(":scope > .sec, :scope > .fold")].filter((section) => section !== now && section !== needs);
    expect(later.length).toBeGreaterThan(0);
    for (const section of later) expect(before(now, section)).toBe(true);
    expect(view.querySelectorAll(".pstats")).toHaveLength(1);
    expect(band.querySelector(".osegs")).not.toBeNull();
  });

  it("lists a waiting question before the steps in progress, marked as yours", () => {
    const { container } = renderRadar();
    const cards = [...container.querySelectorAll<HTMLElement>(".now > .ncard")];
    expect(cards[0]).toHaveAttribute("data-need", "need-radar");
    expect(cards[0]).toHaveClass("you");
    expect(cards[0]!.querySelector(".ntop .nwaits")?.textContent).toBe("Waits for you");
    expect(cards.slice(1).every((card) => card.dataset.feat !== undefined)).toBe(true);
  });

  it("keeps the corrected count among the overview's counts, before the total", () => {
    const { container } = renderRadar();
    const legend = container.querySelector(".pband .olegend")!;
    const corrections = legend.querySelector('[data-testid="corrections"]')!;
    expect(corrections.querySelector("summary")?.textContent).toBe("1 corrected");
    expect(before(corrections, legend.querySelector(".ototal")!)).toBe(true);
    expect(container.querySelectorAll('[data-testid="corrections"]')).toHaveLength(1);
  });
});

describe("telemetry rail", () => {
  it("marks a figure with nothing to show as empty and keeps its explanation for assistive tech and hover", () => {
    render(<ProjectStatsRow stats={{ ...STATS, finished_24h: 0, agent_ms_24h: 0 }} />);
    const stat = (key: string) => document.querySelector<HTMLElement>(`dl.pstats > [data-stat="${key}"]`)!;
    const tokens = stat("tokens");
    expect(tokens).toHaveAttribute("data-empty", "true");
    expect(tokens.querySelector(".pstat-v")?.textContent).toBe("—");
    expect(tokens.querySelector(".pstat-n")?.textContent).toBe("no agent logs found");
    expect(tokens.getAttribute("title")).toBe("new tokens · 24h: no agent logs found");
    expect(stat("time")).toHaveAttribute("data-empty", "true");
    expect(stat("agents")).not.toHaveAttribute("data-empty");
    expect(stat("finished")).not.toHaveAttribute("data-empty");
    expect(stat("finished").querySelector(".pstat-v")?.textContent).toBe("0");
    expect(stat("median")).not.toHaveAttribute("data-empty");
  });

  it("drops the empty mark once the agents' logs give a token count", () => {
    render(<ProjectStatsRow stats={{ ...STATS, tokens: { input: 1_000, cache_write: 0, cache_read: 2_000, output: 500 } }} />);
    const tokens = document.querySelector<HTMLElement>('[data-stat="tokens"]')!;
    expect(tokens).not.toHaveAttribute("data-empty");
    expect(tokens.querySelector(".pstat-v")?.textContent).toBe("1.5K");
  });

  it("renders a note only where there is one, with the term first in the markup", () => {
    render(<ProjectStatsRow stats={STATS} />);
    const finished = document.querySelector<HTMLElement>('[data-stat="finished"]')!;
    expect(finished.querySelector(".pstat-n")).toBeNull();
    expect(finished.firstElementChild?.tagName).toBe("DT");
    expect(finished.lastElementChild?.tagName).toBe("DD");
    expect(document.querySelector('[data-stat="median"] .pstat-n')?.textContent).toBe("of 4 steps");
  });

  it("draws the figures as a borderless rail and hides an empty figure's note visually only", () => {
    const cards = read("styles/cards.css");
    const stat = rule(cards, ".pstat");
    expect(stat).not.toMatch(/border|background|padding/);
    expect(rule(cards, ".pstats")).toMatch(/grid-template-columns:\s*repeat\(auto-fit,/);
    const emptyNote = rule(cards, ".pstat[data-empty] .pstat-n");
    expect(emptyNote).toMatch(/clip-path:\s*inset\(50%\)/);
    expect(emptyNote).not.toMatch(/display:\s*none|visibility:\s*hidden/);
    expect(rule(cards, ".pstat[data-empty] .pstat-v")).toMatch(/color:\s*var\(--fg3\)/);
  });
});

describe("Now card housekeeping", () => {
  const project = (features: FeatureState[]): ProjectState => ({
    ...radarProject(),
    features: Object.fromEntries(features.map((feature) => [feature.node, feature])),
    needs_you: [],
  });

  it("gathers the last pulse and the agent's own claim in one foot, after the time line", () => {
    const value = project([calibrated("core/moving")]);
    render(
      <NowCards
        project={value}
        anchor={EVALUATED_AT}
        needs={[]}
        selected={null}
        onSelect={() => undefined}
        pulseAges={{ "alpha/core/moving": "2026-02-10T14:52:00.000Z" }}
      />,
    );
    const card = document.querySelector<HTMLElement>('.ncard[data-feat="core/moving"]')!;
    const feet = card.querySelectorAll(".nfoot");
    expect(feet).toHaveLength(1);
    const foot = feet[0]!;
    expect(foot).toBe(card.lastElementChild);
    expect(before(card.querySelector(".ntl")!, foot)).toBe(true);
    expect([...foot.children].map((line) => line.className)).toEqual(["nline npulse", "nline ncal"]);
    expect(foot.querySelector(".npulse")?.textContent).toBe("last pulse 8m ago");
    expect(foot.querySelector(".ncal")?.textContent).toMatch(
      /^Agent said \d\d:\d\d–\d\d:\d\d · adjusted 1\.5× from 6 finished steps$/,
    );
    expect(before(card.querySelector(".nt")!, card.querySelector(".ntl")!)).toBe(true);
  });

  it("leaves the foot out when there is neither a pulse nor an adjusted window", () => {
    render(
      <NowCards project={project([doing("core/plain")])} anchor={EVALUATED_AT} needs={[]} selected={null} onSelect={() => undefined} />,
    );
    const card = document.querySelector<HTMLElement>('.ncard[data-feat="core/plain"]')!;
    expect(card.querySelector(".nfoot")).toBeNull();
    expect([...card.querySelectorAll(".nline")].filter((line) => !line.textContent?.trim())).toHaveLength(0);
  });

  it("shows only the line it has", () => {
    render(
      <NowCards
        project={project([doing("core/plain")])}
        anchor={EVALUATED_AT}
        needs={[]}
        selected={null}
        onSelect={() => undefined}
        pulseAges={{ "alpha/core/plain": "2026-02-10T14:55:00.000Z" }}
      />,
    );
    const foot = document.querySelector('.ncard[data-feat="core/plain"] .nfoot')!;
    expect([...foot.children].map((line) => line.className)).toEqual(["nline npulse"]);
  });
});

describe("project radar styles", () => {
  const cards = read("styles/cards.css");
  const inspector = read("styles/timeline-inspector.css");
  const status = read("styles/ux-status.css");
  const radar = read("styles/project-radar.css");

  it("lets the foot wrap instead of cutting the calibration mid-word", () => {
    const line = rule(cards, ".ncard .nfoot .nline");
    expect(line).toMatch(/white-space:\s*normal/);
    expect(line).not.toMatch(/text-overflow/);
    expect(rule(cards, ".ncard .nfoot")).toMatch(/flex-wrap:\s*wrap/);
  });

  it("gives Now a wider minimum column beside the docked Step Inspector", () => {
    const min = (css: string) => Number(css.match(/minmax\(min\(100%,\s*(\d+)px\)/)?.[1]);
    const base = min(rule(cards, ".now"));
    const docked = inspector.match(/@media \(min-width: 1400px\)\s*\{[\s\S]*?\.view\.inspecting \.now\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(base).toBeGreaterThanOrEqual(300);
    expect(min(docked)).toBeGreaterThan(base);
    expect(rule(cards, ".now")).toMatch(/repeat\(auto-fit,\s*minmax\(min\(100%,/);
  });

  it("tells needs-you and overdue cards apart from calm ones by surface, never by a dashed outline", () => {
    expect(rule(cards, ".ncard.you")).toMatch(/--card:\s*color-mix\(in srgb, var\(--amber\)/);
    const overdue = rule(status, ".ncard.overdue");
    expect(overdue).toMatch(/--card-edge:\s*color-mix\(in srgb, var\(--amber\)/);
    expect(overdue).not.toMatch(/dashed/);
    expect(rule(cards, ".ncard > *")).toMatch(/--win:\s*var\(--card\)/);
  });

  it("stops the card's hover transition when motion is off or reduced", () => {
    expect(rule(cards, '[data-motion="off"] .ncard')).toMatch(/transition:\s*none/);
    expect(cards).toMatch(/@media \(prefers-reduced-motion: reduce\)\s*\{\s*\.ncard\s*\{\s*transition:\s*none;/);
  });

  it("parts the page's sections by space and takes every colour from the tokens", () => {
    const section = rule(radar, ".pradar > .sec");
    expect(section).toMatch(/border-top:\s*0/);
    expect(section).toMatch(/margin-top:\s*\d+px/);
    expect(radar).not.toMatch(/#[0-9a-fA-F]{3,8}\b|rgba?\(|hsla?\(/);
    expect(read("main.tsx").trimEnd().split("\n").filter((line) => line.startsWith('import "./styles/')).at(-1)).toBe(
      'import "./styles/project-radar.css";',
    );
  });
});
