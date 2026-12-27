import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { createClient } from "../api/client";
import { ClientContext } from "../api/store";
import type {
  HandoffStatus,
  MailAuthor,
  MailPostData,
  MailPostRequest,
  MailThreadState,
  ProjectState,
} from "../api/types";
import { NowCards } from "../components/NowCards";
import { ThreadDrawer } from "../components/ThreadDrawer";
import { createFixtureTransport } from "../dev/fixtureTransport";
import { MESSAGES } from "../i18n/messages";
import type { AppDeepLink } from "../state/deepLinks";
import {
  foldTimeline,
  handoffButtons,
  matchThreadChoices,
  threadChoices,
  threadLinkUrl,
  threadTimeline,
} from "../state/threadLinks";
import type { InboxSelection } from "../state/ui";
import { MailboxView } from "../views/MailboxView";
import { FakeClient, makeSnapshot } from "./fixtures";

const CLAUDE: MailAuthor = { role: "agent", agent: { session: "01J00000000000000000000CLD", harness: "claude_code" } };

function post(client: FakeClient, request: MailPostRequest): MailPostData {
  const projects = client.snapshot.state.projects;
  const result = client.mailbox.post(projects[request.project], request, projects);
  if ("refused" in result) throw new Error(result.refused.message);
  return result;
}

function seed(client: FakeClient) {
  const login = post(client, { project: "alpha", subject: "Fix login", body: "Login fails on Safari" }).thread_id;
  const contract = post(client, { project: "beta", subject: "API contract", body: "Agree the v2 contract" }).thread_id;
  const notes = post(client, { project: "gamma", subject: "Old notes", body: "Archive the notes" }).thread_id;
  const gamma = client.snapshot.state.projects.gamma!;
  gamma.mail![notes]!.status = "resolved";
  return { login, contract, notes };
}

function setHandoff(client: FakeClient, id: string, status: HandoffStatus) {
  client.mailbox.links.records.set(id, { status, updated_at: "2026-02-10T15:00:00.000Z" });
  client.mailbox.links.link(client.snapshot.state.projects);
}

function lastCall(client: FakeClient, command: string) {
  return client.calls.filter((call) => call.command === command).at(-1)?.request as Record<string, unknown> | undefined;
}

function Harness({ client, initial, onOpenDeepLink }: { client: FakeClient; initial: InboxSelection; onOpenDeepLink: (target: AppDeepLink) => void }) {
  const [selection, setSelection] = useState<InboxSelection>(initial);
  const [, setTick] = useState(0);
  return (
    <ClientContext.Provider value={client}>
      <MailboxView
        snapshot={structuredClone(client.snapshot)}
        selection={selection}
        canMutate
        embedded
        onNavigate={setSelection}
        onOpenProject={vi.fn()}
        onOpenStep={vi.fn()}
        onOpenDeepLink={onOpenDeepLink}
        onRefresh={() => setTick((tick) => tick + 1)}
      />
    </ClientContext.Provider>
  );
}

function renderThread(client: FakeClient, project: string, threadId?: string) {
  const onOpenDeepLink = vi.fn();
  render(
    <Harness
      client={client}
      initial={{ kind: "inbox", project, ...(threadId ? { threadId } : {}) }}
      onOpenDeepLink={onOpenDeepLink}
    />,
  );
  return { onOpenDeepLink };
}

function optionButton(container: HTMLElement, name: RegExp): HTMLElement {
  return within(within(container).getByRole("option", { name })).getByRole("button");
}

function drawer(): HTMLElement {
  return screen.getByRole("complementary", { name: "Thread" });
}

function setup() {
  const client = new FakeClient(makeSnapshot());
  const ids = seed(client);
  return { client, ids };
}

describe("thread links", () => {
  it("builds agendar://thread/<project>/<id>", () => {
    expect(threadLinkUrl("alpha", "01J0000000000000000000ABCD")).toBe("agendar://thread/alpha/01J0000000000000000000ABCD");
  });

  it("copies the open thread's link from the pane header, with a brief Copied", async () => {
    const { client, ids } = setup();
    renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    await user.click(within(drawer()).getByRole("button", { name: "Copy thread link" }));
    expect(writeText).toHaveBeenCalledWith(`agendar://thread/alpha/${ids.login}`);
    expect(await within(drawer()).findByText("Copied")).toBeInTheDocument();
  });
});

