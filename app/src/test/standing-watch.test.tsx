import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import { ClientContext } from "../api/store";
import { StepPill } from "../components/ActivityFeed";
import { NowCards } from "../components/NowCards";
import { PlanMap, laneStatus, squareState } from "../components/PlanMap";
import { ProjectOverview } from "../components/ProjectOverview";
import { isRadarCandidate, nodeDisplay } from "../graph/display";
import { buildLanes, planOutline } from "../graph/lanes";
import { isMoving, isStalled, isWatching } from "../state/moving";
import { isOverdue, watchingCount } from "../state/project";
import type { FeatureState, ProjectState } from "../api/types";
import { buildFixtureSnapshot } from "../dev/fixtures";
import { FakeClient } from "./fixtures";

function sampleWatchProject(): ProjectState {
  const snapshot = buildFixtureSnapshot();
  const base = snapshot.state.projects[Object.keys(snapshot.state.projects)[0]!]!;
  const sessionId = "01M8WATCH00000000000000001";
  const doneTask: FeatureState = {
    node: "core/shipped",
    title: "Bounded task shipped",
    slice: "core",
    demo_kind: "cli_transcript",
    priority: 1,
    paused: false,
    handoff: false,
    depends_on: [],
    field_sources: {},
    progress: "done",
    gate: "open",
    basis: "firm",
    liveness: "quiet",
    assumptions: [],
    taints: [],
    waits_on: [],
    unblocks: [],
    field_revisions: {},
    graph_revision: "0".repeat(64),
  };
  const watchStep: FeatureState = {
    node: "ops/watch-viz",
    title: "Watch VIZ-W27 for Hayri's reply",
    slice: "",
    demo_kind: "cli_transcript",
    priority: 1,
    paused: false,
    handoff: false,
    depends_on: [],
    field_sources: {},
    progress: "doing",
    claim: {
      state: "held",
      since: "2026-12-01T12:00:00.000Z",
      last_word: "2026-12-01T12:00:00.000Z",
    },
    gate: "open",
    basis: "firm",
    liveness: "quiet",
    attempt: "01M8WATCHATTEMPT0000000001",
    session: sessionId,
    assumptions: [],
    taints: [],
    waits_on: [],
    unblocks: [],
    kind: "watch",
    watch_for: "Hayri's reply on VIZ-W27",
    heartbeat_s: 1800,
    watching_since: "2026-12-01T12:00:00.000Z",
    field_revisions: {},
    graph_revision: "0".repeat(64),
  };
  return {
    ...base,
    summary: {
      ...base.summary,
      variance: "quiet",
      active_agents: 0,
      stalled_agents: 0,
      watching_count: 1,
      needs_count: 0,
      feature_counts: { done: 1, doing: 1 },
    },
    features: {
      [doneTask.node]: doneTask,
      [watchStep.node]: watchStep,
    },
    sessions: {
      [sessionId]: {
        id: sessionId,
        host: "h-01h0000000000000000004desk",
        harness: "claude_code",
        last_event: "01M8WATCHATTEMPT0000000001",
        last_event_ts: "2026-12-01T12:00:00.000Z",
        current_node: watchStep.node,
        liveness: "quiet",
        stalled_on: [],
      },
    },
    needs_you: [],
    deliveries: {},
    decisions: {},
    activity: [],
    stats: undefined,
  };
}

