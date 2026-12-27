import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { formatHostTag } from "../api/format";
import { ClientContext } from "../api/store";
import type { ClaimState, FeatureState, Graph, ProjectState, Snapshot } from "../api/types";
import { showFinishedLabel } from "../components/PlanMap";
import { movingSteps, shortProjectTitle, trayOrder, TrayPopover } from "../components/TrayPopover";
import { buildLanes, focusWindow } from "../graph/lanes";
import { I18nProvider, translator, type LanguagePreference } from "../i18n";
import type { StalledStep } from "../state/now";
import { stalledText } from "../views/Brief";
import { EVALUATED_AT, FakeClient, makeProject, makeSnapshot, ulid } from "./fixtures";

const AT = "2026-02-10T14:00:00.000Z";
const HELD: ClaimState = { state: "held", since: AT, last_word: AT };

function step(node: string, overrides: Partial<FeatureState> = {}): FeatureState {
  const base = makeProject("alpha").features["core/one"]!;
  return { ...base, node, title: node, depends_on: [], unblocks: [], gate: "open", ...overrides };
}

const atWork = (session: string, node: string, anchor = AT) =>
  step(node, {
    progress: "doing",
    liveness: "live",
    session,
    claim: HELD,
    eta: {
      agent_range: { min_s: 600, max_s: 1200 },
      anchor,
      paused_s: 0,
      agent_finish: { earliest: "2026-02-10T15:10:00.000Z", latest: "2026-02-10T15:20:00.000Z" },
      late_by_s: 0,
      paused: false,
    },
  });

function project(
  slug: string,
  features: FeatureState[],
  { active = 0, needs = 0, title = slug, quiet = false } = {},
): ProjectState {
  const value = makeProject(slug, { features: Object.fromEntries(features.map((item) => [item.node, item])) });
  value.summary = {
    ...value.summary,
    slug,
    title,
    active_agents: active,
    needs_count: needs,
    variance: quiet ? "quiet" : "active",
  };
  value.needs_you = [];
  return value;
}

function snapshotOf(...projects: ProjectState[]): Snapshot {
  const snapshot = makeSnapshot({ withRescue: false });
  snapshot.state.projects = Object.fromEntries(projects.map((value) => [value.summary.slug, value]));
  snapshot.needs = [];
  snapshot.presence = [];
  snapshot.brief.delivered = [];
  return snapshot;
}

function Tray({
  snapshot,
  onOpen = vi.fn(),
  onOpenProject,
}: {
  snapshot: Snapshot;
  onOpen?: (need: null | unknown) => void;
  onOpenProject?: (slug: string) => void;
}) {
  return (
    <ClientContext.Provider value={new FakeClient()}>
      <TrayPopover
        snapshot={snapshot}
        canMutate
        onOpen={onOpen}
        {...(onOpenProject ? { onOpenProject } : {})}
        onAnswered={vi.fn()}
        onRefresh={vi.fn()}
      />
    </ClientContext.Provider>
  );
}

const names = (container: HTMLElement) =>
  [...container.querySelectorAll(".tray-card .tray-card-name")].map((row) => row.textContent);

function inLanguage<T>(preference: LanguagePreference, run: () => T): T {
  render(<I18nProvider preference={preference}>{null}</I18nProvider>);
  try {
    return run();
  } finally {
    render(<I18nProvider preference="en">{null}</I18nProvider>);
  }
}

