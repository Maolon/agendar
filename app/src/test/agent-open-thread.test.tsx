import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { render, screen, within } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { MailAuthor, MailPostRequest, MailThreadState } from "../api/types";
import { settle } from "../dev/fixtureMail";
import { MESSAGES } from "../i18n/messages";
import { threadOriginator, threadTitle } from "../state/mailbox";
import { isTriageTag } from "../state/tags";
import type { InboxSelection } from "../state/ui";
import { MailboxView } from "../views/MailboxView";
import { FakeClient, makeSnapshot } from "./fixtures";

const mailboxCss = readFileSync(
  path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../styles/mailbox.css"),
  "utf8",
);

const CLAUDE: MailAuthor = { role: "agent", agent: { session: "01J00000000000000000000CLD", harness: "claude_code" } };
const CODEX: MailAuthor = { role: "agent", agent: { session: "01J00000000000000000000CDX", harness: "codex" } };

function post(client: FakeClient, request: MailPostRequest): string {
  const result = client.mailbox.post(client.snapshot.state.projects[request.project], request);
  if ("refused" in result) throw new Error(result.refused.message);
  return result.thread_id;
}

function seeded() {
  const client = new FakeClient(makeSnapshot());
  const plan = post(client, { project: "alpha", subject: "Plan: split the sync engine", body: "placeholder" });
  const human = post(client, { project: "alpha", subject: "Header color", body: "Make the header calmer" });
  const state = client.snapshot.state.projects.alpha!;
  const opened = state.mail![plan]!;
  opened.messages[0] = {
    ...opened.messages[0]!,
    author: CLAUDE,
    body: "",
    artifacts: [
      {
        kind: "report",
        title: "Sync plan",
        blob: { host: "h1", sha256: "a".repeat(64), ext: "md", bytes: 42 },
      },
    ],
  };
  opened.target_session = "01J00000000000000000000CLD";
  opened.tags = ["plan", "sync"];
  opened.tags_by = "agent";
  opened.tagged_at = opened.created_at;
  state.mail![human]!.messages.push({
    id: "01J00000000000000000000R01",
    author: CODEX,
    body: "Calmer now",
    created_at: "2026-02-10T14:59:00.000Z",
  });
  settle(state);
  return { client, plan, human };
}

function Harness({ client, initial, embedded = false }: { client: FakeClient; initial: InboxSelection; embedded?: boolean }) {
  const [selection, setSelection] = useState<InboxSelection>(initial);
  const [, setTick] = useState(0);
  return (
    <ClientContext.Provider value={client}>
      <MailboxView
        snapshot={client.snapshot}
        selection={selection}
        canMutate
        embedded={embedded}
        onNavigate={setSelection}
        onOpenProject={vi.fn()}
        onOpenStep={vi.fn()}
        onRefresh={() => setTick((tick) => tick + 1)}
      />
    </ClientContext.Provider>
  );
}

describe("agent-opened threads in state", () => {
  it("wait for the human, not for an agent", () => {
    const { client, plan } = seeded();
    const thread = client.snapshot.state.projects.alpha!.mail![plan]!;
    expect(thread.needs_agent_ack).toBe(false);
    expect(thread.needs_human_read).toBe(true);
  });

  it("name the harness that started them, and only them", () => {
    const { client, plan, human } = seeded();
    const mail = client.snapshot.state.projects.alpha!.mail!;
    expect(threadOriginator(mail[plan]!)).toBe("Claude Code");
    expect(threadOriginator(mail[human]!)).toBeUndefined();
    const empty = { ...mail[plan]!, messages: [] } as MailThreadState;
    expect(threadOriginator(empty)).toBeUndefined();
  });

  it("title a report-only opening by its subject", () => {
    const { client, plan } = seeded();
    expect(threadTitle(client.snapshot.state.projects.alpha!.mail![plan]!)).toBe("Plan: split the sync engine");
  });

  it("say who started them in every language", () => {
    expect(MESSAGES.en["mb.started_by"]).toBe("Started by {agent}");
    expect(MESSAGES["zh-Hans"]["mb.started_by"]).toContain("{agent}");
    expect(MESSAGES["zh-Hant"]["mb.started_by"]).toContain("{agent}");
    expect(MESSAGES["zh-Hans"]["mb.started_by"]).not.toBe(MESSAGES["zh-Hant"]["mb.started_by"]);
  });

  it("make plan a built-in triage tag", () => {
    expect(isTriageTag("plan")).toBe(true);
  });
});

