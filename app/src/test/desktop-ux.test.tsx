import { createRef, useState } from "react";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { formatAgo } from "../api/format";
import { ClientContext } from "../api/store";
import type { DeliveryState, ResolveRescueRequest, Snapshot } from "../api/types";
import { NARROW_WIDTH, Shell } from "../components/Shell";
import { Sidebar, sidebarRows } from "../components/Sidebar";
import { TrayPopover } from "../components/TrayPopover";
import { buildFixtureSnapshot } from "../dev/fixtures";
import { I18nProvider, translator, type Language, type LanguagePreference } from "../i18n";
import { MESSAGES } from "../i18n/messages";
import { boardCounts, isQuietProject, liveProjects, projectGroup, shownNeeds } from "../state/counts";
import { disclosureCounts } from "../state/delivery";
import { nowBoard, stalledCount } from "../state/now";
import { Brief } from "../views/Brief";
import { useLabel } from "../views/Decision";
import { Delivery } from "../views/Delivery";
import { FakeClient, makeDeliveryProject, makeDeliverySnapshot, makeSnapshot } from "./fixtures";

const here = path.dirname(fileURLToPath(import.meta.url));
const source = (file: string) => readFileSync(path.join(here, "..", file), "utf8");
const LANGUAGES: Language[] = ["en", "zh-Hans", "zh-Hant"];

function inLanguage<T>(preference: LanguagePreference, run: () => T): T {
  render(<I18nProvider preference={preference}>{null}</I18nProvider>);
  try {
    return run();
  } finally {
    render(<I18nProvider preference="en">{null}</I18nProvider>);
  }
}

function renderTray(snapshot: Snapshot) {
  return render(
    <ClientContext.Provider value={new FakeClient(snapshot)}>
      <TrayPopover snapshot={snapshot} canMutate onOpen={vi.fn()} onAnswered={vi.fn()} onRefresh={vi.fn()} />
    </ClientContext.Provider>,
  );
}

function renderBrief(snapshot: Snapshot, props: Partial<Parameters<typeof Brief>[0]> = {}) {
  const client = new FakeClient(snapshot);
  const onSelect = vi.fn();
  const view = render(
    <ClientContext.Provider value={client}>
      <Brief snapshot={snapshot} onSelect={onSelect} canMutate {...props} />
    </ClientContext.Provider>,
  );
  return { client, onSelect, ...view };
}

describe("P1-1 · the Mac review is as honest as the iPhone's", () => {
  function Review({ delivery, client = new FakeClient(makeDeliverySnapshot()) }: { delivery?: DeliveryState; client?: FakeClient }) {
    const fixture = makeDeliveryProject();
    const [sendBackOpen, setSendBackOpen] = useState(false);
    return (
      <ClientContext.Provider value={client}>
        <Delivery
          project={fixture.project}
          delivery={delivery ?? fixture.delivery}
          need={fixture.need}
          anchor="2026-02-10T15:00:00.000Z"
          canMutate
          sendBackOpen={sendBackOpen}
          onSendBackOpen={setSendBackOpen}
          onResolved={vi.fn()}
          onRefresh={vi.fn()}
        />
      </ClientContext.Provider>
    );
  }

  it("counts what the agent files under each heading of its disclosure", () => {
    expect(disclosureCounts({ proven: ["a"], not_proven_yet: ["b", "c"], faked_for_now: [] })).toEqual({
      proven: 1,
      unproven: 2,
      faked: 0,
    });
    expect(disclosureCounts(undefined)).toEqual({ proven: 0, unproven: 0, faked: 0 });
  });

  it("lists not proven yet and faked for now in full ahead of Proven, each with its count and no summary chips", () => {
    const { container } = render(<Review />);
    expect(screen.queryByTestId("disclosure-summary")).toBeNull();
    expect(container.querySelector(".dl-chip, .dl-sum, .disc")).toBeNull();
    const caveats = container.querySelector<HTMLElement>(".cav")!;
    const proven = container.querySelector<HTMLElement>(".pv")!;
    expect(caveats.compareDocumentPosition(proven) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(caveats).getByText("Large library speed")).toBeInTheDocument();
    expect(within(caveats).getByText("Alias list is a sample")).toBeInTheDocument();
    expect([...caveats.querySelectorAll(".dg-n")].map((node) => node.textContent)).toEqual(["1", "1"]);
    expect(proven.querySelector(".dg-n")).toHaveTextContent("1");
  });

  it("repeats “N not proven · N faked” beside Accept and takes the amber emphasis off it", () => {
    const { container } = render(<Review />);
    const caveat = screen.getByTestId("accept-caveat");
    expect(caveat).toHaveTextContent("1 not proven · 1 faked");
    const accept = container.querySelector<HTMLButtonElement>("[data-accept]")!;
    expect(accept).toHaveTextContent(/^Accept/);
    expect(caveat.closest(".dl-rail-foot")).toBe(accept.closest(".dl-rail-foot"));
    expect(accept).not.toHaveClass("primary");
    expect(container.querySelector(".dl-rail-foot .btn.primary")).toBeNull();
    const described = document.getElementById(accept.getAttribute("aria-describedby")!);
    expect(described).toHaveTextContent("1 not proven · 1 faked");
  });

  it("names only what is there: faked alone, or not proven alone", () => {
    const fixture = makeDeliveryProject();
    const fakedOnly = { ...fixture.delivery, disclosure: { proven: ["x"], not_proven_yet: [], faked_for_now: ["a", "b"] } };
    const { unmount, container } = render(<Review delivery={fakedOnly} />);
    expect(screen.getByTestId("accept-caveat")).toHaveTextContent(/^2 faked$/);
    expect(container.querySelector('[data-disclosed="not_proven_yet"]')).toHaveTextContent("None claimed");
    unmount();
    const unprovenOnly = { ...fixture.delivery, disclosure: { proven: [], not_proven_yet: ["a"], faked_for_now: [] } };
    render(<Review delivery={unprovenOnly} />);
    expect(screen.getByTestId("accept-caveat")).toHaveTextContent(/^1 not proven$/);
  });

  it("keeps Accept the amber primary when everything is proven", () => {
    const fixture = makeDeliveryProject();
    const proven = { ...fixture.delivery, disclosure: { proven: ["a", "b"], not_proven_yet: [], faked_for_now: [] } };
    const { container } = render(<Review delivery={proven} />);
    expect(screen.queryByTestId("accept-caveat")).toBeNull();
    expect(container.querySelector("[data-accept]")).toHaveClass("primary");
    expect(container.querySelector('[data-disclosed="proven"] .dg-n')).toHaveTextContent("2");
  });

  it("says the caveat in Chinese too", () => {
    expect(translator("zh-Hans")("dl.caveat.unproven", { n: 2 })).toBe("2 项未证实");
    expect(translator("zh-Hant")("dl.caveat.faked", { n: 1 })).toBe("1 項模擬");
  });
});

