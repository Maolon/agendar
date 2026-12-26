import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { FeatureState, Graph, ProjectForecast, ProjectState } from "../api/types";
import { PlanMap } from "../components/PlanMap";
import { ProjectOverview } from "../components/ProjectOverview";
import { ProjectTrack, sidebarEta } from "../components/Sidebar";
import { FakeClient, makeProject } from "./fixtures";

function feature(node: string, overrides: Partial<FeatureState> = {}): FeatureState {
  const base = makeProject("alpha").features["core/one"]!;
  return { ...base, node, title: node, depends_on: [], unblocks: [], progress: "planned", gate: "open", milestone: "Beta", ...overrides };
}

function graphOf(features: Record<string, FeatureState>): Graph {
  return {
    nodes: Object.keys(features).map((node) => ({
      id: `feature:${node}`,
      kind: "feature" as const,
      label: node,
      feature: node,
      state: "planned",
      assumed: false,
    })),
    edges: [],
  };
}

const FEATURES = {
  "a/done": feature("a/done", { progress: "done" }),
  "a/next": feature("a/next"),
  "a/old": feature("a/old", { untouched: true }),
  "b/old": feature("b/old", { untouched: true, milestone: "Later" }),
  "c/old": feature("c/old", { untouched: true }),
};

function forecast(overrides: Partial<ProjectForecast> = {}): ProjectForecast {
  return {
    open_steps: 1,
    agents: 0,
    work_ms: [0, 0],
    step_ms: [600_000, 1_800_000],
    basis_steps: 4,
    ...overrides,
  };
}

function withForecast(project: ProjectState, value: ProjectForecast): ProjectState {
  return {
    ...project,
    stats: {
      agents_running: 0,
      agents_idle: 0,
      agents_stalled: 0,
      finished_24h: 0,
      agent_ms_24h: 0,
      timed_steps: 0,
      instant_excluded: 0,
      forecast: value,
    },
  };
}