describe("agent-opened threads on screen", () => {
  it("show a quiet originator chip, the subject and the report in the channel row", () => {
    const { client, plan, human } = seeded();
    const { container } = render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    const row = container.querySelector<HTMLElement>(`li[data-thread="${plan}"]`)!;
    const chip = within(row).getByLabelText("Started by Claude Code");
    expect(chip).toHaveClass("mb-origin");
    expect(chip).toHaveTextContent("Claude Code");
    expect(chip).toHaveAttribute("title", "Started by Claude Code");
    expect(row.querySelector(".sm-lead")).toHaveTextContent("Plan: split the sync engine");
    expect(row.querySelector(".sm-body")).toBeNull();
    expect(within(row).getByRole("button", { name: "Open report: Sync plan" })).toBeInTheDocument();
    expect(row.querySelector(".mb-pill.wait")).toBeNull();
    const pills = [...row.querySelectorAll<HTMLElement>(".mb-tag.topic")];
    expect(pills.map((pill) => pill.textContent)).toEqual(["plan", "sync"]);
    expect(pills[0]).toHaveAttribute("data-triage", "true");

    const humanRow = container.querySelector<HTMLElement>(`li[data-thread="${human}"]`)!;
    expect(humanRow.querySelector(".mb-origin")).toBeNull();
  });

  it("show the chip once on the All Threads card header", () => {
    const { client, plan, human } = seeded();
    const { container } = render(<Harness client={client} initial={{ kind: "inbox" }} />);
    const card = container.querySelector<HTMLElement>(`.tc[data-thread="${plan}"]`)!;
    expect(card).toHaveAttribute("data-unread", "true");
    const chips = card.querySelectorAll(".mb-origin");
    expect(chips).toHaveLength(1);
    expect(card.querySelector(".tc-h .mb-origin")).toHaveAccessibleName("Started by Claude Code");
    expect(card.querySelector(".sm-lead")).toHaveTextContent("Plan: split the sync engine");
    expect(container.querySelector(`.tc[data-thread="${human}"] .mb-origin`)).toBeNull();
  });

  it("show the chip in the thread pane header", () => {
    const { client, plan, human } = seeded();
    const { unmount } = render(<Harness client={client} initial={{ kind: "inbox", project: "alpha", threadId: plan }} embedded />);
    const pane = screen.getByRole("complementary", { name: "Thread" });
    const header = pane.querySelector<HTMLElement>(".td-h")!;
    expect(within(header).getByLabelText("Started by Claude Code")).toHaveTextContent("Claude Code");
    expect(pane.querySelector(".sm-lead")).toHaveTextContent("Plan: split the sync engine");
    unmount();

    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha", threadId: human }} embedded />);
    const other = screen.getByRole("complementary", { name: "Thread" });
    expect(other.querySelector(".mb-origin")).toBeNull();
  });

  it("draws the chip in neutral ink", () => {
    const start = mailboxCss.indexOf(".mb-origin {");
    expect(start).toBeGreaterThan(-1);
    const block = mailboxCss.slice(start, mailboxCss.indexOf("}", mailboxCss.indexOf(".mb-origin-dot {")) + 1);
    expect(block).not.toMatch(/amber|--accent|--red|--green/);
    expect(block).toMatch(/var\(--fg3\)/);
  });
});