describe("P1-4 · one selector behind every count, one format for every age", () => {
  const snapshot = buildFixtureSnapshot();
  const counts = boardCounts(snapshot);

  it("puts every project in exactly one group and never calls a needs-only project moving", () => {
    const projects = liveProjects(snapshot);
    expect(counts.movingProjects + counts.stillProjects + counts.quietProjects).toBe(projects.length);
    for (const project of projects) {
      const moving = Object.values(project.features).some((feature) => feature.progress === "doing" && feature.liveness === "live");
      if (project.summary.needs_count > 0 && !moving) expect(projectGroup(project)).not.toBe("moving");
      if (project.summary.needs_count > 0) expect(isQuietProject(project)).toBe(false);
    }
    expect(projects.some((project) => project.summary.needs_count > 0 && projectGroup(project) === "still")).toBe(true);
  });

  it("shows the same quiet-project count in the sidebar and the tray", async () => {
    const side = render(<Sidebar snapshot={snapshot} selection={null} quietOpen={false} onSelect={vi.fn()} onToggleQuiet={vi.fn()} />);
    expect(screen.getByRole("button", { name: `${counts.quietProjects} more quiet` })).toBeInTheDocument();
    expect(side.container.querySelectorAll("[data-row^='project:']")).toHaveLength(counts.projects - counts.quietProjects);
    side.unmount();

    const tray = renderTray(snapshot);
    const summary = screen.getByTestId("tray-summary");
    expect(within(summary).getByText(`${counts.quietProjects} quiet projects`)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Show projects" }));
    const toggle = tray.container.querySelector(".tray-quiet-toggle")!;
    expect(toggle.textContent).toBe(`${counts.quietProjects} quiet projects`);
    fireEvent.click(toggle);
    const hidden = [...tray.container.querySelectorAll(".tray-quiet-list [data-tray-project]")].map((row) =>
      row.getAttribute("data-tray-project"),
    );
    expect(hidden.sort()).toEqual(
      liveProjects(snapshot)
        .filter(isQuietProject)
        .map((project) => project.summary.slug)
        .sort(),
    );
  });

  it("shows the same moving and stalled step counts in the sidebar, on Now and in the tray", () => {
    const board = nowBoard(snapshot);
    expect(board.moving).toHaveLength(counts.movingSteps);
    expect(stalledCount(board)).toBe(counts.stalledSteps);
    expect(board.needs).toHaveLength(counts.needs);

    const side = render(<Sidebar snapshot={snapshot} selection={null} quietOpen={false} onSelect={vi.fn()} onToggleQuiet={vi.fn()} />);
    const jump = (section: string) => side.container.querySelector(`[data-jump="${section}"] .side-jump-n`)?.textContent;
    expect(jump("needs")).toBe(String(counts.needs));
    expect(jump("moving")).toBeUndefined();
    expect(jump("stalled")).toBe(String(counts.stalledSteps));
    side.unmount();

    const now = renderBrief(snapshot);
    expect(screen.getByTestId("dash-summary").textContent).toContain(`${counts.movingSteps} tasks in progress`);
    expect(screen.getByTestId("dash-summary").textContent).toContain(`${counts.stalledSteps} at risk`);
    expect(now.container.querySelectorAll('[data-dash="moving"] .dash-move')).toHaveLength(counts.movingSteps);
    const risks = now.container.querySelector<HTMLElement>('[data-dash="stalled"]')!;
    expect(risks.querySelectorAll(".dash-li.stalled")).toHaveLength(2);
    fireEvent.click(risks.querySelector("button.more")!);
    expect(risks.querySelectorAll(".dash-li.stalled")).toHaveLength(counts.stalledSteps);
    now.unmount();

    renderTray(snapshot);
    const summary = screen.getByTestId("tray-summary");
    expect(summary.querySelector('[data-sum="moving"]')?.textContent).toBe(`${counts.movingSteps} steps moving`);
    expect(summary.querySelector('[data-sum="stalled"]')?.textContent).toBe(`${counts.stalledSteps} stalled`);
  });

  it("says each number's unit in the tray: agents in the header, steps and projects in the summary", () => {
    const { container } = renderTray(snapshot);
    const working = counts.agents.working;
    expect(container.querySelector(".pop-status")?.textContent).toContain(`${working} agents working`);
    expect(container.querySelector(".pop-status")?.textContent).not.toMatch(/\d+ working/);
    for (const heading of container.querySelectorAll(".pop-sec:not([aria-label='Needs you']) .pop-h")) {
      expect(heading.querySelector(".n")).toBeNull();
    }
  });

  it("lists under Moving now only projects with a moving step", () => {
    const { container } = renderTray(snapshot);
    fireEvent.click(screen.getByRole("button", { name: "Show projects" }));
    expect(container.querySelectorAll(".tray-card")).toHaveLength(counts.movingProjects);
    expect(container.querySelectorAll("[data-testid='tray-still'] [data-tray-project]")).toHaveLength(counts.stillProjects);
  });

  it("gives one name to the moving list everywhere", () => {
    for (const language of LANGUAGES) {
      const t = translator(language);
      expect(t("side.working_now")).toBe(t("dash.sec.moving"));
      expect(t("tray.working")).toBe(t("dash.sec.moving"));
    }
    expect(translator("en")("dash.sec.moving")).toBe("Moving now");
  });

  it("writes a need's age the same way in the sidebar, on Now and in the tray", () => {
    const base = makeSnapshot({ withRescue: false });
    base.needs = base.needs.filter((need) => need.id === "need-two");
    const need = base.needs[0]!;
    const age = formatAgo(need.since, base.state.evaluated_at);
    expect(age).toMatch(/ago$/);
    expect(need.waiting_minutes).toBe(90);

    const side = render(
      <Sidebar snapshot={base} selection={{ kind: "inbox" }} quietOpen={false} onSelect={vi.fn()} onToggleQuiet={vi.fn()} />,
    );
    expect(side.container.querySelector(`[data-row="need:${need.id}"] .tr`)?.textContent).toBe(age);
    side.unmount();

    const now = renderBrief(base);
    expect(now.container.querySelector(`[data-need="${need.id}"] .dash-meta`)?.textContent).toMatch(new RegExp(`· ${age}$`));
    now.unmount();

    const tray = renderTray(base);
    expect(tray.container.querySelector(".pop-meta-age")?.textContent).toBe(`· ${age}`);
  });

  it("counts the same needs everywhere, without an archived project's", () => {
    const base = makeSnapshot();
    base.state.projects.beta!.summary.archived = true;
    const ids = shownNeeds(base).map((need) => need.id);
    expect(ids).not.toContain("need-two");
    expect(nowBoard(base).needs.map((row) => row.need.id)).toEqual(ids);
    expect(sidebarRows(base, false).filter((row) => row.kind === "need").map((row) => row.id)).toEqual(ids);
    const { container } = renderTray(base);
    expect(container.querySelector(".pop-h .n.on")?.textContent).toBe(String(ids.length));
  });
});

describe("P2-2 · the sidebar keeps its room for projects", () => {
  it("replaces the Needs you and Moving now lists with counts and jump links while Now is open", async () => {
    const user = userEvent.setup();
    const snapshot = buildFixtureSnapshot();
    const onJump = vi.fn();
    const { container } = render(
      <Sidebar snapshot={snapshot} selection={null} quietOpen={false} onSelect={vi.fn()} onJump={onJump} onToggleQuiet={vi.fn()} />,
    );
    expect(container.querySelectorAll("[data-row^='need:']")).toHaveLength(0);
    expect(screen.queryByTestId("working-now")).toBeNull();
    const jumps = screen.getByTestId("side-jumps");
    expect([...jumps.querySelectorAll("[data-jump]")].map((row) => row.getAttribute("data-jump"))).toEqual([
      "needs",
      "stalled",
    ]);
    const scroll = container.querySelector(".side-scroll")!;
    const kinds = [...scroll.children].map((child) =>
      child.matches(".side-nav") ? "nav" : child.matches(".side-jumps") ? "jumps" : child.matches(".gh") ? "projects-header" : child.matches("[data-row^='project:']") ? "project" : "other",
    );
    expect(kinds.slice(0, 2)).toEqual(["nav", "jumps"]);
    expect(kinds.indexOf("projects-header")).toBeLessThanOrEqual(3);
    expect(kinds.filter((kind) => kind === "project").length).toBeGreaterThan(0);

    await user.click(within(jumps).getByRole("button", { name: /^Needs you: \d+\. Show on Now$/ }));
    expect(onJump).toHaveBeenLastCalledWith("needs");
    await user.click(jumps.querySelector<HTMLElement>('[data-jump="stalled"]')!);
    expect(onJump).toHaveBeenLastCalledWith("stalled");
  });

  it("brings the lists back on any other page, where they are the way between items", () => {
    const snapshot = buildFixtureSnapshot();
    const { container } = render(
      <Sidebar snapshot={snapshot} selection={{ kind: "project", id: "agendar" }} quietOpen={false} onSelect={vi.fn()} onToggleQuiet={vi.fn()} />,
    );
    expect(screen.queryByTestId("side-jumps")).toBeNull();
    expect(container.querySelectorAll("[data-row^='need:']")).toHaveLength(boardCounts(snapshot).needs);
    expect(screen.getByTestId("working-now")).toBeInTheDocument();
  });

  it("keeps ↑/↓ traversal over needs then projects unchanged", () => {
    const snapshot = makeSnapshot();
    const rows = sidebarRows(snapshot, false);
    expect(rows.filter((row) => row.kind === "need").map((row) => row.id)).toEqual(["need-one", "need-two", "rescue-one"]);
    expect(rows.some((row) => row.kind === "project" && row.id === "delta")).toBe(false);
    expect(sidebarRows(snapshot, true).some((row) => row.kind === "project" && row.id === "delta")).toBe(true);
  });

  describe("narrow windows", () => {
    const width = window.innerWidth;
    function resize(next: number) {
      Object.defineProperty(window, "innerWidth", { configurable: true, writable: true, value: next });
      act(() => {
        window.dispatchEvent(new Event("resize"));
      });
    }
    beforeEach(() => window.localStorage.clear());
    afterEach(() => resize(width));

    function renderShell(onSelect = vi.fn()) {
      return render(
        <Shell
          snapshot={makeSnapshot()}
          phase="ready"
          error={null}
          filter=""
          selection={null}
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
    }
    const collapsed = (container: HTMLElement) => container.querySelector(".win")!.className.includes("pane-collapsed");

    it(`folds the sidebar away at ${NARROW_WIDTH}px or less and restores it when the window widens`, () => {
      const { container } = renderShell();
      expect(collapsed(container)).toBe(false);
      resize(NARROW_WIDTH);
      expect(collapsed(container)).toBe(true);
      expect(container.querySelector(".win")).toHaveAttribute("data-narrow");
      expect(window.localStorage.getItem("agendar.pane.collapsed")).toBe("0");
      resize(NARROW_WIDTH + 1);
      expect(collapsed(container)).toBe(false);
      expect(container.querySelector(".win")).not.toHaveAttribute("data-narrow");
    });

    it("starts folded in a window that opens narrow (860×600)", () => {
      resize(860);
      const { container } = renderShell();
      expect(collapsed(container)).toBe(true);
      expect(screen.getByRole("button", { name: "Show sidebar" })).toHaveAttribute("aria-pressed", "false");
    });

    it("still opens from the toggle in a narrow window, and folds back once a destination is picked", async () => {
      const user = userEvent.setup();
      resize(860);
      const onSelect = vi.fn();
      const { container } = renderShell(onSelect);
      await user.click(screen.getByRole("button", { name: "Show sidebar" }));
      expect(collapsed(container)).toBe(false);
      await user.click(container.querySelector<HTMLElement>('[data-row="project:alpha"]')!);
      expect(onSelect).toHaveBeenCalledWith({ kind: "project", id: "alpha" });
      expect(collapsed(container)).toBe(true);
      expect(window.localStorage.getItem("agendar.pane.collapsed")).toBe("0");
    });

    it("keeps a sidebar hidden by hand hidden when the window widens again", async () => {
      const user = userEvent.setup();
      const { container } = renderShell();
      await user.click(screen.getByRole("button", { name: "Hide sidebar" }));
      resize(800);
      resize(1200);
      expect(collapsed(container)).toBe(true);
    });
  });
});

describe("P0-6 · an empty board says what to do next", () => {
  function emptySnapshot(): Snapshot {
    const snapshot = makeSnapshot({ withRescue: false });
    snapshot.state.projects = {};
    snapshot.needs = [];
    snapshot.brief.delivered = [];
    snapshot.presence = [];
    return snapshot;
  }

  it("shows both commands, each one click to copy, and a jump to Settings › Agents", async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const { onSelect } = renderBrief(emptySnapshot());
    expect(screen.getByRole("heading", { name: "Now" })).toBeInTheDocument();
    expect(screen.getByText("All quiet")).toBeInTheDocument();
    const card = screen.getByTestId("first-steps");
    expect(within(card).getByRole("heading", { name: "Connect your first agent" })).toBeInTheDocument();
    expect(within(card).getByText("agendar bind --yes")).toBeInTheDocument();
    expect(within(card).getByText("agendar init")).toBeInTheDocument();

    await user.click(within(card).getByRole("button", { name: /agendar bind --yes/ }));
    expect(writeText).toHaveBeenLastCalledWith("agendar bind --yes");
    expect(await within(card).findByText("Copied")).toBeInTheDocument();
    await user.click(within(card).getByRole("button", { name: /agendar init/ }));
    expect(writeText).toHaveBeenLastCalledWith("agendar init");

    await user.click(within(card).getByRole("button", { name: "Open Settings › Agents" }));
    expect(onSelect).toHaveBeenCalledWith({ kind: "settings", id: "agents" });
  });

  it("stays out of the way once an agent is connected", () => {
    const snapshot = emptySnapshot();
    const delta = makeSnapshot().state.projects.delta!;
    delta.summary.active_agents = 1;
    snapshot.state.projects = { delta };
    renderBrief(snapshot);
    expect(screen.getByText("All quiet")).toBeInTheDocument();
    expect(screen.queryByTestId("first-steps")).toBeNull();
    expect(screen.getByText(/^Agents are connected\./)).toBeInTheDocument();
  });

  it("says no agents are connected, not “your first agent”, when projects already exist", () => {
    const snapshot = emptySnapshot();
    snapshot.state.projects = { delta: makeSnapshot().state.projects.delta! };
    renderBrief(snapshot);
    const card = screen.getByTestId("first-steps");
    expect(within(card).getByRole("heading", { name: "No agents connected" })).toBeInTheDocument();
  });

  it("is written in all three languages", () => {
    for (const language of LANGUAGES) {
      const t = translator(language);
      for (const key of ["dash.start.title", "dash.start.body", "dash.start.bind", "dash.start.init", "dash.start.open_agents"] as const) {
        expect(t(key).length).toBeGreaterThan(0);
        if (language !== "en") expect(t(key)).not.toBe(translator("en")(key));
      }
    }
  });
});

describe("P2-3 · a stalled row can be acted on where it is", () => {
  function stalledSnapshot(): Snapshot {
    const snapshot = makeSnapshot();
    return snapshot;
  }

  it("offers Pause and Drop on the row of a stopped step, beside the row, never inside its button", () => {
    const { container } = renderBrief(stalledSnapshot());
    const row = container.querySelector<HTMLElement>('[data-stalled="core/one"]')!;
    const acts = within(row).getByRole("group", { name: /^Actions for / });
    expect(within(acts).getByRole("button", { name: /^Pause · / })).toBeEnabled();
    expect(within(acts).getByRole("button", { name: /^Drop / })).toBeEnabled();
    expect(row.querySelector("button button")).toBeNull();
    expect(row.querySelector("button.dash-li.stalled")).not.toBeNull();
  });

  it("pauses through the step's rescue item and refreshes", async () => {
    const user = userEvent.setup();
    const onRefresh = vi.fn();
    const snapshot = stalledSnapshot();
    const { client, onSelect, container } = renderBrief(snapshot, { onRefresh });
    const row = container.querySelector<HTMLElement>('[data-stalled="core/one"]')!;
    await user.click(within(row).getByRole("button", { name: /^Pause · / }));
    await waitFor(() => expect(client.order).toContain("resolve_rescue"));
    const request = client.calls.find((call) => call.command === "resolve_rescue")!.request as ResolveRescueRequest;
    expect(request).toMatchObject({ item_id: "rescue-one", action: "pause" });
    expect(request.expected_rescue_revision).toBe(snapshot.needs.find((need) => need.id === "rescue-one")!.revision);
    await waitFor(() => expect(onRefresh).toHaveBeenCalled());
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("offers Free on a step whose claim is no longer held, and sends it back to planned", async () => {
    const user = userEvent.setup();
    const snapshot = stalledSnapshot();
    const gamma = snapshot.state.projects.gamma!;
    gamma.features["core/one"] = {
      ...gamma.features["core/one"]!,
      progress: "doing",
      liveness: "quiet",
      claim: { state: "free", since: "2026-02-10T12:00:00.000Z", last_word: "2026-02-10T11:00:00.000Z" },
    };
    const { client, container } = renderBrief(snapshot);
    const row = container.querySelector<HTMLElement>('[data-stalled="core/one"]')!;
    const free = within(row).getByRole("button", { name: /^Re-open / });
    expect(free).toHaveTextContent("Free");
    await user.click(free);
    const form = row.querySelector("form")!;
    await user.click(within(form as HTMLElement).getAllByRole("button").find((button) => button.getAttribute("type") === "submit")!);
    await waitFor(() => expect(client.order).toContain("reopen_steps"));
    expect(client.calls.find((call) => call.command === "reopen_steps")!.request).toMatchObject({
      project: "gamma",
      nodes: ["core/one"],
    });
  });

  it("shows the actions disabled, not hidden, while the state is stale", () => {
    const { container } = renderBrief(stalledSnapshot(), { canMutate: false });
    const row = container.querySelector<HTMLElement>('[data-stalled="core/one"]')!;
    for (const button of within(row).getByRole("group", { name: /^Actions for / }).querySelectorAll("button")) {
      expect(button).toBeDisabled();
    }
  });
});

describe("P2-5 · home is simply Now", () => {
  it("titles the page Now and keeps “since you looked” on the one section it is true of", () => {
    const snapshot = buildFixtureSnapshot();
    const { container } = renderBrief(snapshot);
    const title = screen.getByRole("heading", { level: 2, name: "Now" });
    expect(title.textContent).toBe("Now");
    expect(container.textContent).not.toMatch(/Since you last looked/);
    const done = container.querySelector('[data-dash="done"] .dash-h')!;
    expect(done.textContent).toMatch(/^Done since you looked/);
    if (snapshot.preferences.last_looked_at) expect(done.querySelector(".dash-hint")?.textContent).toMatch(/^you last looked .+ ago$/);
    for (const id of ["needs", "moving", "stalled", "next"]) {
      expect(container.querySelector(`[data-dash="${id}"] .dash-h`)?.textContent ?? "").not.toMatch(/looked/);
    }
  });

  it("names home the same in the sidebar, the breadcrumb and the page, as on iPhone", () => {
    expect(translator("en")("side.overview")).toBe("Now");
    for (const language of LANGUAGES) {
      expect(translator(language)("side.overview")).toBe(translator(language)("dash.title"));
    }
    expect(translator("zh-Hans")("dash.title")).toBe("待办");
    expect(translator("zh-Hant")("dash.title")).toBe("待辦");
  });
});

describe("P2-8 · the decision button names its action", () => {
  it("prefixes the chosen option with a verb in each language", () => {
    expect(useLabel("Harness adapters")).toBe("Use Harness adapters");
    inLanguage("zh-Hans", () => expect(useLabel("Harness adapters")).toBe("选择 Harness adapters"));
    inLanguage("zh-Hant", () => expect(useLabel("Harness adapters")).toBe("選擇 Harness adapters"));
  });

  it("never doubles a verb the option already opens with", () => {
    expect(useLabel("Use harness adapters")).toBe("Use harness adapters");
    expect(useLabel("  use the inbox ")).toBe("use the inbox");
    expect(useLabel("Useful defaults")).toBe("Use Useful defaults");
    inLanguage("zh-Hans", () => expect(useLabel("选择收件箱")).toBe("选择收件箱"));
  });

  it("stops pinning the answer bar in a short window, so it never sits on the second option", () => {
    const css = source("styles/calm.css");
    const block = css.slice(css.indexOf("@media (max-height: 640px)"));
    expect(block).toMatch(/\.dc-acts \{[^}]*position: static;/);
    expect(block).toMatch(/\.dl-rail-foot \{[^}]*position: static;/);
    expect(600).toBeLessThanOrEqual(640);
  });
});

describe("P0-4 · the Rescue view says what Agendar really does", () => {
  it("no longer claims Agendar never starts a session, in any language", () => {
    expect(translator("en")("rs.lede")).not.toMatch(/never starts/i);
    expect(translator("en")("rs.lede")).toMatch(/only when you have turned on Wake/);
    expect(translator("zh-Hans")("rs.lede")).not.toMatch(/从不启动/);
    expect(translator("zh-Hans")("rs.lede")).toMatch(/开启唤起（Wake）后/);
    expect(translator("zh-Hant")("rs.lede")).not.toMatch(/從不啟動/);
    expect(translator("zh-Hant")("rs.lede")).toMatch(/開啟喚起（Wake）後/);
  });
});

describe("P2-11 · localization", () => {
  it("never says “预计” twice on the Now timeline label", () => {
    for (const key of ["now.win.agent", "now.win.agent_by", "now.win.likely", "now.win.likely_by"] as const) {
      for (const [language, word] of [["zh-Hans", "预计"], ["zh-Hant", "預計"]] as const) {
        const text = translator(language)(key, { a: "10:00", b: "11:00", t: "11:00" });
        expect(text.split(word).length - 1).toBe(1);
      }
    }
    expect(translator("zh-Hans")("now.win.agent_by", { t: "11:00" })).toBe("Agent 预计 11:00 前");
    expect(translator("en")("now.win.agent_by", { t: "11:00" })).toBe("agent expects by ~11:00");
    const card = source("components/NowCards.tsx");
    expect(card).not.toMatch(/now\.agent_expects|now\.likely"/);
    expect(card).toMatch(/now\.win\.agent_by/);
  });

  it("keeps no hard-coded English in the shell, the app frame or the tray", () => {
    const shell = source("components/Shell.tsx");
    expect(shell).not.toMatch(/Showing the last state|>\s*Refresh\s*<|Fixture data|Needs you </);
    const app = source("App.tsx");
    expect(app).not.toMatch(/is not available\.<|was not found\.<|Loading…/);
    expect(source("components/TrayPopover.tsx")).not.toMatch(/Loading…/);
    for (const key of ["shell.stale", "shell.stale_error", "shell.refresh", "shell.fixture", "app.project_unavailable", "app.project_not_found", "shell.loading"] as const) {
      expect(translator("zh-Hans")(key, { error: "x", project: "p" })).not.toBe(translator("en")(key, { error: "x", project: "p" }));
      expect(translator("zh-Hant")(key, { error: "x", project: "p" })).not.toBe(translator("en")(key, { error: "x", project: "p" }));
    }
  });

  it("shows the stale banner in the chosen language", () => {
    inLanguage("zh-Hans", () => {
      render(
        <Shell
          snapshot={makeSnapshot()}
          phase="stale"
          error={null}
          filter=""
          selection={null}
          quietOpen={false}
          devFixture
          motion={false}
          pulses={new Set()}
          searchRef={createRef<HTMLInputElement>()}
          onFilter={vi.fn()}
          onSelect={vi.fn()}
          onToggleQuiet={vi.fn()}
          onRefresh={vi.fn()}
        >
          <p>content</p>
        </Shell>,
      );
      expect(screen.getByRole("status")).toHaveTextContent("显示的是上一次的状态。刷新之前无法操作。");
      expect(screen.getByRole("button", { name: "刷新" })).toBeInTheDocument();
      expect(screen.getByTestId("fixture-banner")).toHaveTextContent("示例数据，仅供开发使用。");
    });
  });

  it("calls a quiet project quiet in Chinese, never “pausing”, and keeps it apart from “paused”", () => {
    const hans = translator("zh-Hans");
    const hant = translator("zh-Hant");
    expect(hans("variance.quiet")).toBe("安静");
    expect(hant("variance.quiet")).toBe("安靜");
    for (const key of ["variance.quiet", "side.quiet_more", "side.quiet_hide"] as const) {
      expect(hans(key, { n: 4 })).not.toMatch(/暂停/);
      expect(hant(key, { n: 4 })).not.toMatch(/暫停/);
    }
    expect(hans("dash.agent.paused")).toBe("已暂停");
    expect(hans("tray.quiet_projects.other", { n: 4 })).toContain("安静");
    expect(hans("side.quiet_more", { n: 4 })).toContain("安静");
  });

  it("writes Seen as 已看到, as on iPhone", () => {
    for (const language of ["zh-Hans", "zh-Hant"] as const) {
      const t = translator(language);
      expect(t("dl.prov.seen")).toBe("已看到");
      expect(t("ck.seen", { r: "x" })).toContain("已看到");
      expect(t("facts.seen")).toContain("已看到");
      expect(t("dl.status.accepted_seen")).toContain("已看到");
    }
    expect(JSON.stringify(MESSAGES["zh-Hans"])).not.toContain("已查看");
    expect(JSON.stringify(MESSAGES["zh-Hant"])).not.toContain("已查看");
  });

  it("leaves agent untranslated in Traditional Chinese, with a space on each side of the Latin word", () => {
    const table = MESSAGES["zh-Hant"];
    for (const [key, value] of Object.entries(table)) {
      expect(value, key).not.toMatch(/AI\s*代理/);
      expect(value, key).not.toMatch(/[㐀-鿿]agent|agent[㐀-鿿]/i);
    }
    expect(table["agents.working.other"]).toBe("{n} 個 agent 運作中");
    expect(table["tab.agents"]).toBe("Agent");
    expect(table["agents.none"]).toBe("沒有已連結的 agent");
  });

  it("has dropped the dead brief.* strings and kept the ones the core still sends", () => {
    const keys = Object.keys(MESSAGES.en);
    for (const dead of [
      "brief.delivered", "brief.coming_up", "brief.needs_you", "brief.if_you_wait", "brief.by_default", "brief.at_risk",
      "brief.empty.delivered", "brief.empty.coming_up", "brief.empty.needs_you", "brief.empty.if_you_wait",
      "brief.empty.by_default", "brief.empty.at_risk", "brief.all_clear", "brief.working.one", "brief.working.other",
      "brief.no_agents", "brief.all_empty", "brief.since",
    ]) {
      expect(keys, dead).not.toContain(dead);
    }
    for (const live of ["brief.accepted", "brief.late", "brief.then_goes", "brief.over_budget", "brief.wait_on_answer.one"]) {
      expect(keys, live).toContain(live);
    }
  });

  it("keeps the three tables on exactly the same keys", () => {
    const en = Object.keys(MESSAGES.en).sort();
    expect(Object.keys(MESSAGES["zh-Hans"]).sort()).toEqual(en);
    expect(Object.keys(MESSAGES["zh-Hant"]).sort()).toEqual(en);
  });
});

describe("P2-4 · colour means one thing", () => {
  const read = (name: string) => source(`styles/${name}`);
  const rule = (css: string, selector: string) =>
    css.match(new RegExp(`(?:^|\\n)${selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} \\{([^}]*)\\}`))?.[1] ?? "";

  it("draws counts of things waiting on you in amber, never red", () => {
    const tray = read("tray-redesign.css");
    for (const selector of [".pop-pill.need", ".tray-need-pill"]) {
      expect(rule(tray, selector)).toMatch(/background: [^;]*var\(--amber\)/);
      expect(rule(tray, selector)).not.toMatch(/#e5484d|--red/);
    }
    expect(rule(tray, ".pop-pill.need")).toContain("background: var(--amber);");
    expect(rule(tray, ".tray-need-pill")).toContain("color: var(--amber-ink);");
    expect(rule(tray, ".pop-h .n.on")).not.toMatch(/background/);
  });

  it("keeps routine counts and lateness neutral: stale, unverified, late", () => {
    const ux = read("ux-status.css");
    const calm = read("calm.css");
    const tray = read("tray-redesign.css");
    for (const body of [rule(ux, ".prow2 .pstale"), rule(ux, ".prow2 .punv"), rule(tray, ".tray-stale"), rule(tray, ".tray-eta.late"), rule(calm, ".dash-chip.late")]) {
      expect(body).not.toBe("");
      expect(body).not.toMatch(/--red|--amber/);
    }
  });

  it("keeps red for a stopped agent", () => {
    expect(rule(read("calm.css"), ".dash-warn.stop")).toContain("color: var(--red);");
    expect(rule(read("calm.css"), ".dash-warn")).not.toMatch(/--red|--amber/);
  });

  it("draws a stalled row's reason in readable text, not the faintest", () => {
    const calm = read("calm.css");
    expect(calm).toMatch(/\.dash-li\.stalled \.dash-meta,\s*\.dash-li\.abandoned \.dash-meta \{\s*color: var\(--fg2\);/);
    expect(calm).toMatch(/\.row \.why,\s*\.wrow \.s \{\s*color: var\(--fg2\);/);
  });

  it("makes the Update tag quiet: outlined and neutral, no saturated blue", () => {
    const layout = read("layout.css");
    const pill = rule(layout, ".foot-pill");
    expect(pill).toContain("background: transparent;");
    expect(pill).toContain("color: var(--fg2);");
    expect(layout.slice(layout.indexOf("\n.foot-pill {"), layout.indexOf(".foot-spin {"))).not.toMatch(/--blue/);
  });
});
