import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { ClaimState, FeatureState, ProjectState, SessionState } from "../api/types";
import { NowCards } from "../components/NowCards";
import { ProjectStatsRow } from "../components/ProjectStatsRow";
import { SnoozeContext, type SnoozeApi } from "../state/snooze";
import { isOverdue, isStale } from "../state/project";
import { Rescue } from "../views/Rescue";
import { EVALUATED_AT, FakeClient, makeNeed, makeProject, makeSnapshot, ulid } from "./fixtures";

const ANCHOR = EVALUATED_AT;

function session(id: string, host: string, harness: SessionState["harness"] = "claude_code"): SessionState {
  return {
    id,
    host,
    harness,
    last_event: ulid(1),
    last_event_ts: "2026-02-10T14:40:00.000Z",
    liveness: "live",
    stalled_on: [],
  };
}

function claim(state: ClaimState["state"], lastWord: string): ClaimState {
  return { state, since: lastWord, last_word: lastWord };
}

function step(node: string, overrides: Partial<FeatureState> = {}): FeatureState {
  const base = makeProject("alpha").features["core/one"]!;
  return {
    ...base,
    node,
    title: node,
    gate: "open",
    progress: "doing",
    depends_on: [],
    unblocks: [],
    liveness: "live",
    session: "s-main",
    ...overrides,
  };
}

function pageTurn(): ProjectState {
  const project = makeProject("pageturn");
  project.sessions = { "s-main": session("s-main", "mac-studio"), "s-old": session("s-old", "laptop", "codex") };
  project.features = {
    held: step("held", {
      title: "Hook wiring",
      session: "s-old",
      liveness: "quiet",
      claim: claim("free", "2026-02-08T22:00:00.000Z"),
    }),
    pilot: step("pilot", { title: "Pilot run", session: "s-old", liveness: "lost" }),
    slow: step("slow", {
      title: "Schema review",
      session: "s-old",
      liveness: "quiet",
      claim: claim("free", "2026-02-08T21:00:00.000Z"),
    }),
    late: step("late", {
      title: "Bundle size",
      liveness: "quiet",
      claim: claim("stalled", "2026-02-10T13:30:00.000Z"),
    }),
    older: step("older", { title: "Alpha docs", claim: claim("held", "2026-02-10T14:10:00.000Z") }),
    track: step("track", { title: "Track A", claim: claim("held", "2026-02-10T14:50:00.000Z") }),
  };
  project.activity = [
    {
      ts: "2026-02-10T14:50:00.000Z",
      actor: "agent",
      actor_kind: "agent",
      icon: "bot",
      text: "pulse",
      msg: { key: "act.pulse", args: { message: { t: "text", v: "Wired the reducer to the new lane store" } } },
      node: "track",
      count: 1,
    },
  ];
  return project;
}

function renderNow(project: ProjectState, client: FakeClient | null, extra: { onRefresh?: () => void } = {}) {
  const onSelect = vi.fn();
  const cards = (
    <NowCards
      project={project}
      anchor={ANCHOR}
      needs={[]}
      selected={null}
      onSelect={onSelect}
      canMutate
      {...extra}
    />
  );
  render(client ? <ClientContext.Provider value={client}>{cards}</ClientContext.Provider> : cards);
  return { onSelect };
}

