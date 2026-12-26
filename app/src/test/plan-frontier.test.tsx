import { fireEvent, render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ClientContext } from "../api/store";
import type { FeatureState, Graph, ProjectState } from "../api/types";
import { PlanMap } from "../components/PlanMap";
import { buildLanes, focusWindow, frontierOrder, UNSCHEDULED } from "../graph/lanes";
import { FakeClient, makeProject } from "./fixtures";
import { ASK } from "./graph-fixtures";

function feature(node: string, overrides: Partial<FeatureState> = {}): FeatureState {
  const base = makeProject("alpha").features["core/one"]!;
  return {
    ...base,
    node,
    title: node,
    depends_on: [],
    unblocks: [],
    progress: "planned",
    gate: "open",
    liveness: "quiet",
    ...overrides,
  };
}

function graphOf(features: FeatureState[]): Graph {
  return {
    nodes: features.map((item) => ({
      id: `feature:${item.node}`,
      kind: "feature" as const,
      label: item.title,
      feature: item.node,
      state: item.progress,
      assumed: false,
    })),
    edges: features.flatMap((item) =>
      item.depends_on.map((dep) => ({ from: `feature:${dep}`, to: `feature:${item.node}`, source_event: ASK })),
    ),
  };
}

const byNode = (steps: FeatureState[]) => Object.fromEntries(steps.map((step) => [step.node, step]));

function renderPlan(steps: FeatureState[], selected: string | null = null) {
  const project: ProjectState = { ...makeProject("alpha"), features: byNode(steps) };
  return render(
    <ClientContext.Provider value={new FakeClient()}>
      <PlanMap
        graph={graphOf(steps)}
        project={project}
        selected={selected}
        onSelect={() => {}}
        onOpenNeed={() => {}}
        motion={false}
        pulses={[]}
        pulseToken={0}
        play={null}
        onPlayed={() => {}}
      />
    </ClientContext.Provider>,
  );
}

function pageOrder(container: HTMLElement): string[] {
  return [...container.querySelectorAll<HTMLElement>(".pmap > section")].map((section) =>
    section.dataset.lane !== undefined ? `lane:${section.dataset.lane}` : section.hasAttribute("data-completed") ? "completed" : "other",
  );
}

const longPast = [
  ...Array.from({ length: 9 }, (_, m) =>
    [0, 1, 2].map((i) =>
      feature(`m${m}/s${i}`, { milestone: `M${m}`, progress: "verified", depends_on: i ? [`m${m}/s${i - 1}`] : [] }),
    ),
  ).flat(),
  feature("next/a", { milestone: "Next", depends_on: ["m8/s2"] }),
  feature("loose", { progress: "doing", liveness: "live" }),
];