describe("tray popover redesign", () => {
  it("counts moving steps and working agents with their units and keeps the quiet project behind a disclosure", async () => {
    const user = userEvent.setup();
    const one = project("one", [atWork(ulid(901), "a")], { active: 1 });
    const two = project("two", [atWork(ulid(902), "b")], { active: 1 });
    const rest = project("rest", [step("c", { progress: "planned" })], { quiet: true });
    const { container } = render(<Tray snapshot={snapshotOf(one, two, rest)} />);
    expect(screen.getByRole("heading", { name: "Moving now" }).querySelector(".n")).toBeNull();
    expect(screen.getByTestId("tray-summary")).toHaveTextContent("2 steps moving");
    expect(screen.getByTestId("tray-summary")).toHaveTextContent("1 quiet project");
    expect(container.querySelector(".pop-status")?.textContent).toBe("2 agents working");
    expect(names(container)).toEqual(["one", "two"]);
    expect(container.querySelector('[aria-label="Needs you"]')).toBeNull();
    expect(container.textContent).not.toMatch(/Nothing needs you/);
    expect(container.querySelector(".pop-foot-left")?.textContent).toMatch(/^Updated /);
    const toggle = screen.getByRole("button", { name: "1 quiet project" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(screen.queryByRole("button", { name: "Open rest" })).toBeNull();
    await user.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("button", { name: "Open rest" })).toBeInTheDocument();
  });

  it("keeps the order stable when agents pulse or their count changes", () => {
    const busy = project("busy", [atWork(ulid(911), "a"), atWork(ulid(912), "b")], { active: 2 });
    const calm = project("calm", [atWork(ulid(913), "c")], { active: 1 });
    const asks = project("zeta", [atWork(ulid(914), "d")], { active: 1, needs: 1 });
    const first = snapshotOf(calm, busy, asks);
    const { container, rerender } = render(<Tray snapshot={first} />);
    expect(names(container)).toEqual(["zeta", "busy", "calm"]);
    const next = structuredClone(first);
    const calmNext = next.state.projects.calm!;
    calmNext.features.e = atWork(ulid(915), "e");
    calmNext.features.f = atWork(ulid(916), "f");
    calmNext.summary.active_agents = 3;
    next.state.projects.busy!.features.a!.claim = { ...HELD, last_word: "2026-02-10T14:59:00.000Z" };
    rerender(<Tray snapshot={next} />);
    expect(names(container)).toEqual(["zeta", "busy", "calm"]);
    expect(trayOrder([calm, asks, busy]).map((value) => value.summary.slug)).toEqual(["zeta", "busy", "calm"]);
  });

  it("sorts a project's moving steps by start, newest first, then by node", () => {
    const value = project(
      "p",
      [
        atWork(ulid(921), "b", "2026-02-10T13:00:00.000Z"),
        atWork(ulid(922), "a", "2026-02-10T13:00:00.000Z"),
        atWork(ulid(923), "z", "2026-02-10T14:30:00.000Z"),
      ],
      { active: 3 },
    );
    expect(movingSteps(value).map((feature) => feature.node)).toEqual(["z", "a", "b"]);
    const { container } = render(<Tray snapshot={snapshotOf(value)} />);
    expect(container.querySelector(".tray-card-step-t")?.textContent).toBe("z");
    expect(container.querySelector(".tray-more-pill")?.textContent).toBe("+2");
  });

  it("shows a short title, a progress bar with stale steps, and the latest pulse", () => {
    const work = atWork(ulid(931), "w");
    const value = project(
      "thread",
      [
        work,
        step("done1", { progress: "done" }),
        step("done2", { progress: "verified" }),
        step("gone", { progress: "dropped" }),
        step("dead", { progress: "doing", liveness: "lost" }),
        step("next", { progress: "planned" }),
      ],
      { active: 1, title: "PageTurn: page feedback + live documents" },
    );
    value.activity = [
      {
        ts: "2026-02-10T14:46:00.000Z",
        actor: "agent",
        actor_kind: "agent",
        icon: "bot",
        text: "pulse",
        msg: { key: "act.pulse", args: { message: { t: "text", v: "Wired the lane store" } } },
        node: "w",
        count: 1,
      },
    ];
    const { container } = render(<Tray snapshot={snapshotOf(value)} />);
    const card = container.querySelector<HTMLElement>(".tray-card")!;
    const name = card.querySelector(".tray-card-name")!;
    expect(name.textContent).toBe("PageTurn");
    expect(name.getAttribute("title")).toBe("PageTurn: page feedback + live documents");
    expect(card.querySelector(".tray-card-count")?.textContent).toBe("2/5");
    expect(card.querySelector(".tray-stale")?.textContent).toBe("1 stale");
    expect(card.querySelectorAll(".tray-bar i")).toHaveLength(3);
    expect(card.querySelector(".tray-eta")?.textContent).toMatch(/^~\d\d:\d\d$/);
    expect(card.querySelector(".tray-card-note-t")?.textContent).toBe("Wired the lane store");
    expect(card.querySelector(".tray-card-note-age")?.textContent).toBe("14m ago");
    expect(card.querySelector(".track")).toBeNull();
  });

  it("shortens only long titles with a subtitle", () => {
    expect(shortProjectTitle("PageTurn: page feedback + live documents")).toBe("PageTurn");
    expect(shortProjectTitle("Agendar: radar")).toBe("Agendar: radar");
    expect(shortProjectTitle("A very long project title without any subtitle")).toBe(
      "A very long project title without any subtitle",
    );
  });

  it("opens the exact project from a card and a quiet row, or just the window without onOpenProject", async () => {
    const user = userEvent.setup();
    const busy = project("busy", [atWork(ulid(941), "a")], { active: 1 });
    const rest = project("rest", [step("c", { progress: "planned" })], { quiet: true });
    const onOpen = vi.fn();
    const onOpenProject = vi.fn();
    const { unmount } = render(
      <Tray snapshot={snapshotOf(busy, rest)} onOpen={onOpen} onOpenProject={onOpenProject} />,
    );
    await user.click(screen.getByRole("button", { name: "Open busy" }));
    expect(onOpenProject).toHaveBeenLastCalledWith("busy");
    await user.click(screen.getByRole("button", { name: "1 quiet project" }));
    await user.click(screen.getByRole("button", { name: "Open rest" }));
    expect(onOpenProject).toHaveBeenLastCalledWith("rest");
    expect(onOpen).not.toHaveBeenCalled();
    unmount();

    render(<Tray snapshot={snapshotOf(busy, rest)} onOpen={onOpen} />);
    await user.click(screen.getByRole("button", { name: "Open busy" }));
    expect(onOpen).toHaveBeenCalledWith(null);
  });

  it("opens the project in the main window from the app's popover", async () => {
    const { App } = await import("../App");
    const { SnapshotStore } = await import("../api/store");
    const user = userEvent.setup();
    const snapshot = makeSnapshot();
    const client = new FakeClient(snapshot);
    render(<App client={client} store={new SnapshotStore(client)} surface="popover" />);
    await user.click(await screen.findByRole("button", { name: "Show projects" }));
    await user.click(await screen.findByRole("button", { name: "Open beta" }));
    expect(client.calls.find((call) => call.command === "show_main")?.request).toEqual({
      project: "beta",
      item_id: "project:beta",
    });
  });

  it("keeps Needs you above the counts with its amber badge when something waits", async () => {
    const user = userEvent.setup();
    const snapshot = makeSnapshot();
    const { container } = render(<Tray snapshot={snapshot} />);
    const needs = screen.getByRole("heading", { name: /^Needs you/ });
    const summary = screen.getByTestId("tray-summary");
    expect(needs.compareDocumentPosition(summary) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(needs.querySelector(".n.on")?.textContent).toBe("3");
    expect(container.querySelector(".pop-pill.need")?.textContent).toBe("3 waiting");
    await user.click(screen.getByRole("button", { name: "Show projects" }));
    const beta = screen.getByRole("button", { name: "Open beta" });
    expect(within(beta).getByText("1").className).toBe("tray-need-pill");
  });

  it("says it in three languages", () => {
    expect(translator("en")("tray.working")).toBe("Moving now");
    expect(translator("en")("side.working_now")).toBe(translator("en")("dash.sec.moving"));
    expect(translator("zh-Hans")("side.working_now")).toBe(translator("zh-Hans")("dash.sec.moving"));
    expect(translator("zh-Hant")("side.working_now")).toBe(translator("zh-Hant")("dash.sec.moving"));
    expect(translator("zh-Hans")("tray.working")).toBe("进行中");
    expect(translator("zh-Hant")("tray.working")).toBe("進行中");
    expect(translator("en")("tray.quiet_projects.other", { n: 2 })).toBe("2 quiet projects");
    expect(translator("zh-Hans")("now.nothing_moving")).toBe("目前没有进行中的工作。");
    expect(translator("en")("now.nothing_moving")).toBe("Nothing is moving right now.");
  });
});

describe("wave-1 visual fixes", () => {
  it("shortens a raw host id and leaves a host name alone", () => {
    expect(formatHostTag("h-01h0000000000000000004desk")).toBe("host · desk");
    expect(formatHostTag("H-01H0000000000000000004DESK")).toBe("host · DESK");
    expect(formatHostTag("mac-studio")).toBe("mac-studio");
    expect(formatHostTag("h-short")).toBe("h-short");
  });

  it("never says abandoned just now ago", () => {
    const abandoned = (since: string): StalledStep => ({
      feature: step("x"),
      agent: "abandoned",
      since,
      lateS: 0,
      due: undefined,
      needId: undefined,
    });
    expect(stalledText(abandoned("2026-02-10T14:59:30.000Z"), EVALUATED_AT)).toBe("abandoned · open to any agent");
    expect(stalledText(abandoned("2026-02-10T14:00:00.000Z"), EVALUATED_AT)).toBe("abandoned 1h ago · open to any agent");
    inLanguage("zh-Hans", () =>
      expect(stalledText(abandoned("2026-02-10T14:59:30.000Z"), EVALUATED_AT)).toBe("刚刚无人在做 · 任何 agent 都可接手"),
    );
    inLanguage("zh-Hant", () =>
      expect(stalledText(abandoned("2026-02-10T14:59:30.000Z"), EVALUATED_AT)).toBe("剛剛無人在做 · 任何 agent 都可接手"),
    );
  });

  it("names dropped steps apart from finished ones behind Show finished", () => {
    expect(showFinishedLabel(13, 1)).toBe("Show 13 finished · 1 dropped");
    expect(showFinishedLabel(0, 2)).toBe("Show 2 dropped");
    expect(showFinishedLabel(14, 0)).toBe("Show 14 finished");
    inLanguage("zh-Hans", () => expect(showFinishedLabel(13, 1)).toBe("显示 13 个已完成 · 1 个已放弃"));
    inLanguage("zh-Hant", () => expect(showFinishedLabel(13, 1)).toBe("顯示 13 個已完成 · 1 個已放棄"));

    const steps = [
      step("m/open", { milestone: "M", progress: "doing", liveness: "live" }),
      step("m/d1", { milestone: "M", progress: "done" }),
      step("m/d2", { milestone: "M", progress: "verified" }),
      step("m/x", { milestone: "M", progress: "dropped" }),
    ];
    const graph = {
      nodes: steps.map((item) => ({
        id: `feature:${item.node}`,
        kind: "feature" as const,
        label: item.title,
        feature: item.node,
        state: item.progress,
        assumed: false,
      })),
      edges: [] as Graph["edges"],
    };
    const features = Object.fromEntries(steps.map((item) => [item.node, item]));
    const lane = buildLanes(graph, features).lanes[0]!;
    const window = focusWindow(lane, features);
    expect(window.hiddenFinished).toBe(3);
    expect(window.hiddenDropped).toBe(1);
  });
});