describe("Now: live work first, zombies in a cleanup list", () => {
  it("leads with moving steps by freshness, then overdue, and keeps abandoned steps out of the grid", () => {
    const project = pageTurn();
    expect(isStale(project.features.held!)).toBe(true);
    expect(isStale(project.features.pilot!)).toBe(true);
    expect(isOverdue(project.features.late!)).toBe(true);
    renderNow(project, new FakeClient(makeSnapshot()));
    const cards = [...document.querySelectorAll<HTMLElement>(".now .ncard[data-feat]")];
    expect(cards.map((card) => card.dataset.feat)).toEqual(["track", "older", "late"]);
    expect(cards.map((card) => card.dataset.now)).toEqual(["active", "active", "overdue"]);
    expect(cards[2]).toHaveClass("overdue");
    expect(within(cards[2]!).getByText(/^Overdue · no word 1h 30m$/)).toBeInTheDocument();
    const list = screen.getByTestId("stale-steps");
    expect(list).toHaveClass("stale-panel");
    expect(list).not.toHaveClass("stale");
    expect([...list.querySelectorAll<HTMLElement>("[data-stale]")].map((row) => row.dataset.stale)).toEqual([
      "held",
      "slow",
      "pilot",
    ]);
    expect(document.body.textContent).not.toMatch(/past the expected finish/);
  });

  it("shows the latest pulse note, the machine and a calm quiet label on active cards", () => {
    const project = pageTurn();
    project.features.older = { ...project.features.older!, liveness: "quiet" };
    renderNow(project, null);
    const track = document.querySelector<HTMLElement>('.ncard[data-feat="track"]')!;
    expect(track.querySelector(".nnote")?.textContent).toBe("Wired the reducer to the new lane store");
    expect(track.querySelector(".nhost")?.textContent).toBe("mac-studio");
    const older = document.querySelector<HTMLElement>('.ncard[data-feat="older"]')!;
    expect(older.querySelector(".nstate")?.textContent).toBe("Working · quiet 50m");
    expect(older.textContent).not.toMatch(/No word/);
    const list = screen.getByTestId("stale-steps");
    expect(within(list).queryByRole("button", { name: /^Drop/ })).toBeNull();
    expect(within(list).queryByRole("button", { name: "Tidy" })).toBeNull();
  });

  it("shows a raw host id as its last four characters, the full id on hover", () => {
    const project = pageTurn();
    project.sessions["s-main"] = session("s-main", "h-01h0000000000000000004desk");
    project.sessions["s-old"] = session("s-old", "h-01h0000000000000000004zzzz", "codex");
    renderNow(project, null);
    const host = document.querySelector<HTMLElement>('.ncard[data-feat="track"] .nhost')!;
    expect(host.textContent).toBe("host · desk");
    expect(host.getAttribute("title")).toBe("h-01h0000000000000000004desk");
    const who = screen.getByTestId("stale-steps").querySelector<HTMLElement>(".stale-who")!;
    expect(who.textContent).toMatch(/ · host · zzzz$/);
    expect(who.getAttribute("title")).toBe("h-01h0000000000000000004zzzz");
  });

  it("marks a lagging machine's step", () => {
    const project = pageTurn();
    project.features.track = {
      ...project.features.track!,
      claim: { ...project.features.track!.claim!, sync_lag: true },
    };
    renderNow(project, null);
    expect(document.querySelector('.ncard[data-feat="track"] .nsync')?.textContent).toBe("sync behind");
  });

  it("says how long each stale step has been silent and drops one inline", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const onRefresh = vi.fn();
    const project = pageTurn();
    delete project.features.slow;
    renderNow(project, client, { onRefresh });
    const row = document.querySelector<HTMLElement>('[data-stale="held"]')!;
    expect(row.textContent).toContain("Codex · laptop");
    expect(row.textContent).toContain("No word 1d");
    expect(document.querySelector('[data-stale="pilot"]')?.textContent).toContain("Stopped 20m ago");
    expect(within(row).queryByRole("button", { name: "Drop Hook wiring" })).toBeNull();
    await user.click(within(row).getByRole("button", { name: "More actions for Hook wiring" }));
    await user.click(within(row).getByRole("button", { name: "Drop Hook wiring" }));
    await user.type(within(row).getByRole("textbox", { name: "Note (optional)" }), "Direction changed");
    await user.click(within(row).getByRole("button", { name: "Drop step" }));
    await waitFor(() => expect(onRefresh).toHaveBeenCalled());
    expect(client.calls.find((call) => call.command === "drop_steps")?.request).toMatchObject({
      project: "pageturn",
      nodes: ["held"],
      note: "Direction changed",
    });
  });

  it("folds more than three stale steps and drops the picked ones in one Tidy call", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const project = pageTurn();
    project.features.dormant = step("dormant", {
      title: "Old spike",
      dormant: true,
      claim: claim("held", "2026-02-01T10:00:00.000Z"),
    });
    renderNow(project, client);
    const list = screen.getByTestId("stale-steps");
    expect(list.querySelector("[data-stale]")).toBeNull();
    expect(list.textContent).toContain("4 stale tasks need cleanup");
    expect(document.querySelector('.ncard[data-feat="dormant"]')).toBeNull();
    await user.click(within(list).getByRole("button", { name: "Tidy" }));
    await user.click(within(list).getByRole("checkbox", { name: "Select Hook wiring" }));
    await user.click(within(list).getByRole("checkbox", { name: "Select Old spike" }));
    fireEvent.change(within(list).getByRole("textbox", { name: "Note (optional)" }), {
      target: { value: "Direction changed" },
    });
    await user.click(within(list).getByRole("button", { name: "Drop 2" }));
    await waitFor(() => expect(client.calls.some((call) => call.command === "drop_steps")).toBe(true));
    const drops = client.calls.filter((call) => call.command === "drop_steps");
    expect(drops).toHaveLength(1);
    expect(drops[0]!.request).toMatchObject({ nodes: ["held", "dormant"], note: "Direction changed" });
  });

  it("opens a stale step's rescue row from its title, else selects the step", async () => {
    const user = userEvent.setup();
    const onOpenNeed = vi.fn();
    const onSelect = vi.fn();
    render(
      <NowCards
        project={pageTurn()}
        anchor={ANCHOR}
        needs={[]}
        selected={null}
        onSelect={onSelect}
        onOpenNeed={onOpenNeed}
        stoppedRows={{ pilot: "rescue-pilot" }}
      />,
    );
    expect(screen.queryByText("Details")).toBeNull();
    await user.click(within(document.querySelector<HTMLElement>('[data-stale="pilot"]')!).getByRole("button", { name: "Pilot run" }));
    expect(onOpenNeed).toHaveBeenCalledWith("rescue-pilot");
    await user.click(within(document.querySelector<HTMLElement>('[data-stale="held"]')!).getByRole("button", { name: "Hook wiring" }));
    expect(onSelect).toHaveBeenCalledWith("feature:held");
  });
});