describe("standing watch tasks", () => {
  it("classifies healthy quiet watch as watching, never moving, stalled or overdue", () => {
    const project = sampleWatchProject();
    const watch = project.features["ops/watch-viz"]!;

    expect(isWatching(watch)).toBe(true);
    expect(isMoving(watch)).toBe(false);
    expect(isStalled(watch)).toBe(false);
    expect(isOverdue(watch)).toBe(false);
    expect(watchingCount(project)).toBe(1);

    const lostWatch: FeatureState = {
      ...watch,
      liveness: "lost",
      claim: { state: "free", since: "2026-12-01T13:00:00.000Z", last_word: "2026-12-01T12:00:00.000Z" },
    };
    expect(isWatching(lostWatch)).toBe(false);
    expect(isStalled(lostWatch)).toBe(true);
  });

  it("renders a calm Watching card without a fake ETA timeline", () => {
    const project = sampleWatchProject();
    const { container } = render(
      <NowCards
        project={project}
        anchor="2026-12-01T17:20:00.000Z"
        needs={[]}
        selected={null}
        onSelect={vi.fn()}
      />,
    );

    const card = container.querySelector('[data-feat="ops/watch-viz"]');
    expect(card).not.toBeNull();
    expect(card?.getAttribute("data-now")).toBe("watching");
    expect(card?.textContent).toContain("Watching");
    expect(card?.textContent).toContain("Hayri's reply on VIZ-W27");
    expect(card?.querySelector("[data-watch-summary]")).not.toBeNull();
    expect(card?.querySelector(".ntl")).toBeNull();
  });

  it("excludes standing watch tasks from bounded step totals and shows watching separately", () => {
    const project = sampleWatchProject();
    render(<ProjectOverview project={project} />);

    expect(screen.getByText("1 of 1 steps finished")).toBeTruthy();
    expect(screen.getByTestId("overview-watching").textContent).toContain("1");
    expect(screen.getByTestId("overview-watching").textContent).toContain("watching");
  });

  it("renders standing watch in PlanMap as watching (never stale or bounded in-progress)", () => {
    const project = sampleWatchProject();
    const done1 = { ...project.features["core/shipped"]!, node: "ops/done-1", milestone: "Ops" };
    const done2 = { ...done1, node: "ops/done-2", title: "Done 2" };
    const done3 = { ...done1, node: "ops/done-3", title: "Done 3" };
    const watch = { ...project.features["ops/watch-viz"]!, milestone: "Ops" };
    const withOps: ProjectState = {
      ...project,
      features: {
        [done1.node]: done1,
        [done2.node]: done2,
        [done3.node]: done3,
        [watch.node]: watch,
      },
    };
    const graph = planOutline(withOps.features);
    const lanes = buildLanes(graph, withOps.features);
    const ops = lanes.lanes.find((lane) => lane.key === "Ops")!;

    expect(ops.total).toBe(3);
    expect(ops.finished).toBe(3);
    expect(ops.watching).toBe(1);
    expect(ops.stale).toBe(0);
    expect(ops.complete).toBe(false);
    expect(laneStatus(ops)).toBe("1 watching");
    expect(squareState(watch)).toBe("watching");
    expect(isRadarCandidate(watch)).toBe(false);

    const display = nodeDisplay(
      { id: `feature:${watch.node}`, kind: "feature", label: watch.title, feature: watch.node, state: "doing", assumed: false },
      watch,
    );
    expect(display.dot).toBe("watching");
    expect(display.icon).toBe("radio");
    expect(display.sub).toBe("Watching · Hayri's reply on VIZ-W27");

    const { container } = render(
      <ClientContext.Provider value={new FakeClient()}>
        <PlanMap
          graph={graph}
          project={withOps}
          selected={null}
          onSelect={vi.fn()}
          onOpenNeed={vi.fn()}
          motion={false}
          pulses={[]}
          pulseToken={0}
          play={null}
          onPlayed={vi.fn()}
        />
      </ClientContext.Provider>,
    );

    const opsLane = container.querySelector('[data-lane="Ops"]')!;
    expect(opsLane.querySelector(".plane-dot.gd.watching")).not.toBeNull();
    expect(opsLane.querySelector(".plane-dot.gd.stale")).toBeNull();
    expect(opsLane.querySelector(".plane-count")?.textContent).toBe("3/3");
    expect(opsLane.querySelector(".plane-status")?.textContent).toBe("1 watching");

    const watchNode = opsLane.querySelector(`[data-graph-node="feature:${watch.node}"]`)!;
    expect(watchNode.classList.contains("watching")).toBe(true);
    expect(watchNode.querySelector(".gd.watching")).not.toBeNull();
    expect(watchNode.querySelector(".gs")?.textContent).toBe("Watching · Hayri's reply on VIZ-W27");

    const pill = render(<StepPill state={withOps} node={watch.node} />);
    expect(pill.container.querySelector('[data-step-state="watching"]')).not.toBeNull();
    expect(pill.container.querySelector(".astep-watch")).not.toBeNull();
  });

  it("still flags a lost standing watch as stale on the PlanMap", () => {
    const project = sampleWatchProject();
    const lostWatch: FeatureState = {
      ...project.features["ops/watch-viz"]!,
      milestone: "Ops",
      liveness: "lost",
      claim: { state: "free", since: "2026-12-01T13:00:00.000Z", last_word: "2026-12-01T12:00:00.000Z" },
    };
    const withLost: ProjectState = {
      ...project,
      features: { [lostWatch.node]: lostWatch },
    };
    const lanes = buildLanes(planOutline(withLost.features), withLost.features);
    const ops = lanes.lanes.find((lane) => lane.key === "Ops")!;

    expect(ops.watching).toBe(0);
    expect(ops.stale).toBe(1);
    expect(laneStatus(ops)).toBe("1 stale");
  });
});