describe("thread choices", () => {
  it("lists every unarchived project's threads, open first, without the current one", () => {
    const { client, ids } = setup();
    client.snapshot.state.projects.delta!.summary.archived = true;
    post(client, { project: "delta", subject: "Hidden", body: "In an archived project" });
    const choices = threadChoices(client.snapshot, { exclude: { project: "alpha", threadId: ids.login } });
    expect(choices.map((choice) => choice.title)).toEqual(["API contract", "Old notes"]);
    expect(threadChoices(client.snapshot, { openOnly: true }).map((choice) => choice.title).sort()).toEqual([
      "API contract",
      "Fix login",
    ]);
    expect(matchThreadChoices(choices, "#beta").map((choice) => choice.title)).toEqual(["API contract"]);
    expect(matchThreadChoices(choices, "old NOTES").map((choice) => choice.title)).toEqual(["Old notes"]);
    expect(matchThreadChoices(choices, ids.notes.slice(-6).toLowerCase()).map((choice) => choice.project)).toEqual(["gamma"]);
  });

  it("offers the human's buttons for each handoff status", () => {
    const actions = (status: HandoffStatus) => handoffButtons(status).map((button) => button.action);
    expect(actions("pending_approval")).toEqual(["approve", "decline"]);
    expect(actions("budget_exhausted")).toEqual(["approve", "stop"]);
    expect(actions("waiting")).toEqual(["stop"]);
    expect(actions("accepted")).toEqual(["stop"]);
    expect(actions("completed")).toEqual([]);
    expect(actions("declined")).toEqual([]);
    expect(actions("stopped")).toEqual([]);
  });
});

describe("thread references", () => {
  it("picks a thread of another project, sends it as thread_refs and opens it from its card", async () => {
    const { client, ids } = setup();
    const { onOpenDeepLink } = renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    const pane = drawer();

    await user.click(within(pane).getByRole("button", { name: "Reference a thread" }));
    const picker = within(pane).getByRole("dialog", { name: "Reference a thread" });
    const options = within(picker).getAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual(["#betaAPI contract", "#gammaOld notesResolved"]);
    await user.type(within(picker).getByRole("searchbox"), "contract");
    expect(within(picker).getAllByRole("option")).toHaveLength(1);
    await user.keyboard("{Enter}");
    expect(within(pane).queryByRole("dialog")).toBeNull();

    const chip = pane.querySelector<HTMLElement>(`[data-thread-ref="beta/${ids.contract}"]`);
    expect(chip).toHaveTextContent("#beta · API contract");
    await user.type(within(pane).getByRole("textbox", { name: "Reply in thread…" }), "Blocked on this");
    await user.click(within(pane).getByRole("button", { name: /^Reply/ }));

    expect(lastCall(client, "mail_post")).toMatchObject({
      project: "alpha",
      thread_id: ids.login,
      body: "Blocked on this",
      thread_refs: [{ project: "beta", thread_id: ids.contract }],
    });
    expect(lastCall(client, "mail_post")).not.toHaveProperty("handoff");
    const card = await within(drawer()).findByRole("button", { name: "Open thread API contract in #beta" });
    expect(card).toHaveTextContent("Open");
    await user.click(card);
    expect(onOpenDeepLink).toHaveBeenCalledWith({ kind: "thread", project: "beta", id: ids.contract });
  });

  it("removes a picked reference before sending", async () => {
    const { client, ids } = setup();
    renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    const pane = drawer();
    await user.click(within(pane).getByRole("button", { name: "Reference a thread" }));
    await user.click(optionButton(pane, /Old notes/));
    await user.click(within(pane).getByRole("button", { name: "Remove link to Old notes" }));
    expect(pane.querySelector("[data-thread-ref]")).toBeNull();
  });

  it("shows a reference card's live title and status, and falls back to its kept title", () => {
    const { client, ids } = setup();
    post(client, {
      project: "alpha",
      thread_id: ids.login,
      body: "See both",
      thread_refs: [
        { project: "gamma", thread_id: ids.notes },
        { project: "beta", thread_id: ids.contract },
      ],
    });
    client.snapshot.state.projects.beta!.mail![ids.contract]!.subject = "API contract v2";
    renderThread(client, "alpha", ids.login);
    const pane = drawer();
    expect(within(pane).getByRole("button", { name: "Open thread Old notes in #gamma" })).toHaveTextContent("Resolved");
    expect(within(pane).getByRole("button", { name: "Open thread API contract v2 in #beta" })).toBeInTheDocument();
  });

  it("lists the threads that link here under the pane header, each a jump there", async () => {
    const { client, ids } = setup();
    post(client, {
      project: "beta",
      thread_id: ids.contract,
      body: "Related to the login bug",
      thread_refs: [{ project: "alpha", thread_id: ids.login }],
    });
    const { onOpenDeepLink } = renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    const strip = within(drawer()).getByRole("region", { name: "Referenced by" });
    expect(strip).toHaveTextContent("1 thread");
    await user.click(within(strip).getByRole("button", { name: "Open thread API contract in #beta" }));
    expect(onOpenDeepLink).toHaveBeenCalledWith({ kind: "thread", project: "beta", id: ids.contract });
  });

  it("shows no strip on a thread nothing links to", () => {
    const { client, ids } = setup();
    renderThread(client, "alpha", ids.login);
    expect(within(drawer()).queryByRole("region", { name: "Referenced by" })).toBeNull();
  });
});