const SNOOZE: SnoozeApi = {
  until: () => null,
  offers: () => [],
  open: null,
  setOpen: () => undefined,
  snooze: async () => undefined,
  restore: async () => undefined,
  dismissed: () => false,
  dismiss: async () => undefined,
};

describe("Rescue offers Drop beside Pause", () => {
  it("drops an abandoned step from its rescue page", async () => {
    const user = userEvent.setup();
    const project = pageTurn();
    const client = new FakeClient(makeSnapshot());
    const onResolved = vi.fn();
    const onRefresh = vi.fn();
    const need = makeNeed({ id: `rescue:silent:${ulid(1)}`, kind: "rescue", project: "pageturn", node: "held", unblocks: [] });
    render(
      <ClientContext.Provider value={client}>
        <SnoozeContext.Provider value={SNOOZE}>
          <Rescue project={project} need={need} anchor={ANCHOR} canMutate onResolved={onResolved} onRefresh={onRefresh} />
        </SnoozeContext.Provider>
      </ClientContext.Provider>,
    );
    expect(screen.getByRole("button", { name: "Pause this task" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Drop Hook wiring" }));
    await user.click(screen.getByRole("button", { name: "Drop step" }));
    await waitFor(() => expect(onResolved).toHaveBeenCalledWith("Step dropped"));
    expect(onRefresh).toHaveBeenCalled();
    expect(client.calls.find((call) => call.command === "drop_steps")?.request).toMatchObject({ nodes: ["held"] });
  });
});

describe("header statistics agree with Now", () => {
  it("counts working agents the way Now lists moving steps", () => {
    const project = pageTurn();
    project.summary.active_agents = 2;
    render(
      <ProjectStatsRow
        project={project}
        stats={{
          agents_running: 2,
          agents_idle: 0,
          agents_stalled: 0,
          finished_24h: 0,
          agent_ms_24h: 0,
          timed_steps: 0,
          instant_excluded: 0,
        }}
      />,
    );
    const tile = document.querySelector<HTMLElement>('[data-stat="agents"]')!;
    expect(tile.querySelector(".pstat-v")?.textContent).toBe("2");
    expect(tile.querySelector("dt")?.textContent).toBe("agents working");
    expect(tile.querySelector(".pstat-n")?.textContent).toContain("2 parallel steps");
  });

  it("includes live observed worker windows under the orch + worker model", () => {
    const project = pageTurn();
    project.summary.active_agents = 1;
    project.observed_agents = [
      {
        host: "h-01j00000000000000000000001",
        observer_key: "w1",
        harness: "claude_code",
        state: "working",
        since: "2026-04-20T17:00:00.000Z",
        updated_at: "2026-04-20T17:00:00.000Z",
      },
      {
        host: "h-01j00000000000000000000001",
        observer_key: "w2",
        harness: "claude_code",
        state: "working",
        since: "2026-04-20T17:00:00.000Z",
        updated_at: "2026-04-20T17:00:00.000Z",
      },
    ];
    render(
      <ProjectStatsRow
        project={project}
        stats={{
          agents_running: 3,
          agents_idle: 0,
          agents_stalled: 0,
          finished_24h: 0,
          agent_ms_24h: 0,
          timed_steps: 0,
          instant_excluded: 0,
        }}
      />,
    );
    const tile = document.querySelector<HTMLElement>('[data-stat="agents"]')!;
    expect(tile.querySelector(".pstat-v")?.textContent).toBe("3");
    expect(tile.querySelector(".pstat-n")?.textContent).toContain("1 tracked · 2 workers");
  });
});
