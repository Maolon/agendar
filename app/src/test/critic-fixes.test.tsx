import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createRef } from "react";
import { describe, expect, it, vi } from "vitest";
import { formatClockTime, formatFinishWindow } from "../api/format";
import { ClientContext } from "../api/store";
import type { ActivityItem, ClaimState, FeatureState, ProjectState, Snapshot } from "../api/types";
import { ActivityEntry } from "../components/ActivityFeed";
import { laneStatus } from "../components/PlanMap";
import { refTail } from "../components/PulseEvidenceView";
import { Shell } from "../components/Shell";
import { TrayPopover } from "../components/TrayPopover";
import { buildLanes, frontierOrder, planOutline } from "../graph/lanes";
import { calibrationLine, etaText } from "../state/project";
import { FakeClient, makeProject, makeSnapshot } from "./fixtures";

const AT = "2026-02-10T14:00:00.000Z";
const HELD: ClaimState = { state: "held", since: AT, last_word: AT };
const FREE: ClaimState = { state: "free", since: AT, last_word: AT };

function step(node: string, overrides: Partial<FeatureState> = {}): FeatureState {
  const base = makeProject("alpha").features["core/one"]!;
  return { ...base, node, title: node, depends_on: [], unblocks: [], gate: "open", progress: "planned", ...overrides };
}

const working = (node: string, milestone?: string) =>
  step(node, {
    progress: "doing",
    liveness: "live",
    session: "s1",
    claim: HELD,
    ...(milestone ? { milestone } : {}),
    eta: {
      agent_range: { min_s: 600, max_s: 1200 },
      anchor: AT,
      paused_s: 0,
      agent_finish: { earliest: "2026-02-10T15:10:00.000Z", latest: "2026-02-10T15:20:00.000Z" },
      late_by_s: 0,
      paused: false,
    },
  });
const abandoned = (node: string, milestone?: string) =>
  step(node, { progress: "doing", liveness: "lost", claim: FREE, ...(milestone ? { milestone } : {}) });

describe("P0.2 lane headers: stale is never 'in progress'", () => {
  const steps = [
    step("b/done", { milestone: "Build", progress: "verified" }),
    abandoned("b/one", "Build"),
    abandoned("b/two", "Build"),
    working("o/live"),
    abandoned("o/lost"),
    step("o/gone", { progress: "dropped" }),
    step("o/done", { progress: "done" }),
  ];
  const features = Object.fromEntries(steps.map((item) => [item.node, item]));
  const plan = buildLanes(planOutline(features), features);
  const lane = (key: string) => plan.lanes.find((item) => item.key === key)!;

  it("splits working from stale and says so", () => {
    expect(lane("Build")).toMatchObject({ working: 0, stale: 2 });
    expect(laneStatus(lane("Build"))).toBe("2 stale");
    expect(lane("")).toMatchObject({ working: 1, stale: 1 });
    expect(laneStatus(lane(""))).toBe("1 working · 1 stale · 1 dropped");
  });

  it("puts lanes with real work ahead of stale-only ones", () => {
    expect(frontierOrder(plan.lanes).open.map((item) => item.key)).toEqual(["", "Build"]);
  });
});

describe("P0.4 a live window never shows a finish in the past", () => {
  const window = { earliest: "2026-02-10T15:10:00.000Z", latest: "2026-02-10T15:20:00.000Z" };

  it("shows only the upper bound once now is inside the window", () => {
    expect(formatFinishWindow(window, "2026-02-10T15:15:00.000Z")).toBe(`by ~${formatClockTime(window.latest)}`);
    expect(formatFinishWindow(window, "2026-02-10T15:00:00.000Z")).toBe(formatFinishWindow(window));
    expect(etaText(working("x"), "2026-02-10T15:15:00.000Z")).toBe(`by ~${formatClockTime(window.latest)}`);
    expect(etaText(working("x"), "2026-02-10T15:00:00.000Z")).toBe(`ETA ${formatFinishWindow(window)}`);
  });
});

describe("P0.6 calibration copy follows the factor", () => {
  const line = (ratio_milli: number) => calibrationLine([{ harness: "claude_code", samples: 6, ratio_milli }]);

  it("says faster below 1, as long above it, and close around it; steps, never slices", () => {
    expect(line(680)).toBe("Agents here usually finish 32% faster than estimated (last 6 steps, claude code)");
    expect(line(1500)).toBe("Agents here usually take 1.5× as long as estimated (last 6 steps, claude code)");
    expect(line(1000)).toBe("Agents here usually finish close to their estimates (last 6 steps, claude code)");
    expect(line(680)).not.toMatch(/longer|slices/);
  });
});