describe("frontier-first plan map", () => {
  it("leads with moving work and folds finished milestones into one bar at the bottom", () => {
    const plan = buildLanes(graphOf(longPast), byNode(longPast));
    const order = frontierOrder(plan.lanes);
    expect(order.open.map((lane) => lane.key)).toEqual([UNSCHEDULED, "Next"]);
    expect(order.completed).toHaveLength(9);

    const { container } = renderPlan(longPast);
    expect(pageOrder(container)).toEqual(["lane:", "lane:Next", "completed"]);
    const bar = container.querySelector("[data-completed]")!;
    expect(bar.querySelector(".plane-h")!.getAttribute("aria-expanded")).toBe("false");
    expect(bar.querySelector(".plane-name")).toHaveTextContent("9 completed milestones");
    expect(bar.querySelector(".plane-count")).toHaveTextContent("27 steps");
    expect(container.querySelector('[data-lane="M0"]')).toBeNull();

    fireEvent.click(bar.querySelector(".plane-h")!);
    expect(container.querySelectorAll("[data-completed] [data-lane]")).toHaveLength(9);
    expect(container.querySelector('[data-lane="M0"] .plane-squares')).not.toBeNull();
  });

  it("keeps quiet unscheduled steps last among the open lanes", () => {
    const steps = [feature("loose"), feature("next/a", { milestone: "Next" })];
    const plan = buildLanes(graphOf(steps), byNode(steps));
    expect(frontierOrder(plan.lanes).open.map((lane) => lane.key)).toEqual(["Next", UNSCHEDULED]);
  });

  it("folds a lane's finished DAG when only independent steps are open", () => {
    const dag = Array.from({ length: 16 }, (_, i) => {
      const col = Math.floor(i / 4);
      return feature(`b/${i}`, {
        milestone: "Build",
        progress: "verified",
        depends_on: col ? [0, 1, 2, 3].map((r) => `b/${(col - 1) * 4 + r}`) : [],
      });
    });
    const steps = [
      ...dag,
      feature("b/open-1", { milestone: "Build" }),
      feature("b/open-2", { milestone: "Build", progress: "doing", liveness: "live" }),
    ];
    const lane = buildLanes(graphOf(steps), byNode(steps)).lanes[0]!;
    expect(lane.complete).toBe(false);
    const window = focusWindow(lane, byNode(steps));
    expect(window.graph.nodes.map((node) => node.feature).sort()).toEqual(["b/open-1", "b/open-2"]);
    expect(window.hiddenFinished).toBe(16);
  });

  it("counts a milestone with only finished and dropped steps as complete", () => {
    const steps = [
      ...Array.from({ length: 6 }, (_, i) => feature(`r/${i}`, { milestone: "Release", progress: "done" })),
      feature("r/gone", { milestone: "Release", progress: "dropped" }),
      feature("n/a", { milestone: "Next" }),
    ];
    const lane = buildLanes(graphOf(steps), byNode(steps)).lanes.find((item) => item.key === "Release")!;
    expect(lane).toMatchObject({ total: 6, finished: 6, dropped: 1, complete: true });

    const { container } = renderPlan(steps);
    expect(container).not.toHaveTextContent("No steps planned.");
    fireEvent.click(container.querySelector("[data-completed] .plane-h")!);
    const release = container.querySelector('[data-lane="Release"]')!;
    expect(release.querySelector(".plane-count")).toHaveTextContent("6/6");
    expect(release.querySelector(".plane-status")).toHaveTextContent("All finished · 1 dropped");
    expect(release.querySelector(".plane-h")!.getAttribute("aria-expanded")).toBe("false");
  });

  it("all-dropped lanes are complete too", () => {
    const steps = [feature("x/a", { milestone: "X", progress: "dropped" })];
    expect(buildLanes(graphOf(steps), byNode(steps)).lanes[0]!.complete).toBe(true);
  });

  describe("a wide parallel column", () => {
    const steps = [
      feature("w/root", { milestone: "Wide", progress: "verified" }),
      ...Array.from({ length: 8 }, (_, i) =>
        feature(`w/done-${i}`, { milestone: "Wide", progress: "done", depends_on: ["w/root"] }),
      ),
      feature("w/active", { milestone: "Wide", progress: "doing", liveness: "live", depends_on: ["w/root"] }),
      feature("w/join", {
        milestone: "Wide",
        depends_on: ["w/active", ...Array.from({ length: 8 }, (_, i) => `w/done-${i}`)],
      }),
    ];

    it("keeps the open work and its neighbours and folds the other finished siblings", () => {
      const lane = buildLanes(graphOf(steps), byNode(steps)).lanes[0]!;
      const window = focusWindow(lane, byNode(steps));
      expect(window.graph.nodes.map((node) => node.feature).sort()).toEqual(["w/active", "w/join", "w/root"]);
      expect(window.hiddenFinished).toBe(8);
      expect(window.graph.edges.map((edge) => `${edge.from}>${edge.to}`).sort()).toEqual([
        "feature:w/active>feature:w/join",
        "feature:w/root>feature:w/active",
      ]);
      expect(window.after.get("feature:w/join")).toBe("8 earlier steps");
    });

    it("shows the whole graph on request and focuses again", () => {
      const { container, getByRole } = renderPlan(steps);
      const lane = container.querySelector('[data-lane="Wide"]')!;
      expect(lane.querySelectorAll("[data-graph-node]")).toHaveLength(3);
      fireEvent.click(getByRole("button", { name: "Show 8 finished" }));
      expect(lane.querySelectorAll("[data-graph-node]")).toHaveLength(11);
      fireEvent.click(getByRole("button", { name: "Hide finished" }));
      expect(lane.querySelectorAll("[data-graph-node]")).toHaveLength(3);
    });
  });

  it("says so instead of drawing nothing when an open lane folded every drawn step", () => {
    const steps = [
      feature("o/done", { milestone: "Open", progress: "done" }),
      feature("o/old", { milestone: "Open", untouched: true }),
    ];
    const { container, getByRole } = renderPlan(steps);
    const lane = container.querySelector('[data-lane="Open"]')!;
    expect(lane.querySelector(".plane-h")!.getAttribute("aria-expanded")).toBe("true");
    expect(lane).toHaveTextContent("Only finished steps here");
    expect(lane).not.toHaveTextContent("No steps planned.");
    fireEvent.click(getByRole("button", { name: "Show 1 finished" }));
    expect(lane.querySelectorAll("[data-graph-node]")).toHaveLength(1);
  });

  it("opens the finished bar and the milestone when a step inside is selected", () => {
    const { container } = renderPlan(longPast, "feature:m3/s1");
    const bar = container.querySelector("[data-completed]")!;
    expect(bar.querySelector(".plane-h")!.getAttribute("aria-expanded")).toBe("true");
    const lane = container.querySelector('[data-lane="M3"]')!;
    expect(lane.querySelector(".plane-h")!.getAttribute("aria-expanded")).toBe("true");
    expect(lane.querySelector('[data-graph-node="feature:m3/s1"]')).not.toBeNull();
  });
});
