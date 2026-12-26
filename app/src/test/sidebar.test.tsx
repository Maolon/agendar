import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { formatClockTime, formatFinishWindow } from "../api/format";
import type { FeatureState, ProjectState, Snapshot } from "../api/types";
import { Sidebar, orderedProjects, sidebarEta } from "../components/Sidebar";
import { ClientContext } from "../api/store";
import { ArchiveToggle } from "../components/Agenda";
import type { Selection } from "../state/ui";
import { FakeClient, makeProject, makeSnapshot } from "./fixtures";

const ANCHOR_START = "2026-02-10T14:00:00.000Z";

function feature(overrides: Partial<FeatureState>): FeatureState {
  return {
    ...makeProject("x").features["core/one"]!,
    ...overrides,
  };
}

function project(
  slug: string,
  variance: ProjectState["summary"]["variance"],
  options: { features?: Record<string, FeatureState>; active?: number } = {},
): ProjectState {
  const base = makeProject(slug);
  return {
    ...base,
    summary: {
      ...base.summary,
      variance,
      active_agents: options.active ?? 0,
      stalled_agents: 0,
      needs_count: 0,
      feature_counts: { doing: 1 },
    },
    features: options.features ?? {},
    needs_you: [],
  };
}

function snapshotWith(projects: ProjectState[]): Snapshot {
  const snapshot = makeSnapshot();
  snapshot.state.projects = Object.fromEntries(projects.map((item) => [item.summary.slug, item]));
  snapshot.needs = [];
  return snapshot;
}

const ELSEWHERE: Selection = { kind: "inbox" };

function renderSidebar(snapshot: Snapshot, quietOpen = false, selection: Selection | null = null) {
  const onToggleQuiet = vi.fn();
  render(
    <Sidebar
      snapshot={snapshot}
      selection={selection}
      quietOpen={quietOpen}
      onSelect={vi.fn()}
      onToggleQuiet={onToggleQuiet}
    />,
  );
  return { onToggleQuiet };
}