function snapshotOf(...projects: ProjectState[]): Snapshot {
  const snapshot = makeSnapshot({ withRescue: false });
  snapshot.state.projects = Object.fromEntries(projects.map((value) => [value.summary.slug, value]));
  snapshot.needs = [];
  snapshot.presence = [];
  snapshot.brief.delivered = [];
  return snapshot;
}

function project(slug: string, features: FeatureState[], active = 0): ProjectState {
  const value = makeProject(slug, { features: Object.fromEntries(features.map((item) => [item.node, item])) });
  value.summary = { ...value.summary, slug, title: slug, active_agents: active, needs_count: 0 };
  value.summary.stale_steps = undefined;
  value.needs_you = [];
  value.activity = [];
  return value;
}

function renderTray(snapshot: Snapshot) {
  return render(
    <ClientContext.Provider value={new FakeClient()}>
      <TrayPopover snapshot={snapshot} canMutate onOpen={vi.fn()} onAnswered={vi.fn()} onRefresh={vi.fn()} />
    </ClientContext.Provider>,
  );
}

describe("P1.1 tray footer and card rhythm", () => {
  it("keeps the footer to the time, Inbox and Open: stale counts stay on the cards", () => {
    const { container } = renderTray(snapshotOf(project("alpha", [working("a/live"), abandoned("a/old")], 1)));
    const foot = container.querySelector(".pop-foot")!;
    expect(foot.querySelector(".pop-foot-left")?.textContent).toMatch(/^Updated /);
    expect(foot.textContent).not.toMatch(/stale|need you|All clear/);
    expect(within(foot as HTMLElement).getByRole("button", { name: "Threads" })).toBeInTheDocument();
    expect(within(foot as HTMLElement).getByRole("button", { name: "Open Agendar" })).toBeInTheDocument();
  });

  it("gives a working card with no word yet when it started", () => {
    const { container } = renderTray(snapshotOf(project("alpha", [working("a/live")], 1)));
    expect(container.querySelector(".tray-card-note.started")?.textContent).toMatch(/^Started /);
  });
});

describe("P1.2 a step's title shows once on an activity line", () => {
  it("drops the plain subtitle when the step pill carries the same title", () => {
    const value = project("alpha", [working("a/live")]);
    value.features["a/live"]!.title = "Wire the model";
    const item: ActivityItem = {
      ts: AT,
      actor: "Claude Code",
      actor_kind: "agent",
      icon: "check",
      text: "Claude Code finished 1 step",
      detail: "Wire the model",
      node: "a/live",
      count: 1,
    };
    const { container } = render(
      <ol>
        <ActivityEntry item={item} project="alpha" state={value} onSelectNode={vi.fn()} />
      </ol>,
    );
    expect(screen.getAllByText("Wire the model")).toHaveLength(1);
    expect(container.querySelector(".adetail")).toBeNull();
    expect(container.querySelector(".astep")).not.toBeNull();
  });
});

describe("P0.5 the toolbar says where you are and goes home", () => {
  it("shows Overview / project and returns to the overview", async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    const snapshot = makeSnapshot();
    const slug = Object.keys(snapshot.state.projects)[0]!;
    render(
      <Shell
        snapshot={snapshot}
        phase="ready"
        error={null}
        filter=""
        selection={{ kind: "project", id: slug }}
        quietOpen={false}
        devFixture={false}
        motion={false}
        pulses={new Set()}
        searchRef={createRef<HTMLInputElement>()}
        onFilter={vi.fn()}
        onSelect={onSelect}
        onToggleQuiet={vi.fn()}
        onRefresh={vi.fn()}
      >
        <p>content</p>
      </Shell>,
    );
    const crumbs = screen.getByRole("navigation", { name: "You are here" });
    expect(crumbs.textContent).toContain(snapshot.state.projects[slug]!.summary.title);
    await user.click(crumbs.querySelector<HTMLElement>(".crumb-home")!);
    expect(onSelect).toHaveBeenCalledWith(null);
  });
});

describe("P1.7 references never show a local path", () => {
  it("keeps only the last part of an absolute path", () => {
    expect(refTail("/home/dev/repo/.git/2d71f756f0a1")).toBe("2d71f756f0a1");
    expect(refTail("2d71f756f0a1")).toBe("2d71f756f0a1");
  });
});