describe("handoffs from the composer", () => {
  it("hands work to an open thread of another project with a chosen hop budget", async () => {
    const { client, ids } = setup();
    const { onOpenDeepLink } = renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    const pane = drawer();

    await user.click(within(pane).getByRole("button", { name: "Hand off to another thread" }));
    const picker = within(pane).getByRole("dialog", { name: "Hand off to an open thread" });
    expect(within(picker).getAllByRole("option").map((option) => option.textContent)).toEqual(["#betaAPI contract"]);
    expect(within(picker).getByRole("radio", { name: "4" })).toHaveAttribute("aria-checked", "true");
    await user.click(within(picker).getByRole("radio", { name: "6" }));
    await user.click(optionButton(picker, /API contract/));

    expect(within(pane).getByText("Handoff → #beta · API contract")).toBeInTheDocument();
    expect(within(pane).getByText("max 6 hops")).toBeInTheDocument();
    expect(within(pane).getByText("Say what the other thread should do")).toBeInTheDocument();
    expect(within(pane).getByRole("button", { name: /^Reply/ })).toBeDisabled();

    await user.type(within(pane).getByRole("textbox", { name: "Reply in thread…" }), "Please confirm the auth fields");
    await user.click(within(pane).getByRole("button", { name: /^Reply/ }));
    expect(lastCall(client, "mail_post")).toMatchObject({
      project: "alpha",
      thread_id: ids.login,
      body: "Please confirm the auth fields",
      handoff: { to_project: "beta", to_thread: ids.contract, max_hops: 6 },
    });

    const card = (await within(drawer()).findByText("Handoff", { selector: ".ma-kind" })).closest<HTMLElement>(".xt-ho")!;
    expect(card).toHaveAttribute("data-status", "waiting");
    expect(within(card).getByText("Waiting")).toBeInTheDocument();
    expect(within(card).getByText("Hop 1/6")).toBeInTheDocument();
    expect(within(card).getByRole("button", { name: "Stop chain" })).toBeInTheDocument();
    await user.click(within(card).getByRole("button", { name: "Open thread API contract in #beta" }));
    expect(onOpenDeepLink).toHaveBeenCalledWith({ kind: "thread", project: "beta", id: ids.contract });
    expect(within(drawer()).queryByText("Handoff → #beta · API contract")).toBeNull();
  });

  it("cancels a composed handoff", async () => {
    const { client, ids } = setup();
    renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    const pane = drawer();
    await user.click(within(pane).getByRole("button", { name: "Hand off to another thread" }));
    await user.click(optionButton(pane, /API contract/));
    await user.click(within(pane).getByRole("button", { name: "Cancel handoff" }));
    expect(within(pane).queryByText(/Handoff →/)).toBeNull();
  });

  it("starts a new thread with a handoff from the channel box", async () => {
    const { client, ids } = setup();
    renderThread(client, "alpha");
    const user = userEvent.setup();
    const box = document.querySelector<HTMLElement>(".cc")!;
    await user.click(within(box).getByRole("textbox"));
    await user.click(within(box).getByRole("button", { name: "Hand off to another thread" }));
    expect(within(box).getAllByRole("option").map((option) => option.textContent)).toEqual([
      "#betaAPI contract",
      "#alphaFix login",
    ]);
    await user.click(optionButton(box, /API contract/));
    await user.type(within(box).getByRole("textbox"), "Take the schema from here");
    await user.click(within(box).getByRole("button", { name: /^Send/ }));
    expect(lastCall(client, "mail_post")).toMatchObject({
      project: "alpha",
      body: "Take the schema from here",
      handoff: { to_project: "beta", to_thread: ids.contract, max_hops: 4 },
    });
    expect(lastCall(client, "mail_post")).not.toHaveProperty("thread_id");
  });
});