describe("sidebar ordering and rows", () => {
  it("orders by variance first (rework, stopped, no demo, active) and collapses quiet", () => {
    const running = feature({
      progress: "doing",
      gate: "open",
      liveness: "live",
      eta: {
        agent_range: { min_s: 3600, max_s: 7200 },
        anchor: ANCHOR_START,
        paused_s: 0,
        agent_finish: {
          earliest: "2026-02-10T15:30:00.000Z",
          latest: "2026-02-10T16:00:00.000Z",
        },
        late_by_s: 0,
        paused: false,
      },
    });
    const snapshot = snapshotWith([
      project("active-one", "active", { features: { "core/one": running }, active: 1 }),
      project("quiet-one", "quiet"),
      project("nodemo-one", "no_demo"),
      project("rework-one", "rework"),
      project("stopped-one", "stopped"),
      project("active-two", "active"),
    ]);
    snapshot.state.projects["active-one"]!.stats = {
      agents_running: 1,
      agents_idle: 0,
      agents_stalled: 0,
      finished_24h: 4,
      agent_ms_24h: 3_600_000,
      timed_steps: 4,
      instant_excluded: 0,
      forecast: {
        open_steps: 5,
        agents: 1,
        work_ms: [7_200_000, 14_400_000],
        finish: { earliest: "2026-02-10T17:00:00.000Z", latest: "2026-02-10T19:00:00.000Z" },
        step_ms: [1_200_000, 3_000_000],
        basis_steps: 4,
      },
    };

    renderSidebar(snapshot);

    const rows = Array.from(document.querySelectorAll<HTMLElement>("[data-row^='project:']")).map(
      (row) => row.dataset.row,
    );
    expect(rows).toEqual([
      "project:rework-one",
      "project:stopped-one",
      "project:nodemo-one",
      "project:active-one",
      "project:active-two",
    ]);
    expect(screen.queryByText("quiet-one")).toBeNull();
    expect(screen.getByRole("button", { name: "1 more quiet" })).toBeInTheDocument();
    const finish = screen.getByText(`~${formatClockTime("2026-02-10T19:00:00.000Z")}`);
    expect(finish.closest(".pe")).toHaveAttribute(
      "title",
      formatFinishWindow({ earliest: "2026-02-10T17:00:00.000Z", latest: "2026-02-10T19:00:00.000Z" }),
    );
    expect(
      screen.queryByText(
        formatFinishWindow({
          earliest: "2026-02-10T15:30:00.000Z",
          latest: "2026-02-10T15:30:00.000Z",
        }),
      ),
    ).toBeNull();
  });

  it("expands quiet projects without changing the collapse preference", async () => {
    const snapshot = snapshotWith([
      project("active-one", "active"),
      project("quiet-one", "quiet"),
    ]);
    const { onToggleQuiet } = renderSidebar(snapshot);

    await userEvent.click(screen.getByRole("button", { name: "1 more quiet" }));
    expect(onToggleQuiet).toHaveBeenCalled();
  });

  it("shows a needs-row reason and a paused project label", () => {
    const paused = feature({
      progress: "doing",
      gate: "open",
      paused: true,
      liveness: "quiet",
    });
    const snapshot = snapshotWith([
      project("paused-one", "active", { features: { "core/one": paused }, active: 0 }),
    ]);
    const base = makeSnapshot();
    snapshot.needs = base.needs.slice(0, 1);
    snapshot.needs[0]!.reason = "2 agents waiting · 38m";

    renderSidebar(snapshot, false, ELSEWHERE);

    expect(screen.getByText("2 agents waiting · 38m")).toBeInTheDocument();
    expect(screen.getByText("paused")).toBeInTheDocument();
  });

  it("keeps a review queue visible with zero stalled agents", () => {
    const snapshot = makeSnapshot();
    snapshot.needs = [
      {
        ...makeSnapshot().needs[1]!,
        id: "need-review",
        kind: "review",
        stalled_agents: 0,
        reason: "Ready for review · 1h",
      },
    ];
    snapshot.needs[0]!.project = "alpha";
    snapshot.needs[0]!.source = "review:one";
    renderSidebar(snapshot, false, ELSEWHERE);
    expect(screen.getByText("Ready for review · 1h")).toBeInTheDocument();
    expect(document.querySelector('[data-row="need:need-review"]')).not.toBeNull();
  });

  it("keeps the working state on line two with a stale count beside it", () => {
    const running = feature({ progress: "doing", gate: "open", liveness: "live" });
    const lost = feature({ node: "core/two", progress: "doing", gate: "open", liveness: "lost" });
    const mixed = project("mixed", "active", {
      features: { "core/one": running, "core/two": lost },
      active: 1,
    });
    mixed.summary.stopped_steps = 1;
    const several = project("several", "no_demo", { active: 1 });
    several.summary.stopped_steps = 3;
    const stopped = project("only-stopped", "stopped", { features: { "core/two": lost } });
    stopped.summary.stopped_steps = 1;
    renderSidebar(snapshotWith([mixed, several, stopped, project("plain", "active")]));

    const mixedRow = document.querySelector<HTMLElement>('[data-row="project:mixed"]')!;
    expect(mixedRow.querySelector(".prow-l1 .t")?.textContent).toBe(mixed.summary.title);
    expect(mixedRow.querySelector(".prow-l2 .track")).not.toBeNull();
    expect(mixedRow.querySelector(".prow-l2 .pst")).toBeNull();
    expect(mixedRow.querySelector(".pwork")?.textContent).toBe("1");
    const mark = mixedRow.querySelector<HTMLElement>(".pstale")!;
    expect(mark.textContent).toBe("1 stale");
    expect(mark).toHaveAttribute("aria-label", "1 step nobody stands behind (abandoned or stopped)");

    const severalRow = document.querySelector<HTMLElement>('[data-row="project:several"]')!;
    expect(severalRow.querySelector(".pvar")).toBeNull();
    expect(severalRow.textContent).not.toMatch(/No demo|Unverified/);
    expect(severalRow.querySelector(".pstale")?.textContent).toBe("3 stale");

    const stoppedRow = document.querySelector<HTMLElement>('[data-row="project:only-stopped"]')!;
    expect(stoppedRow.querySelector(".pvar")?.textContent).toBe("Stopped");
    expect(stoppedRow.querySelector(".track")).not.toBeNull();
    expect(stoppedRow.querySelector(".pstale")?.textContent).toBe("1 stale");

    expect(document.querySelector('[data-row="project:plain"] .pstale')).toBeNull();
    expect(document.querySelector('[data-row="project:plain"] .pst')?.textContent).toBe("Idle");
  });

  it("labels an expanded quiet project as plain text without an icon", () => {
    const step = feature({ progress: "doing", gate: "open", liveness: "quiet" });
    renderSidebar(snapshotWith([project("hushed", "quiet", { features: { "core/one": step } })]), true);

    const row = document.querySelector<HTMLElement>('[data-row="project:hushed"]')!;
    expect(row.querySelector(".prow-l2 .track")).not.toBeNull();
    const label = row.querySelector<HTMLElement>(".pvar")!;
    expect(label.textContent).toBe("Quiet");
    expect(label.querySelector("svg, .ic")).toBeNull();
  });

  it("drops the empty track cell for a quiet project with no live steps", () => {
    const dropped = feature({ progress: "dropped" });
    renderSidebar(
      snapshotWith([
        project("empty", "quiet"),
        project("all-dropped", "quiet", { features: { "core/one": dropped } }),
      ]),
      true,
    );

    for (const slug of ["empty", "all-dropped"]) {
      const row = document.querySelector<HTMLElement>(`[data-row="project:${slug}"]`)!;
      expect(row.querySelector(".track")).toBeNull();
      const label = row.querySelector<HTMLElement>(".prow-l2 > .pvar")!;
      expect(label.textContent).toBe("Quiet");
      expect(label.querySelector("svg, .ic")).toBeNull();
    }
  });

  it("keeps the pause icon beside a stopped project's label", () => {
    const lost = feature({ progress: "doing", gate: "open", liveness: "lost" });
    renderSidebar(snapshotWith([project("halted", "stopped", { features: { "core/one": lost } })]));

    const label = document.querySelector<HTMLElement>('[data-row="project:halted"] .pvar')!;
    expect(label.textContent).toBe("Stopped");
    expect(label.querySelector("svg.ic")?.getAttribute("class")).toMatch(/pause/);
  });

  it("keeps the track for an over-budget project and adds an unverified side note", () => {
    const running = feature({ progress: "doing", gate: "open", liveness: "live", title: "Search index" });
    const over = project("over", "no_demo", { features: { "core/one": running }, active: 1 });
    over.summary.budget = { ...over.summary.budget, demo_gap_s: 18_000, demo_gap_node: "core/one" };
    over.summary.needs_count = 2;
    renderSidebar(snapshotWith([over]));
    const row = document.querySelector<HTMLElement>('[data-row="project:over"]')!;
    expect(row.querySelector(".prow-l2 .track")).not.toBeNull();
    expect(row.querySelector(".prow-l2 .pst")?.textContent).toBe("1 working");
    expect(row.querySelector(".punv")?.textContent).toBe("4h+ unverified");
    expect(row.querySelector(".pneed")?.textContent).toBe("2");
    expect(row.querySelector(".pwork")).toBeNull();
  });

  it("lists moving steps across projects under Working now, freshest first", async () => {
    const user = userEvent.setup();
    const step = (node: string, title: string, lastWord: string) =>
      feature({
        node,
        title,
        progress: "doing",
        gate: "open",
        liveness: "live",
        claim: { state: "held", since: lastWord, last_word: lastWord },
      });
    const lost = feature({ node: "core/zombie", title: "Zombie", progress: "doing", gate: "open", liveness: "lost" });
    const a = project("alpha", "active", {
      features: {
        "core/old": step("core/old", "Old work", "2026-02-10T13:00:00.000Z"),
        "core/zombie": lost,
      },
      active: 1,
    });
    const b = project("beta", "active", {
      features: { "core/new": step("core/new", "New work", "2026-02-10T14:20:00.000Z") },
      active: 1,
    });
    const quiet = project("idle", "active");
    const onSelect = vi.fn();
    const onSelectStep = vi.fn();
    render(
      <Sidebar
        snapshot={snapshotWith([a, b, quiet])}
        selection={ELSEWHERE}
        quietOpen={false}
        onSelect={onSelect}
        onSelectStep={onSelectStep}
        onToggleQuiet={vi.fn()}
      />,
    );
    const strip = screen.getByTestId("working-now");
    const rows = [...strip.querySelectorAll<HTMLElement>("[data-working]")];
    expect(rows.map((row) => row.dataset.working)).toEqual(["beta/core/new", "alpha/core/old"]);
    expect(strip.textContent).not.toContain("Zombie");
    await user.click(rows[1]!);
    expect(onSelectStep).toHaveBeenCalledWith("alpha", "core/old");
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("caps Working now at four rows and hides it when nothing moves", () => {
    const steps = Object.fromEntries(
      Array.from({ length: 6 }, (_, index) => {
        const node = `core/s${index}`;
        return [node, feature({ node, title: `Step ${index}`, progress: "doing", gate: "open", liveness: "live" })];
      }),
    );
    const { unmount } = render(
      <Sidebar
        snapshot={snapshotWith([project("busy", "active", { features: steps, active: 6 })])}
        selection={ELSEWHERE}
        quietOpen={false}
        onSelect={vi.fn()}
        onToggleQuiet={vi.fn()}
      />,
    );
    const strip = screen.getByTestId("working-now");
    expect(strip.querySelectorAll("[data-working]")).toHaveLength(4);
    expect(strip.textContent).toContain("+2 more");
    unmount();
    renderSidebar(snapshotWith([project("still", "active")]), false, ELSEWHERE);
    expect(screen.queryByTestId("working-now")).toBeNull();
  });

  it("orders projects by variance then slug for the same variance", () => {
    const snapshot = snapshotWith([
      project("zeta", "active"),
      project("alpha", "active"),
      project("beta", "stopped"),
    ]);
    expect(orderedProjects(snapshot).map((summary) => summary.slug)).toEqual([
      "beta",
      "alpha",
      "zeta",
    ]);
  });

  it("puts the same-variance project with a need first when only one has one", () => {
    const snapshot = snapshotWith([
      project("alpha", "active"),
      project("zeta", "active"),
    ]);
    snapshot.needs = [
      {
        ...makeSnapshot().needs[0]!,
        id: "need-zeta",
        project: "zeta",
        since: "2026-02-10T14:22:00.000Z",
      },
    ];
    expect(orderedProjects(snapshot).map((summary) => summary.slug)).toEqual([
      "zeta",
      "alpha",
    ]);
  });
});

describe("motion", () => {
  it("keeps no Motion toggle in the sidebar; it moved to Settings", () => {
    render(
      <Sidebar
        snapshot={snapshotWith([project("alpha", "active")])}
        selection={null}
        quietOpen={false}
        onSelect={vi.fn()}
        onToggleQuiet={vi.fn()}
      />,
    );
    expect(screen.queryByRole("button", { name: /Motion/ })).toBeNull();
  });

  it("opens Settings from the footer, where the Motion setting lives", async () => {
    const onOpenSettings = vi.fn();
    render(
      <Sidebar
        snapshot={snapshotWith([project("alpha", "active")])}
        selection={null}
        quietOpen={false}
        onSelect={vi.fn()}
        onToggleQuiet={vi.fn()}
        onOpenSettings={onOpenSettings}
      />,
    );
    await userEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });
});

describe("archiving", () => {
  it("keeps archived projects reachable under their own toggle", async () => {
    const user = userEvent.setup();
    const snapshot = snapshotWith([project("live-one", "active"), project("old-one", "quiet")]);
    snapshot.state.projects["old-one"]!.summary.archived = true;
    renderSidebar(snapshot);
    expect(document.querySelector("[data-row='project:old-one']")).toBeNull();
    await user.click(screen.getByRole("button", { name: "1 archived" }));
    expect(document.querySelector("[data-row='project:old-one']")).not.toBeNull();
  });

  it("archives and restores through update_project with the field guard", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    const project = makeProject("alpha");
    project.field_revisions = { ...project.field_revisions, archived: "a".repeat(64) };
    const { rerender } = render(
      <ClientContext.Provider value={client}>
        <ArchiveToggle project={project} canMutate />
      </ClientContext.Provider>,
    );
    await user.click(screen.getByRole("button", { name: "Archive" }));
    const call = client.calls.find((entry) => entry.command === "update_project");
    expect(call?.request).toMatchObject({
      project: "alpha",
      patch: { archived: true },
      expected_fields: { archived: "a".repeat(64) },
    });
    project.summary.archived = true;
    rerender(
      <ClientContext.Provider value={client}>
        <ArchiveToggle project={structuredClone(project)} canMutate />
      </ClientContext.Provider>,
    );
    expect(screen.getByRole("button", { name: "Restore" })).toBeInTheDocument();
  });
});

describe("narrow sidebar finish time", () => {
  it("keeps only the finish of a window", async () => {
    const { shortFinish } = await import("../components/Sidebar");
    expect(shortFinish("~10:54–11:51")).toBe("~11:51");
    expect(shortFinish("10:54–11:51")).toBe("11:51");
    expect(shortFinish("paused")).toBe("paused");
    expect(shortFinish("1.5h left")).toBe("1.5h");
    expect(shortFinish("1–2h left")).toBe("1–2h");
  });
});

describe("critic-fixes: sidebar finish and the way home", () => {
  const sprawling = (project: ProjectState) => {
    project.stats = {
      agents_running: 1,
      agents_idle: 0,
      agents_stalled: 0,
      finished_24h: 4,
      agent_ms_24h: 3_600_000,
      timed_steps: 4,
      instant_excluded: 0,
      forecast: {
        open_steps: 35,
        agents: 1,
        work_ms: [60 * 3_600_000, 90 * 3_600_000],
        finish: { earliest: "2026-02-10T08:33:00.000Z", latest: "2026-02-12T02:23:00.000Z" },
        step_ms: [1_200_000, 3_000_000],
        basis_steps: 4,
      },
    };
    return project;
  };

  it("shows the moving step's finish instead of a sprawling project window", () => {
    const running = feature({
      progress: "doing",
      gate: "open",
      liveness: "live",
      eta: {
        agent_range: { min_s: 3600, max_s: 7200 },
        anchor: ANCHOR_START,
        paused_s: 0,
        agent_finish: { earliest: "2026-02-10T15:30:00.000Z", latest: "2026-02-10T16:00:00.000Z" },
        late_by_s: 0,
        paused: false,
      },
    });
    const value = sprawling(project("big", "active", { features: { "core/one": running }, active: 1 }));
    expect(sidebarEta(value, "2026-02-10T15:00:00.000Z")).toBe(`~${formatClockTime("2026-02-10T16:00:00.000Z")}`);
  });

  it("says how far off a sprawling finish is when nothing moves", () => {
    const value = sprawling(project("big", "active"));
    expect(sidebarEta(value, "2026-02-10T15:00:00.000Z")).toBe("~1d");
    value.stats!.forecast!.finish = { earliest: "2026-02-10T08:00:00.000Z", latest: "2026-02-11T09:00:00.000Z" };
    expect(sidebarEta(value, "2026-02-10T15:00:00.000Z")).toBe("~18h");
  });

  it("goes back to Now from a pinned Now row, current when nothing is selected", async () => {
    const user = userEvent.setup();
    const onSelect = vi.fn();
    const snapshot = snapshotWith([project("alpha", "active")]);
    const { rerender } = render(
      <Sidebar snapshot={snapshot} selection={{ kind: "project", id: "alpha" }} quietOpen={false} onSelect={onSelect} onToggleQuiet={vi.fn()} />,
    );
    const home = screen.getByRole("button", { name: "Now" });
    expect(home).toHaveAttribute("aria-current", "false");
    await user.click(home);
    expect(onSelect).toHaveBeenCalledWith(null);
    rerender(<Sidebar snapshot={snapshot} selection={null} quietOpen={false} onSelect={onSelect} onToggleQuiet={vi.fn()} />);
    expect(screen.getByRole("button", { name: "Now" })).toHaveAttribute("aria-current", "true");
    expect(screen.queryByText("Nothing right now")).toBeNull();
    expect(document.querySelector(".side-needs-empty")).toBeNull();
  });
});
