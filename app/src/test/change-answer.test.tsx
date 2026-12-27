import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import type {
  DecisionCard,
  DecisionState,
  PrepareAnswerRequest,
  ProjectState,
  Receipt,
} from "../api/types";
import { ClientContext, SnapshotStore } from "../api/store";
import { App } from "../App";
import { Project } from "../views/Project";
import { FakeClient, easyCard, makeDecision, makeProject, makeSnapshot, projectProps, ulid } from "./fixtures";

const ASK = ulid(180);
const RECEIPT = ulid(181);

const CARD: DecisionCard = easyCard({
  question: "Keep WebM as the capture format?",
  options: [
    { id: "webm", label: "Keep WebM", consequence: "Nothing to redo", reversibility: "easy", external: false },
    { id: "mp4", label: "Switch to MP4", consequence: "The encoder is rewritten", reversibility: "easy", external: false },
  ],
  recommended: { option: "webm", confidence: "high", because: "It plays in Safari." },
});

function answeredProject(overrides: Partial<DecisionState>, source: Receipt["source"] = "human"): ProjectState {
  const base = makeProject("alpha");
  const receipt: Receipt = {
    id: RECEIPT,
    ask: ASK,
    node: "core/one",
    source,
    chose: CARD.options[0]!,
    ruled_out: [CARD.options[1]!],
    done_when: CARD.done_when,
    created_at: "2026-02-10T13:00:00.000Z",
  };
  return {
    ...base,
    decisions: {
      [ASK]: makeDecision(ASK, CARD, {
        lifecycle: "answered",
        effective_receipt: RECEIPT,
        answer_history: [RECEIPT],
        guard: "choose",
        change: { acked: false },
        ...overrides,
      }),
    },
    receipts: { [RECEIPT]: receipt },
    needs_you: [],
  };
}

function clientFor(project: ProjectState): FakeClient {
  const snapshot = makeSnapshot();
  snapshot.state.projects[project.summary.slug] = project;
  return new FakeClient(snapshot);
}

async function renderProject(project: ProjectState, client = clientFor(project)) {
  render(
    <ClientContext.Provider value={client}>
      <Project {...projectProps(project, client)} />
    </ClientContext.Provider>,
  );
  await userEvent.click(screen.getByRole("button", { name: /^Decisions 1/ }));
  return client;
}

function calls(client: FakeClient, command: string): unknown[] {
  return client.calls.filter((call) => call.command === command).map((call) => call.request);
}

describe("change answer (main window)", () => {
  it("changes an answer the agent has not acknowledged with one deliberate pick", async () => {
    const client = await renderProject(answeredProject({}));
    await userEvent.click(
      screen.getByRole("button", { name: "Change the answer to Keep WebM as the capture format?" }),
    );
    const panel = screen.getByRole("group", { name: "Change the answer to Keep WebM as the capture format?" });
    const current = within(panel).getByRole("radio", { name: /Keep WebM/ });
    expect(current).toBeChecked();
    expect(current).toBeDisabled();
    expect(within(panel).getByText("Current")).toBeInTheDocument();
    expect(within(panel).getByText(/has not picked up your answer yet/)).toBeInTheDocument();
    expect(within(panel).getByRole("button", { name: "Pick a different option" })).toBeDisabled();

    await userEvent.click(within(panel).getByRole("radio", { name: /Switch to MP4/ }));
    await userEvent.click(within(panel).getByRole("button", { name: "Change to Switch to MP4" }));
    await waitFor(() => expect(calls(client, "answer_decision")).toHaveLength(1));
    const prepared = calls(client, "prepare_answer")[0] as PrepareAnswerRequest;
    expect(prepared.option_id).toBe("mp4");
    expect(prepared.expected_receipt).toBe(RECEIPT);
  });

  it("asks for the echoed confirmation and says the agent will switch once it started", async () => {
    const project = answeredProject({ lifecycle: "acked", guard: "confirm", change: { acked: true } });
    const client = clientFor(project);
    client.guardOverride = "confirm";
    await renderProject(project, client);
    await userEvent.click(screen.getByRole("button", { name: /^Change the answer to/ }));
    const panel = screen.getByRole("group", { name: /^Change the answer to/ });
    await userEvent.click(within(panel).getByRole("radio", { name: /Switch to MP4/ }));
    expect(
      within(panel).getByText(
        "The agent already started on Keep WebM. Changing it makes the agent stop and switch to Switch to MP4.",
      ),
    ).toBeInTheDocument();
    await userEvent.click(within(panel).getByRole("button", { name: "Change to Switch to MP4" }));
    const confirm = await within(panel).findByRole("button", { name: "Confirm: switch to Switch to MP4" });
    expect(calls(client, "prepare_answer")).toHaveLength(1);
    expect(calls(client, "answer_decision")).toHaveLength(0);
    await userEvent.click(confirm);
    await waitFor(() => expect(calls(client, "answer_decision")).toHaveLength(1));
  });

  it("offers no change when the host says the answer cannot be changed", async () => {
    for (const project of [
      answeredProject({ lifecycle: "defaulted", change: null }, "assumed"),
      answeredProject({ lifecycle: "withdrawn", change: null }),
      answeredProject({ lifecycle: "acked", change: null }, "auto"),
    ]) {
      const view = render(
        <ClientContext.Provider value={new FakeClient()}>
          <Project {...projectProps(project, new FakeClient())} />
        </ClientContext.Provider>,
      );
      await userEvent.click(screen.getByRole("button", { name: /^Decisions 1/ }));
      expect(screen.queryByRole("button", { name: /^Change the answer to/ })).toBeNull();
      view.unmount();
    }
  });

  it("never offers a change in the popover", async () => {
    const snapshot = makeSnapshot();
    const slug = Object.keys(snapshot.state.projects)[0]!;
    const answered = answeredProject({});
    snapshot.state.projects[slug] = {
      ...snapshot.state.projects[slug]!,
      decisions: { ...snapshot.state.projects[slug]!.decisions, ...answered.decisions },
      receipts: { ...snapshot.state.projects[slug]!.receipts, ...answered.receipts },
    };
    const client = new FakeClient(snapshot);
    render(<App client={client} store={new SnapshotStore(client)} surface="popover" />);
    await screen.findByText("Approve recommended");
    expect(screen.queryByText("Change answer")).toBeNull();
    expect(screen.queryByRole("button", { name: /^Change the answer to/ })).toBeNull();
  });
});