describe("handoff cards", () => {
  function withHandoff(status?: HandoffStatus, author?: MailAuthor) {
    const { client, ids } = setup();
    const sent = post(client, {
      project: "alpha",
      thread_id: ids.login,
      body: "Please confirm the auth fields",
      handoff: { to_project: "beta", to_thread: ids.contract },
    });
    if (author) {
      const message = client.snapshot.state.projects.alpha!.mail![ids.login]!.messages.at(-1)!;
      message.author = author;
      client.mailbox.links.link(client.snapshot.state.projects);
    }
    if (status) setHandoff(client, sent.message_id, status);
    return { client, ids, handoff: sent.message_id };
  }

  function outgoing(): HTMLElement {
    const card = drawer().querySelector<HTMLElement>(".xt-ho");
    if (!card) throw new Error("no handoff card");
    return card;
  }

  it.each([
    ["pending_approval", "Pending approval", ["Approve & wake", "Decline"]],
    ["waiting", "Waiting", ["Stop chain"]],
    ["accepted", "Accepted", ["Stop chain"]],
    ["budget_exhausted", "Budget exhausted", ["Continue (+4 hops)", "Stop"]],
    ["completed", "Completed", []],
    ["declined", "Declined", []],
    ["stopped", "Stopped", []],
  ] as const)("shows a sent %s handoff with its status and buttons", (status, label, buttons) => {
    const { client, ids } = withHandoff(status);
    renderThread(client, "alpha", ids.login);
    const card = outgoing();
    expect(card).toHaveAttribute("data-status", status);
    expect(within(card).getByText(label)).toBeInTheDocument();
    expect(within(card).getByText("Hop 1/4")).toBeInTheDocument();
    const group = within(card).queryByRole("group", { name: "Handoff actions" });
    expect(group ? within(group).getAllByRole("button").map((button) => button.textContent) : []).toEqual(buttons);
  });

  it("approves a pending handoff and shows it waiting", async () => {
    const { client, ids, handoff } = withHandoff(undefined, CLAUDE);
    renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    expect(outgoing()).toHaveAttribute("data-status", "pending_approval");
    await user.click(within(outgoing()).getByRole("button", { name: "Approve & wake" }));
    const request = lastCall(client, "mail_handoff_action");
    expect(request).toMatchObject({ project: "alpha", handoff_id: handoff, action: "approve" });
    expect(request).not.toHaveProperty("max_hops");
    expect(typeof request!.request_id).toBe("string");
    await waitFor(() => expect(outgoing()).toHaveAttribute("data-status", "waiting"));
  });

  it("declines a pending handoff", async () => {
    const { client, ids, handoff } = withHandoff(undefined, CLAUDE);
    renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    await user.click(within(outgoing()).getByRole("button", { name: "Decline" }));
    expect(lastCall(client, "mail_handoff_action")).toMatchObject({ project: "alpha", handoff_id: handoff, action: "decline" });
    await waitFor(() => expect(outgoing()).toHaveAttribute("data-status", "declined"));
    expect(within(outgoing()).queryByRole("group", { name: "Handoff actions" })).toBeNull();
  });

  it("continues an exhausted chain with four more hops, or stops it", async () => {
    const { client, ids, handoff } = withHandoff("budget_exhausted");
    renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    await user.click(within(outgoing()).getByRole("button", { name: "Continue (+4 hops)" }));
    expect(lastCall(client, "mail_handoff_action")).toEqual(
      expect.objectContaining({ project: "alpha", handoff_id: handoff, action: "approve" }),
    );
    expect(lastCall(client, "mail_handoff_action")).not.toHaveProperty("max_hops");
    await waitFor(() => expect(outgoing()).toHaveAttribute("data-status", "waiting"));
    expect(within(outgoing()).getByText("Hop 1/8")).toBeInTheDocument();

    await user.click(within(outgoing()).getByRole("button", { name: "Stop chain" }));
    expect(lastCall(client, "mail_handoff_action")).toMatchObject({ handoff_id: handoff, action: "stop" });
    await waitFor(() => expect(outgoing()).toHaveAttribute("data-status", "stopped"));
  });

  it("says why an action failed, where it was asked", async () => {
    const { client, ids } = withHandoff("waiting");
    renderThread(client, "alpha", ids.login);
    const user = userEvent.setup();
    client.mailError = new Error("The Vault is offline.");
    await user.click(within(outgoing()).getByRole("button", { name: "Stop chain" }));
    expect(await within(outgoing()).findByRole("alert")).toHaveTextContent("The Vault is offline.");
  });

  it("shows an incoming handoff as a peer handoff, never as the owner's message, and stops it from the target", async () => {
    const { client, ids, handoff } = withHandoff();
    const { onOpenDeepLink } = renderThread(client, "beta", ids.contract);
    const user = userEvent.setup();
    const card = within(drawer()).getByRole("article", { name: "Peer handoff from #alpha" });
    expect(card).not.toHaveClass("smsg");
    expect(card).toHaveTextContent("Peer handoff");
    expect(card).toHaveTextContent("sent by you");
    expect(within(card).getByText("Please confirm the auth fields")).toBeInTheDocument();
    expect(within(card).getByText("Waiting")).toBeInTheDocument();
    expect(within(card).getByText("Hop 1/4")).toBeInTheDocument();

    await user.click(within(card).getByRole("button", { name: "Open thread Fix login in #alpha" }));
    expect(onOpenDeepLink).toHaveBeenCalledWith({ kind: "thread", project: "alpha", id: ids.login });

    await user.click(within(card).getByRole("button", { name: "Stop chain" }));
    expect(lastCall(client, "mail_handoff_action")).toMatchObject({ project: "beta", handoff_id: handoff, action: "stop" });
    await waitFor(() =>
      expect(within(drawer()).getByRole("article", { name: "Peer handoff from #alpha" })).toHaveAttribute("data-status", "stopped"),
    );
  });

  it("asks the owner to approve an agent's handoff from the target thread too", async () => {
    const { client, ids, handoff } = withHandoff(undefined, CLAUDE);
    renderThread(client, "beta", ids.contract);
    const user = userEvent.setup();
    const card = within(drawer()).getByRole("article", { name: "Peer handoff from #alpha" });
    expect(card).toHaveTextContent("sent by Claude Code");
    expect(card).toHaveAttribute("data-needs", "true");
    await user.click(within(card).getByRole("button", { name: "Approve & wake" }));
    expect(lastCall(client, "mail_handoff_action")).toMatchObject({ project: "beta", handoff_id: handoff, action: "approve" });
  });

  it("flags the rows: a handoff waiting for this project's agent, or one waiting for the owner", () => {
    const pending = withHandoff(undefined, CLAUDE);
    renderThread(pending.client, "alpha");
    const loginRow = document.querySelector<HTMLElement>(`li[data-thread="${pending.ids.login}"]`)!;
    expect(within(loginRow).getByText("Approve handoff")).toHaveAttribute("data-flag", "approve");
    expect(within(loginRow).queryByText("Handoff waiting")).toBeNull();
  });

  it("flags the target row while a handoff waits for its agent", () => {
    const { client, ids } = withHandoff();
    renderThread(client, "beta");
    const row = document.querySelector<HTMLElement>(`li[data-thread="${ids.contract}"]`)!;
    expect(within(row).getByText("Handoff waiting")).toHaveAttribute("data-flag", "peer");
    expect(within(row).getByText("Handoff waiting")).toHaveAttribute("title", expect.stringContaining("waits for this project's agent"));
  });

  it("shows an In handoff badge while active and a Had handoff badge after completion, including in ThreadDrawer header and resolved threads", () => {
    const { client, ids, handoff } = withHandoff();
    renderThread(client, "alpha", ids.login);
    const loginRow = document.querySelector<HTMLElement>(`li[data-thread="${ids.login}"]`)!;
    expect(within(loginRow).getByText("In handoff")).toHaveAttribute("data-flag", "active");
    expect(within(drawer()).getAllByText("In handoff")[0]).toHaveAttribute("data-flag", "active");

    setHandoff(client, handoff, "stopped");
    client.snapshot.state.projects.alpha!.mail![ids.login]!.status = "resolved";
    renderThread(client, "alpha", ids.login);
    const resolvedRows = document.querySelectorAll<HTMLElement>(`li[data-thread="${ids.login}"]`);
    const latestRow = resolvedRows[resolvedRows.length - 1]!;
    expect(within(latestRow).getByText("Had handoff")).toHaveAttribute("data-flag", "past");
  });
});

