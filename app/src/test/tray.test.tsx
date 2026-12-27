import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client";
import { ClientContext } from "../api/store";
import { TrayPopover } from "../components/TrayPopover";
import { translator } from "../i18n";
import type { AnswerDecisionData, NeedsYouItem } from "../api/types";
import { ASK_ONE, ASK_TWO, costlyCard, easyCard, FakeClient, makeSnapshot } from "./fixtures";

function Harness({
  client,
  snapshot,
  canMutate = true,
  onAnswered = vi.fn(),
  onOpen = vi.fn(),
  onRefresh = vi.fn(),
}: {
  client: FakeClient;
  snapshot: ReturnType<typeof makeSnapshot>;
  canMutate?: boolean;
  onAnswered?: (data: AnswerDecisionData) => void;
  onOpen?: (need: NeedsYouItem | null) => void;
  onRefresh?: () => void;
}) {
  return (
    <ClientContext.Provider value={client}>
      <TrayPopover
        snapshot={snapshot}
        canMutate={canMutate}
        onOpen={onOpen}
        onAnswered={onAnswered}
        onRefresh={onRefresh}
      />
    </ClientContext.Provider>
  );
}

describe("tray popover", () => {
  it("expands only the highest-ranked easy recommendation and folds the rest into one line", () => {
    const client = new FakeClient();
    const snapshot = makeSnapshot();
    const { container } = render(<Harness client={client} snapshot={snapshot} />);
    expect(container.querySelector(".pop-badge")).toBeNull();
    expect(container.querySelector(".pop-h .n.on")?.textContent).toBe("3");
    expect(screen.getByText("How should answers reach idle agents?")).toBeInTheDocument();
    expect(screen.getByText("Approve recommended")).toBeInTheDocument();
    expect(screen.getAllByText("Approve recommended")).toHaveLength(1);
    expect(screen.getByTestId("tray-more-needs")).toHaveTextContent("2 more need you");
    expect(screen.queryByText("How long should pane history be kept?")).toBeNull();
    expect(screen.queryByText("Agent stopped mid-task")).toBeNull();
    expect(container.querySelectorAll(".pop-row")).toHaveLength(0);
  });

  it("fits the top need, one line of counts and Open Agendar: the project lists stay folded while something waits", () => {
    const client = new FakeClient();
    const snapshot = makeSnapshot();
    const { container } = render(<Harness client={client} snapshot={snapshot} />);
    const body = container.querySelector(".pop-body")!;
    expect([...body.children].map((child) => child.getAttribute("data-testid") ?? child.getAttribute("aria-label"))).toEqual([
      "Needs you",
      "tray-summary",
    ]);
    expect(container.querySelectorAll(".tray-card, .tray-quiet-row")).toHaveLength(0);
    const toggle = screen.getByRole("button", { name: "Show projects" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.getByRole("button", { name: "Open Agendar" })).toBeInTheDocument();
    fireEvent.click(toggle);
    expect(screen.getByRole("button", { name: "Hide projects" })).toHaveAttribute("aria-expanded", "true");
    expect(container.querySelectorAll(".tray-card, .tray-quiet-row").length).toBeGreaterThan(0);
  });

  it("renders the top card with ProjectAvatar, semantic option icon, option-count link, and clickable question", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    const snapshot = makeSnapshot();
    const onOpen = vi.fn();
    const { container } = render(<Harness client={client} snapshot={snapshot} onOpen={onOpen} />);
    const ask = container.querySelector<HTMLElement>(".pop-ask")!;
    expect(ask).not.toBeNull();

    const meta = ask.querySelector<HTMLElement>(".pop-meta")!;
    const lead = meta.querySelector<HTMLElement>(".pop-meta-lead")!;
    expect(lead).not.toBeNull();
    expect(lead.querySelector(".av.sm")).not.toBeNull();
    expect(lead.querySelector(".pop-meta-title")).not.toBeNull();
    expect(lead.querySelector(".pop-meta-age")).not.toBeNull();
    expect(meta.querySelector("svg.lucide-git-branch")).toBeNull();
    expect(ask.querySelector("button button")).toBeNull();

    const rec = ask.querySelector<HTMLElement>(".pop-rec")!;
    expect(rec.tagName).toBe("BUTTON");
    expect(rec.querySelector(":scope > svg.lucide-link")).not.toBeNull();
    expect(within(rec).getByText("Easy undo")).toBeInTheDocument();
    expect(rec.querySelector(".pop-rec-foot svg.lucide-undo-2")).not.toBeNull();
    expect(within(rec).getByText("Recommended")).toBeInTheDocument();
    expect(rec.querySelector(".pop-rec-foot svg.lucide-star")).not.toBeNull();
    expect(within(rec).getByText("Use harness adapters")).toBeInTheDocument();
    expect(within(rec).getByText("Hooks hold the session")).toBeInTheDocument();

    await user.click(within(ask).getByRole("button", { name: "How should answers reach idle agents?" }));
    expect(onOpen).toHaveBeenCalledWith(snapshot.needs[0]);

    onOpen.mockClear();
    await user.click(rec);
    expect(onOpen).toHaveBeenCalledWith(snapshot.needs[0]);

    onOpen.mockClear();
    await user.click(within(ask).getByRole("button", { name: "3 options" }));
    expect(onOpen).toHaveBeenCalledWith(snapshot.needs[0]);
  });

  it("falls back to arrow-right when the top option has an unknown icon and translates tray.options", () => {
    const client = new FakeClient();
    const card = easyCard();
    card.options[0] = { ...card.options[0]!, icon: "not-a-real-icon" };
    const snapshot = makeSnapshot({ firstCard: card });
    const { container } = render(<Harness client={client} snapshot={snapshot} />);
    expect(container.querySelector(".pop-rec > svg.lucide-arrow-right")).not.toBeNull();
    expect(translator("en")("tray.options", { n: 3 })).toBe("3 options");
    expect(translator("zh-Hans")("tray.options", { n: 3 })).toBe("全部 3 个选项");
    expect(translator("zh-Hant")("tray.options", { n: 3 })).toBe("全部 3 個選項");
  });

  it("uses compact Not now snooze in the top decision card and keeps long project titles & consequences clean", async () => {
    const { App } = await import("../App");
    const { SnapshotStore } = await import("../api/store");
    const user = userEvent.setup();
    const longTitle = "Very Long Multi Word Project Title That Should Truncate With Ellipsis";
    const longWhy =
      "This consequence description is intentionally very long so it exercises the two-line clamp inside the compact recommended option well without hiding other needs.";
    const card = easyCard();
    card.options[0] = { ...card.options[0]!, consequence: longWhy };
    const snapshot = makeSnapshot({ firstCard: card });
    const top = snapshot.needs[0]!;
    snapshot.state.projects[top.project]!.summary.title = longTitle;

    const client = new FakeClient(snapshot);
    const { container } = render(<App client={client} store={new SnapshotStore(client)} surface="popover" />);
    const ask = await waitFor(() => {
      const found = container.querySelector<HTMLElement>(".pop-ask");
      expect(found).not.toBeNull();
      return found!;
    });

    const titleEl = ask.querySelector<HTMLElement>(".pop-meta-title")!;
    expect(titleEl.textContent).toBe(longTitle);
    expect(titleEl.getAttribute("title")).toBe(longTitle);
    expect(ask.querySelector(".pop-rec-why")?.textContent).toBe(longWhy);

    const snoozeBtn = within(ask).getByRole("button", { name: "Not now" });
    expect(snoozeBtn.classList.contains("icon-only")).toBe(true);
    await user.click(snoozeBtn);
    const group = within(ask.querySelector(".pop-meta") as HTMLElement).getByRole("group", { name: "Not now" });
    expect(within(group).getByRole("button", { name: "1 hour" })).toBeInTheDocument();
  });

  it("puts the questions above the projects at work, in local time", () => {
    const client = new FakeClient();
    const snapshot = makeSnapshot();
    const { container } = render(<Harness client={client} snapshot={snapshot} />);
    const summary = screen.getByTestId("tray-summary");
    const needs = container.querySelector('[aria-label="Needs you"]')!;
    expect(needs.compareDocumentPosition(summary) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show projects" }));
    const projects = container.querySelector("#tray-projects")!;
    expect(projects.querySelectorAll(".tray-card, .tray-quiet-row").length).toBeGreaterThan(0);
    expect(summary.compareDocumentPosition(projects) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(container.querySelector(".pop-status .pop-pill.need")?.textContent).toBe("3 waiting");
    expect(container.querySelector(".pop-status")?.getAttribute("title")).toMatch(/working|idle|No agents connected/);
    expect(container.textContent).not.toMatch(/nothing needs you/i);
    expect(container.querySelector(".pop-foot")?.textContent).toMatch(/Updated \d\d:\d\d/);
    expect(container.textContent).not.toMatch(/\d\dZ\b/);
  });

  it("lists a project as in progress only while an agent is on a step", () => {
    const client = new FakeClient();
    const snapshot = makeSnapshot();
    snapshot.needs = [];
    for (const project of Object.values(snapshot.state.projects)) {
      project.summary.needs_count = 0;
      project.summary.active_agents = 0;
      for (const feature of Object.values(project.features)) {
        feature.progress = feature.progress === "doing" ? "planned" : feature.progress;
      }
    }
    const alpha = snapshot.state.projects.alpha!;
    alpha.summary.active_agents = 1;
    const { container, rerender } = render(<Harness client={client} snapshot={snapshot} />);
    expect(container.querySelector(".pop-status")?.textContent).toMatch(/^1 agent idle/);
    expect(container.querySelectorAll(".tray-card")).toHaveLength(0);
    expect(screen.getByTestId("tray-summary")).toHaveTextContent("Nothing moving");
    const alphaRow = within(screen.getByTestId("tray-still")).getByRole("button", { name: "Open alpha" });
    expect(alphaRow.querySelector(".tray-quiet-line")?.textContent).toMatch(/^Idle · \d+ steps? open$/);

    const step = Object.values(alpha.features)[0]!;
    step.progress = "doing";
    step.liveness = "live";
    step.session = "01J00000000000000000000101";
    const next = structuredClone(snapshot);
    rerender(<Harness client={client} snapshot={next} />);
    expect(container.querySelector(".pop-status")?.getAttribute("title")).toMatch(/^1 agent working/);
    expect(container.querySelector(".pop-status")?.textContent).toBe("1 agent working");
    expect(screen.getByTestId("tray-summary")).toHaveTextContent("1 step moving");
    expect(container.querySelectorAll(".tray-card")).toHaveLength(1);
    expect(container.querySelector(".tray-card-step-t")?.textContent).toContain(step.title);
  });

  it("never promotes a costly decision into one-key approve", () => {
    const client = new FakeClient();
    const snapshot = makeSnapshot({ firstCard: costlyCard() });
    render(<Harness client={client} snapshot={snapshot} />);
    expect(screen.queryByText("Approve recommended")).toBeNull();
    expect(screen.getByText(/No one-key approval here/)).toBeInTheDocument();
    expect(screen.getByText("How should answers reach idle agents?")).toBeInTheDocument();
    expect(screen.queryByText("How long should pane history be kept?")).toBeNull();
    expect(screen.getByTestId("tray-more-needs")).toHaveTextContent("2 more need you");
  });

  it("offers one-key approve only where the host guard is easy, never a click the host refuses", async () => {
    const user = userEvent.setup();
    const snapshot = makeSnapshot({ firstCard: easyCard(), secondCard: easyCard({ question: "How long should pane history be kept?" }) });
    const project = Object.values(snapshot.state.projects).find((item) => item.decisions[ASK_ONE])!;
    project.decisions[ASK_ONE] = { ...project.decisions[ASK_ONE]!, guard: "confirm", risk: "irreversible" };
    const client = new FakeClient(snapshot);
    const { container } = render(<Harness client={client} snapshot={snapshot} />);
    expect(screen.getAllByText("Approve recommended")).toHaveLength(1);
    const approve = screen.getByText("Approve recommended");
    expect(approve.closest(".pop-ask") ?? container).toHaveTextContent("How long should pane history be kept?");
    await user.click(approve);
    await waitFor(() => expect(client.order).toEqual(["prepare_answer", "answer_decision"]));
    const prepared = client.calls.find((call) => call.command === "prepare_answer")?.request as { ask_id: string };
    expect(prepared.ask_id).toBe(ASK_TWO);
  });

  it("approves through the same prepare and answer guard and keeps the popover open", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    const snapshot = makeSnapshot();
    const onAnswered = vi.fn();
    render(<Harness client={client} snapshot={snapshot} onAnswered={onAnswered} />);
    await user.click(screen.getByText("Approve recommended"));
    await waitFor(() => expect(onAnswered).toHaveBeenCalledTimes(1));
    expect(client.order).toEqual(["prepare_answer", "answer_decision"]);
    const answer = client.calls.find((call) => call.command === "answer_decision")?.request as {
      echo_label: string;
    };
    expect(answer.echo_label).toBe("Use harness adapters");
  });

  it("moves the next easy question up after an approve, before the snapshot refreshes", async () => {
    const user = userEvent.setup();
    const snapshot = makeSnapshot({ secondCard: easyCard({ question: "How long should pane history be kept?" }) });
    const client = new FakeClient(snapshot);
    const onAnswered = vi.fn();
    render(<Harness client={client} snapshot={snapshot} onAnswered={onAnswered} />);
    expect(screen.getByText("How should answers reach idle agents?")).toBeInTheDocument();
    await user.click(screen.getByText("Approve recommended"));
    await waitFor(() => expect(onAnswered).toHaveBeenCalledTimes(1));
    expect(screen.queryByText("How should answers reach idle agents?")).toBeNull();
    expect(screen.getByText("How long should pane history be kept?").closest(".pop-ask")).not.toBeNull();
    await user.click(screen.getByText("Approve recommended"));
    await waitFor(() => expect(onAnswered).toHaveBeenCalledTimes(2));
    expect(client.order).toEqual(["prepare_answer", "answer_decision", "prepare_answer", "answer_decision"]);
  });

  it("refuses a one-key approval when the backend escalates the guard", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    client.guardOverride = "choose";
    const onAnswered = vi.fn();
    render(<Harness client={client} snapshot={makeSnapshot()} onAnswered={onAnswered} />);
    await user.click(screen.getByText("Approve recommended"));
    expect(await screen.findByRole("alert")).toHaveTextContent("no longer a one-key approval");
    expect(onAnswered).not.toHaveBeenCalled();
    expect(client.order).not.toContain("answer_decision");
  });

  it("sends a costly approval to the main window with an amber warning, on that exact question", async () => {
    const { App } = await import("../App");
    const { SnapshotStore } = await import("../api/store");
    const user = userEvent.setup();
    const snapshot = makeSnapshot();
    const client = new FakeClient(snapshot);
    client.guardOverride = "confirm";
    render(<App client={client} store={new SnapshotStore(client)} surface="popover" />);
    await user.click(await screen.findByText("Approve recommended"));
    const toast = await waitFor(() => {
      const found = document.querySelector<HTMLElement>(".toast.warn");
      expect(found).not.toBeNull();
      return found!;
    });
    expect(toast.textContent).toContain("can't be undone without rework");
    expect(client.order).not.toContain("answer_decision");
    await user.click(screen.getByRole("button", { name: "Open to confirm" }));
    const top = snapshot.needs[0]!;
    expect(client.calls.find((call) => call.command === "show_main")?.request).toEqual({
      project: top.project,
      item_id: top.id,
    });
  });

  it("opens the main window on the row that was clicked", async () => {
    const { App } = await import("../App");
    const { SnapshotStore } = await import("../api/store");
    const user = userEvent.setup();
    const snapshot = makeSnapshot({ firstCard: costlyCard() });
    const client = new FakeClient(snapshot);
    render(<App client={client} store={new SnapshotStore(client)} surface="popover" />);
    const row = await screen.findByRole("button", { name: /How should answers reach idle agents\?/ });
    await user.click(row);
    expect(client.calls.find((call) => call.command === "show_main")?.request).toMatchObject({
      item_id: snapshot.needs[0]!.id,
    });
    await user.click(screen.getByTestId("tray-more-needs"));
    expect(client.calls.filter((call) => call.command === "show_main")).toHaveLength(2);
    expect(client.calls.filter((call) => call.command === "show_main")[1]?.request).not.toHaveProperty("item_id");
  });

  it("disables approval while the state is stale", () => {
    const client = new FakeClient();
    render(<Harness client={client} snapshot={makeSnapshot()} canMutate={false} />);
    expect(screen.getByText("Approve recommended").closest("button")?.disabled).toBe(true);
  });

  it("suppresses snoozed items and lets Escape hide the popover", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    const snapshot = makeSnapshot();
    snapshot.needs.find((need) => need.id === "need-one")!.snoozed_until = "2026-02-10T16:00:00.000Z";
    render(<Harness client={client} snapshot={snapshot} />);
    expect(screen.queryByText("How should answers reach idle agents?")).toBeNull();
    await user.keyboard("{Escape}");
    expect(client.order).toContain("hide_popover");
  });

  it("uses plain Enter only for the eligible easy recommendation", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    const snapshot = makeSnapshot();
    const onAnswered = vi.fn();
    render(<Harness client={client} snapshot={snapshot} onAnswered={onAnswered} />);
    await user.keyboard("{Enter}");
    await waitFor(() => expect(onAnswered).toHaveBeenCalledTimes(1));
    expect(client.order).toContain("answer_decision");
  });

  it("retries the identical request after an uncertain answer outcome", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    client.answerError = new ApiError({
      code: "E_IO",
      message: "The commit may not have been recorded.",
      hint: "Retry the same answer.",
      retryable: true,
    });
    const onAnswered = vi.fn();
    render(<Harness client={client} snapshot={makeSnapshot()} onAnswered={onAnswered} />);
    await user.click(screen.getByText("Approve recommended"));
    expect(await screen.findByRole("alert")).toHaveTextContent("may not have been recorded");
    const answers = () =>
      client.calls.filter((call) => call.command === "answer_decision").map((call) => call.request);
    expect(answers()).toHaveLength(1);
    const first = answers()[0];

    client.answerError = null;
    await user.click(screen.getByText("Approve recommended"));
    await waitFor(() => expect(onAnswered).toHaveBeenCalledTimes(1));
    expect(answers()).toHaveLength(2);
    expect(answers()[1]).toEqual(first);
    expect(client.calls.filter((call) => call.command === "prepare_answer")).toHaveLength(1);
  });

  it("opens the main window from the footer", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    const onOpen = vi.fn();
    render(<Harness client={client} snapshot={makeSnapshot()} onOpen={onOpen} />);
    await user.click(screen.getByRole("button", { name: "Open Agendar" }));
    expect(onOpen).toHaveBeenCalledWith(null);
  });

  it("puts the Update pill in the footer's left slot and opens Settings › About", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    const snapshot = makeSnapshot();
    snapshot.update = {
      current: "0.1.0",
      channel: "release",
      latest: "0.2.0",
      available: true,
      url: "https://github.com/Maolon/agendar/releases/tag/v0.2.0",
      published_at: "2026-11-01T10:00:00Z",
      checked_at: "2026-11-09T11:00:00.000Z",
      enabled: true,
    };
    const { container } = render(<Harness client={client} snapshot={snapshot} />);
    const foot = container.querySelector(".pop-foot")!;
    expect(foot.textContent).not.toMatch(/Updated \d\d:\d\d/);
    await user.click(screen.getByRole("button", { name: "Update 0.2.0" }));
    await waitFor(() =>
      expect(client.calls.map((call) => call.command)).toEqual(
        expect.arrayContaining(["show_main", "hide_popover"]),
      ),
    );
    expect(client.calls.find((call) => call.command === "show_main")?.request).toEqual({ view: "about" });
  });

  it("keeps the Updated time for a local build or when nothing is newer", () => {
    const client = new FakeClient();
    for (const patch of [{ channel: "dev" as const }, { available: false }]) {
      const snapshot = makeSnapshot();
      snapshot.update = {
        current: "0.1.0",
        channel: "release",
        latest: "0.2.0",
        available: true,
        url: "https://github.com/Maolon/agendar/releases/tag/v0.2.0",
        published_at: "2026-11-01T10:00:00Z",
        checked_at: "2026-11-09T11:00:00.000Z",
        enabled: true,
        ...patch,
      };
      const { container, unmount } = render(<Harness client={client} snapshot={snapshot} />);
      expect(container.querySelector(".pop-update")).toBeNull();
      expect(container.querySelector(".pop-foot")?.textContent).toMatch(/Updated \d\d:\d\d/);
      unmount();
    }
  });
});