function Board({ project, client }: { project: ProjectState; client: FakeClient }) {
  const [signal, setSignal] = useState(0);
  return (
    <ClientContext.Provider value={client}>
      <ProjectOverview project={project} onOpenUntouched={() => setSignal((n) => n + 1)} />
      <PlanMap
        graph={graphOf(project.features)}
        project={project}
        selected={null}
        onSelect={() => {}}
        onOpenNeed={() => {}}
        motion={false}
        pulses={[]}
        pulseToken={0}
        play={null}
        onPlayed={() => {}}
        canMutate
        onRefresh={() => {}}
        untouchedSignal={signal}
      />
    </ClientContext.Provider>
  );
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("Untouched steps in the overview", () => {
  it("leave the bar and f of n, and show as one quiet count", () => {
    const project: ProjectState = { ...makeProject("alpha"), features: FEATURES };
    const { container } = render(<ProjectOverview project={project} />);
    expect(container.querySelectorAll(".osegs > i")).toHaveLength(2);
    expect(container.querySelector(".ototal")!.textContent).toBe("1 of 2 steps finished");
    expect(container.querySelector(".olegend")!.textContent).toContain("1 planned");
    const pill = screen.getByTestId("overview-untouched");
    expect(pill.textContent).toBe("3 untouched");
    expect((pill as HTMLButtonElement).disabled).toBe(true);
  });

  it("still shows the count when every step is untouched", () => {
    const features = { "a/old": FEATURES["a/old"], "b/old": FEATURES["b/old"] };
    const project: ProjectState = { ...makeProject("alpha"), features };
    const { container } = render(<ProjectOverview project={project} />);
    expect(container.querySelector(".overview")).not.toBeNull();
    expect(container.querySelector(".osegs")).toBeNull();
    expect(container.querySelector(".ototal")).toBeNull();
    expect(screen.getByTestId("overview-untouched").textContent).toBe("2 untouched");
  });

  it("shows no count without untouched steps", () => {
    const features = { "a/done": FEATURES["a/done"], "a/next": FEATURES["a/next"] };
    render(<ProjectOverview project={{ ...makeProject("alpha"), features }} />);
    expect(screen.queryByTestId("overview-untouched")).toBeNull();
  });

  it("says nothing about work left when none is and nobody works", () => {
    const base: ProjectState = { ...makeProject("alpha"), features: FEATURES };
    const { container, rerender } = render(<ProjectOverview project={withForecast(base, forecast())} />);
    expect(container.querySelector(".oforecast")).toBeNull();
    rerender(<ProjectOverview project={withForecast(base, forecast({ work_ms: [600_000, 1_800_000] }))} />);
    expect(container.querySelector(".oforecast")!.textContent).toBe(" · 10–30 min of work left, nobody on it");
  });

  it("opens the Untouched lane and scrolls it into view from the count", async () => {
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    const project: ProjectState = { ...makeProject("alpha"), features: FEATURES };
    const { container } = render(<Board project={project} client={new FakeClient()} />);
    const lane = screen.getByTestId("untouched");
    expect(lane.querySelector(".plane-h")!.getAttribute("aria-expanded")).toBe("false");
    expect(container.querySelector("[data-untouched]")).toBeNull();
    fireEvent.click(screen.getByTestId("overview-untouched"));
    expect(lane.querySelector(".plane-h")!.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelectorAll("[data-untouched]")).toHaveLength(3);
    await waitFor(() => expect(scroll).toHaveBeenCalledWith({ block: "nearest", behavior: "smooth" }));
    expect(scroll.mock.contexts[0]).toBe(lane);
  });
});

describe("Untouched steps in the sidebar strip", () => {
  it("leave the strip", () => {
    const { container } = render(<ProjectTrack features={FEATURES} />);
    const segments = container.querySelectorAll(".track > i");
    expect(segments).toHaveLength(2);
    expect([...segments].map((segment) => segment.className)).toEqual(["d", ""]);
    expect(container.querySelector(".track")!.getAttribute("aria-label")).not.toContain("a/old");
  });

  it("stay when they are all the project has", () => {
    const features = { "a/old": FEATURES["a/old"], "b/old": FEATURES["b/old"] };
    const { container } = render(<ProjectTrack features={features} />);
    expect(container.querySelectorAll(".track > i")).toHaveLength(2);
  });

  it("shows no clock chip when no work is left and nobody works", () => {
    const base: ProjectState = { ...makeProject("alpha"), features: FEATURES };
    expect(sidebarEta(withForecast(base, forecast()), "2026-02-10T15:00:00.000Z")).toBe("");
    expect(sidebarEta(withForecast(base, forecast({ work_ms: [0, 3_600_000] })), "2026-02-10T15:00:00.000Z")).toBe(
      "0.5–1h",
    );
  });
});

describe("Drop all on the Untouched lane", () => {
  function setup() {
    const client = new FakeClient();
    const project: ProjectState = { ...makeProject("alpha"), features: FEATURES };
    const view = render(<Board project={project} client={client} />);
    fireEvent.click(screen.getByTestId("untouched").querySelector(".plane-h")!);
    const rows = () => [...view.container.querySelectorAll<HTMLElement>("[data-untouched]")];
    const confirm = () => screen.getByTestId("untouched").querySelector<HTMLButtonElement>(".tidy-foot [type=submit]")!;
    const sent = (command: string) =>
      client.calls.filter((call) => call.command === command).map((call) => call.request);
    return { ...view, client, rows, confirm, sent };
  }

  it("marks every row Drop and sends them in one call on confirm", async () => {
    const { rows, confirm, sent } = setup();
    fireEvent.click(screen.getByRole("button", { name: "Drop all" }));
    expect(rows().map((row) => row.getAttribute("data-choice"))).toEqual(["drop", "drop", "drop"]);
    expect(confirm().textContent).toBe("Drop 3");
    expect(sent("drop_steps")).toHaveLength(0);
    fireEvent.change(screen.getByLabelText("Note (optional)"), { target: { value: "old wishlist" } });
    fireEvent.click(confirm());
    await waitFor(() => expect(sent("drop_steps")).toHaveLength(1));
    const [request] = sent("drop_steps") as [{ nodes: string[]; note: string; project: string }];
    expect(request.project).toBe("alpha");
    expect(request.note).toBe("old wishlist");
    expect([...request.nodes].sort()).toEqual(["a/old", "b/old", "c/old"]);
    expect(sent("update_feature")).toHaveLength(0);
  });

  it("clears the marks when every row is already Drop, and Cancel leaves nothing sent", () => {
    const { rows, sent } = setup();
    fireEvent.click(screen.getByRole("button", { name: "Drop all" }));
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    expect(rows().every((row) => !row.hasAttribute("data-choice"))).toBe(true);
    expect(screen.getByRole("button", { name: "Drop all" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Drop all" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(rows().every((row) => !row.hasAttribute("data-choice"))).toBe(true);
    expect(sent("drop_steps")).toHaveLength(0);
  });

  it("is not offered for a single untouched step", () => {
    const features = { "a/next": FEATURES["a/next"], "a/old": FEATURES["a/old"] };
    render(<Board project={{ ...makeProject("alpha"), features }} client={new FakeClient()} />);
    fireEvent.click(screen.getByTestId("untouched").querySelector(".plane-h")!);
    expect(screen.queryByRole("button", { name: "Drop all" })).toBeNull();
  });
});