describe("fixture mailbox: links and handoffs", () => {
  it("refuses a handoff to a resolved thread, to its own thread, or past six artifacts", () => {
    const { client, ids } = setup();
    const projects = client.snapshot.state.projects;
    const resolved = client.mailbox.post(projects.alpha, {
      project: "alpha",
      thread_id: ids.login,
      body: "x",
      handoff: { to_project: "gamma", to_thread: ids.notes },
    }, projects);
    expect(resolved).toMatchObject({ refused: { code: "E_VALIDATION", field: "/handoff/to_thread" } });
    const self = client.mailbox.post(projects.alpha, {
      project: "alpha",
      thread_id: ids.login,
      body: "x",
      handoff: { to_project: "alpha", to_thread: ids.login },
    }, projects);
    expect(self).toMatchObject({ refused: { code: "E_VALIDATION" } });
    const many = client.mailbox.post(projects.alpha, {
      project: "alpha",
      thread_id: ids.login,
      body: "x",
      thread_refs: Array.from({ length: 6 }, () => ({ project: "beta", thread_id: ids.contract })),
      handoff: { to_project: "beta", to_thread: ids.contract },
    }, projects);
    expect(many).toMatchObject({ refused: { code: "E_VALIDATION" } });
  });

  it("writes nothing for an action already in effect, and chains answers hop by hop", () => {
    const { client, ids } = setup();
    const projects = client.snapshot.state.projects;
    const first = post(client, { project: "alpha", thread_id: ids.login, body: "Go", handoff: { to_project: "beta", to_thread: ids.contract } });
    const back = post(client, {
      project: "beta",
      thread_id: ids.contract,
      body: "Done, back to you",
      handoff: { to_project: "alpha", to_thread: ids.login, in_reply_to: first.message_id },
    });
    const login = projects.alpha!.mail![ids.login]!;
    expect(login.outgoing_handoffs?.[0]).toMatchObject({ id: first.message_id, status: "completed", hop: 1 });
    expect(login.incoming_handoffs?.[0]).toMatchObject({ id: back.message_id, chain_id: first.message_id, hop: 2, status: "waiting" });
    expect(login.needs_peer_handoff).toBe(true);

    const stop = client.mailbox.handoffAction(projects, { project: "alpha", handoff_id: back.message_id, action: "stop" });
    expect(stop).toMatchObject({ already: false, action: "stop" });
    const again = client.mailbox.handoffAction(projects, { project: "alpha", handoff_id: back.message_id, action: "stop" });
    expect(again).toMatchObject({ already: true, event_id: null });
    expect(login.needs_peer_handoff).toBeUndefined();
  });

  it("serves mail_handoff_action through the dev transport", async () => {
    const client = createClient(createFixtureTransport(), "fixture");
    const snapshot = await client.getSnapshot();
    const open = Object.values(snapshot.state.projects)
      .filter((project) => !project.summary.archived)
      .flatMap((project) => Object.values(project.mail ?? {}).filter((thread) => thread.status === "open").map((thread) => ({ project, thread })));
    if (open.length < 2) return;
    const [from, to] = [open[0]!, open.find((row) => row.project.summary.slug !== open[0]!.project.summary.slug) ?? open[1]!];
    const sent = await client.mailPost({
      project: from.project.summary.slug,
      thread_id: from.thread.id,
      body: "Over to you",
      thread_refs: [{ project: to.project.summary.slug, thread_id: to.thread.id }],
      handoff: { to_project: to.project.summary.slug, to_thread: to.thread.id, max_hops: 2 },
    });
    expect(sent.artifacts?.map((artifact) => artifact.kind)).toEqual(["thread_ref", "handoff"]);
    const result = await client.mailHandoffAction({ project: from.project.summary.slug, handoff_id: sent.message_id, action: "stop" });
    expect(result).toMatchObject({ already: false, handoff_id: sent.message_id, action: "stop" });
    const after = await client.getSnapshot();
    const target = after.state.projects[to.project.summary.slug]!.mail![to.thread.id]!;
    expect(target.incoming_handoffs?.find((item) => item.id === sent.message_id)?.status).toBe("stopped");
    expect(target.referenced_by?.some((link) => link.thread_id === from.thread.id)).toBe(true);
  });

  it("calls mail_handoff_action over the Tauri transport", async () => {
    const invoke = vi.fn().mockResolvedValue({ v: 1, ok: true, data: { already: false, event_id: "e", handoff_id: "h", action: "decline" } });
    const client = createClient({ invoke, listen: vi.fn() }, "tauri");
    await act(async () => {
      await client.mailHandoffAction({ project: "alpha", handoff_id: "h", action: "decline", note: "Not now" });
    });
    expect(invoke).toHaveBeenCalledWith("mail_handoff_action", { project: "alpha", handoff_id: "h", action: "decline", note: "Not now" });
  });
});

describe("cross-thread copy", () => {
  it("has every cross-thread string in all three locales, with the same placeholders", () => {
    const keys = Object.keys(MESSAGES.en).filter((key) => key.startsWith("xt.")) as (keyof typeof MESSAGES.en)[];
    expect(keys.length).toBeGreaterThan(40);
    const slots = (text: string) => [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();
    for (const locale of ["zh-Hans", "zh-Hant"] as const) {
      for (const key of keys) {
        const value = MESSAGES[locale][key];
        expect(value, `${locale} ${key}`).toBeTruthy();
        expect(slots(value), `${locale} ${key}`).toEqual(slots(MESSAGES.en[key]));
      }
    }
    expect(MESSAGES.en["now.waiting_handoff"]).toContain("{project}");
    expect(MESSAGES["zh-Hans"]["now.waiting_handoff"]).toContain("{project}");
    expect(MESSAGES["zh-Hant"]["now.waiting_handoff"]).toContain("{project}");
  });
});

describe("incoming handoff chronological timeline", () => {
  function timelineThread(): MailThreadState {
    return {
      id: "t-ark",
      status: "open",
      created_at: "2026-11-27T10:00:00Z",
      updated_at: "2026-11-27T18:11:00Z",
      needs_agent_ack: false,
      needs_human_read: false,
      messages: [
        { id: "m0", author: { role: "agent", agent: { session: "s1", harness: "claude_code" } }, body: "Opening plan", created_at: "2026-11-27T10:00:00Z" },
        { id: "m1", author: { role: "human" }, body: "Early reply 1", created_at: "2026-11-27T11:00:00Z" },
        { id: "m2", author: { role: "agent", agent: { session: "s1", harness: "claude_code" } }, body: "Early reply 2", created_at: "2026-11-27T12:00:00Z" },
        { id: "m3", author: { role: "human" }, body: "Early reply 3", created_at: "2026-11-27T13:00:00Z" },
        { id: "m4", author: { role: "agent", agent: { session: "s1", harness: "claude_code" } }, body: "Before handoff", created_at: "2026-11-27T14:18:00Z" },
        { id: "m5", author: { role: "agent", agent: { session: "s1", harness: "claude_code" } }, body: "Acked and started Ark v4", created_at: "2026-11-27T18:11:00Z" },
      ],
      incoming_handoffs: [
        {
          id: "h-agendar",
          chain_id: "h-agendar",
          hop: 1,
          max_hops: 8,
          from_project: "agendar",
          from_project_title: "Agendar",
          from_thread: "t-theme",
          from_thread_title: "Theme studio",
          to_project: "ark",
          to_project_title: "Ark",
          to_thread: "t-ark",
          to_thread_title: "Opening plan",
          from_human: false,
          author_label: "Antigravity",
          summary: "Joint Theme + Pixel Studio build",
          created_at: "2026-11-27T15:04:00Z",
          status: "accepted",
          updated_at: "2026-11-27T15:05:00Z",
        },
      ],
    };
  }

  it("interleaves incoming handoffs chronologically in ThreadDrawer (never pinned above root)", () => {
    const thread = timelineThread();
    const base = makeSnapshot().state.projects.alpha!;
    const project: ProjectState = {
      ...base,
      summary: { ...base.summary, slug: "ark", title: "Ark" },
      mail: { [thread.id]: thread },
    };
    const { container } = render(
      <ClientContext.Provider value={createClient(createFixtureTransport(), "fixture")}>
        <ThreadDrawer
          project={project}
          thread={thread}
          anchor="2026-11-27T19:00:00Z"
          canMutate
          onClose={vi.fn()}
          onOpenStep={vi.fn()}
          onRefresh={vi.fn()}
        />
      </ClientContext.Provider>,
    );
    const items = Array.from(container.querySelectorAll(".td-replies > li"));
    const order = items.map((li) => {
      const ho = li.querySelector("[data-handoff]");
      if (ho) return `handoff:${ho.getAttribute("data-handoff")}`;
      return `msg:${li.textContent?.includes("Before handoff") ? "m4" : li.textContent?.includes("Acked and started") ? "m5" : "earlier"}`;
    });
    expect(order).toEqual([
      "msg:earlier",
      "msg:earlier",
      "msg:earlier",
      "msg:m4",
      "handoff:h-agendar",
      "msg:m5",
    ]);
    expect(container.querySelector("[data-handoff='h-agendar'] .xt-in-time")).toBeTruthy();
  });

  it("folds earlier replies in MailboxView while keeping the handoff at its chronological slot", () => {
    const thread = timelineThread();
    const { beforeRoot, entries } = threadTimeline(thread);
    expect(beforeRoot).toEqual([]);
    expect(entries.map((e) => (e.kind === "message" ? e.message.id : e.handoff.id))).toEqual([
      "m1",
      "m2",
      "m3",
      "m4",
      "h-agendar",
      "m5",
    ]);
    const folded = foldTimeline(entries, false);
    expect(folded.hidden).toBe(4);
    expect(folded.shown.map((e) => (e.kind === "message" ? e.message.id : e.handoff.id))).toEqual([
      "h-agendar",
      "m5",
    ]);
  });

  it("renders a step held on an active peer handoff calmly in NowCards (never stale)", () => {
    const base = makeSnapshot().state.projects.alpha!;
    const project: ProjectState = {
      ...base,
      summary: { ...base.summary, slug: "agendar", title: "Agendar", variance: "active", active_agents: 0 },
      features: {
        "feature/theme-and-agent-studio": {
          node: "feature/theme-and-agent-studio",
          title: "Desktop theme system",
          slice: "ui",
          demo_kind: "screenshot",
          priority: 1,
          handoff: false,
          field_sources: {},
          field_revisions: {},
          graph_revision: "rev0",
          progress: "doing",
          gate: "open",
          liveness: "quiet",
          basis: "firm",
          depends_on: [],
          waits_on: [],
          unblocks: [],
          session: "s-agy",
          attempt: "a1",
          paused: false,
          claim: {
            state: "held",
            since: "2026-11-27T15:04:00Z",
            last_word: "2026-11-27T15:04:00Z",
            waiting_on_handoff: {
              handoff_id: "h-ark",
              project: "ark",
              thread_id: "t-ark",
            },
          },
          assumptions: [],
          taints: [],
        },
      },
      sessions: {
        "s-agy": {
          id: "s-agy",
          host: "h1",
          harness: "agy",
          liveness: "quiet",
          last_event: "e1",
          last_event_ts: "2026-11-27T15:04:00Z",
          stalled_on: [],
        },
      },
      needs_you: [],
      mail: {},
    };
    const { container } = render(
      <NowCards
        project={project}
        anchor="2026-11-27T19:53:00Z"
        needs={[]}
        selected={null}
        onSelect={vi.fn()}
      />,
    );
    const card = container.querySelector("[data-feat='feature/theme-and-agent-studio']");
    expect(card?.getAttribute("data-now")).toBe("held");
    expect(card?.textContent).toContain("Waiting on #ark");
    expect(container.textContent).not.toContain("Stale & abandoned");
  });
});

describe("ThreadPicker layout CSS", () => {
  it("gives the project tag its own auto-sized, single-line truncated column instead of inheriting 20px icon track", () => {
    const css = readFileSync(resolve(import.meta.dirname, "../styles/cross-thread.css"), "utf8");
    const optBlock = css.match(/\.mc-suggest-opt\.xt-pick-opt\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(optBlock).toMatch(/grid-template-columns:\s*auto\s+minmax\(0,\s*1fr\)\s+auto\s*;/);
    expect(optBlock).toMatch(/min-width:\s*0\s*;/);

    const liBlock = css.match(/\.xt-pick-list\s*>\s*li\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(liBlock).toMatch(/min-width:\s*0\s*;/);

    const projBlock = css.match(/\.xt-pick-proj\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(projBlock).toMatch(/white-space:\s*nowrap\s*;/);
    expect(projBlock).toMatch(/overflow:\s*hidden\s*;/);
    expect(projBlock).toMatch(/text-overflow:\s*ellipsis\s*;/);
    expect(projBlock).toMatch(/max-width:\s*\d+px\s*;/);
    expect(projBlock).not.toMatch(/#[0-9a-fA-F]{3,8}|rgba?\(/);
  });
});
