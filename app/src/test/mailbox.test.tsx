import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ClientContext, SnapshotStore } from "../api/store";
import type { MailAuthor, MailPostData, MailPostRequest, MailThreadState, ProjectState, Snapshot } from "../api/types";
import { ImageAnnotator } from "../components/ImageAnnotator";
import { MailComposer } from "../components/MailComposer";
import { Sidebar } from "../components/Sidebar";
import { StepInspector } from "../components/StepInspector";
import { clampDrawer, DRAWER_KEY, drawerDefault } from "../hooks/useResizablePane";
import { settle } from "../dev/fixtureMail";
import type { AppDeepLink } from "../state/deepLinks";
import { byDay, channelThreads, dayLabel, firstUnreadIndex, InboxNavContext, newLineAt } from "../state/mailbox";
import { parseInline, parseMarkdown } from "../state/markdown";
import { parseBodyTags } from "../state/mentions";
import type { InboxSelection } from "../state/ui";
import { MailboxView } from "../views/MailboxView";
import { ASK_ONE, EVALUATED_AT, FakeClient, makeSnapshot } from "./fixtures";

const PNG = "iVBORw0KGgoAAAANSUhEUg==";
const mailboxCss = readFileSync(
  path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../styles/mailbox.css"),
  "utf8",
);
const AGY: MailAuthor = { role: "agent", agent: { session: "01J00000000000000000000AGY", harness: "agy" } };

function post(client: FakeClient, request: MailPostRequest): MailPostData {
  const result = client.mailbox.post(client.snapshot.state.projects[request.project], request);
  if ("refused" in result) throw new Error(result.refused.message);
  return result;
}

function seed(client: FakeClient, which: ("acked" | "replied" | "resolved")[] = ["acked", "replied", "resolved"]) {
  const ids: Record<string, string> = {};
  if (which.includes("acked")) {
    const acked = post(client, {
      project: "alpha",
      subject: "Header overlap",
      node: "core/one",
      body: "The header overlaps the list",
      images: [{ data_base64: PNG, ext: "png" }],
    });
    const state = client.snapshot.state.projects.alpha!;
    state.mail![acked.thread_id]!.messages[0]!.reactions = [{ emoji: "👍", actor: AGY, at: "2026-02-10T14:58:00.000Z" }];
    settle(state);
    ids.acked = acked.thread_id;
  }
  if (which.includes("replied")) {
    const replied = post(client, { project: "beta", subject: "Logo size", body: "Make the logo bigger" });
    const state = client.snapshot.state.projects.beta!;
    state.mail![replied.thread_id]!.messages.push({
      id: "01J00000000000000000000R01",
      author: AGY,
      body: "Done, 2x now",
      created_at: "2026-02-10T14:59:00.000Z",
    });
    settle(state);
    ids.replied = replied.thread_id;
  }
  if (which.includes("resolved")) {
    const resolved = post(client, { project: "gamma", subject: "Old thing", body: "Fix the old thing" });
    const state = client.snapshot.state.projects.gamma!;
    state.mail![resolved.thread_id]!.status = "resolved";
    settle(state);
    ids.resolved = resolved.thread_id;
  }
  return ids;
}

async function setup(which?: ("acked" | "replied" | "resolved")[]) {
  const client = new FakeClient(makeSnapshot());
  const ids = seed(client, which);
  const store = new SnapshotStore(client);
  render(<App client={client} store={store} surface="main" />);
  await screen.findByRole("heading", { name: "Now" });
  return { client, store, ids };
}

function sidebarInbox(): HTMLElement {
  const row = document.querySelector<HTMLElement>('[data-row="inbox"]');
  if (!row) throw new Error("no Inbox row");
  return row;
}

async function openInbox(user: ReturnType<typeof userEvent.setup>) {
  await user.click(sidebarInbox());
  return screen.findByRole("heading", { name: "Threads", level: 1 });
}

function lastCall(client: FakeClient, command: string) {
  return client.calls.filter((call) => call.command === command).at(-1)?.request as Record<string, unknown> | undefined;
}

function mockCanvas() {
  const drawn: string[] = [];
  const ctx = new Proxy({} as Record<string | symbol, unknown>, {
    get(target, key) {
      if (key in target) return target[key];
      if (key === "measureText") return () => ({ width: 40 });
      return (..._args: unknown[]) => {
        drawn.push(String(key));
      };
    },
    set(target, key, value) {
      target[key] = value;
      return true;
    },
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(ctx as unknown as CanvasRenderingContext2D);
  vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue("data:image/png;base64,QU5OT1RBVEVE");
  return drawn;
}

function loadAnnotatorImage(width = 800, height = 600) {
  const image = document.querySelector<HTMLImageElement>(".ann-stage img");
  if (!image) throw new Error("no annotator image");
  Object.defineProperty(image, "naturalWidth", { configurable: true, value: width });
  Object.defineProperty(image, "naturalHeight", { configurable: true, value: height });
  fireEvent.load(image);
}

function drag(canvas: HTMLElement, from: [number, number], to: [number, number]) {
  fireEvent.pointerDown(canvas, { button: 0, pointerId: 1, clientX: from[0], clientY: from[1] });
  fireEvent.pointerMove(canvas, { pointerId: 1, clientX: (from[0] + to[0]) / 2, clientY: (from[1] + to[1]) / 2 });
  fireEvent.pointerUp(canvas, { pointerId: 1, clientX: to[0], clientY: to[1] });
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("sidebar Inbox", () => {
  function renderSidebar(snapshot: Snapshot) {
    render(<Sidebar snapshot={snapshot} selection={null} quietOpen={false} onSelect={vi.fn()} onToggleQuiet={vi.fn()} />);
  }

  it("shows unread agent replies as the one accented pill", () => {
    const client = new FakeClient(makeSnapshot());
    seed(client);
    renderSidebar(client.snapshot);
    const row = sidebarInbox();
    expect(within(row).getByText("Threads")).toBeInTheDocument();
    const nav = document.querySelector<HTMLElement>(".side-nav");
    const needs = document.querySelector<HTMLElement>(".side .gh");
    expect(nav?.contains(row)).toBe(true);
    expect(needs && row.compareDocumentPosition(needs) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const pill = row.querySelector(".inbox-pill")!;
    expect(pill).toHaveClass("unread");
    expect(pill).toHaveTextContent(/^1$/);
    expect(pill).toHaveAttribute("title", "Unread: 1");
  });

  it("shows no pill once every reply is read, though threads stay open, and brings it back on a new reply", () => {
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked", "replied"]);
    const beta = client.snapshot.state.projects.beta!;
    const result = client.mailbox.markRead(beta, { project: "beta", thread_id: ids.replied! });
    expect(result).toMatchObject({ already: false });
    expect(client.snapshot.state.projects.alpha!.summary.mail_open).toBe(1);
    expect(beta.summary.mail_open).toBe(1);
    renderSidebar(client.snapshot);
    expect(sidebarInbox().querySelector(".inbox-pill")).toBeNull();
    cleanup();

    addReply(client, "beta", ids.replied!, "One more thing", 59);
    renderSidebar(client.snapshot);
    const pill = sidebarInbox().querySelector(".inbox-pill")!;
    expect(pill).toHaveClass("unread");
    expect(pill).toHaveTextContent(/^1$/);
  });

  it("shows no pill when nothing is open", () => {
    const client = new FakeClient(makeSnapshot());
    seed(client, ["resolved"]);
    renderSidebar(client.snapshot);
    expect(sidebarInbox().querySelector(".inbox-pill")).toBeNull();
  });
});

function Harness({
  client,
  initial,
  embedded = true,
  onOpenProject = vi.fn(),
  onOpenStep = vi.fn(),
  onOpenDeepLink,
}: {
  client: FakeClient;
  initial: InboxSelection;
  embedded?: boolean;
  onOpenProject?: (project: string) => void;
  onOpenStep?: (project: string, node: string) => void;
  onOpenDeepLink?: (target: AppDeepLink) => void;
}) {
  const [selection, setSelection] = useState<InboxSelection>(initial);
  const [, setTick] = useState(0);
  return (
    <ClientContext.Provider value={client}>
      <MailboxView
        snapshot={structuredClone(client.snapshot)}
        selection={selection}
        canMutate
        embedded={embedded}
        onNavigate={setSelection}
        onOpenProject={onOpenProject}
        onOpenStep={onOpenStep}
        {...(onOpenDeepLink ? { onOpenDeepLink } : {})}
        onRefresh={() => setTick((tick) => tick + 1)}
      />
    </ClientContext.Provider>
  );
}

function renderChannel(
  which: ("acked" | "replied" | "resolved")[],
  project: string,
  extra: Partial<InboxSelection> = {},
  props: { onOpenProject?: (project: string) => void; onOpenStep?: (project: string, node: string) => void } = {},
) {
  const client = new FakeClient(makeSnapshot());
  const ids = seed(client, which);
  render(<Harness client={client} initial={{ kind: "inbox", project, ...extra }} {...props} />);
  return { client, ids };
}

function channelIds(): string[] {
  return [...document.querySelectorAll<HTMLElement>(".chan-msgs > li")].map((row) => row.dataset.thread!);
}

function channelMessage(threadId: string): HTMLElement {
  const row = document.querySelector<HTMLElement>(`.chan-msgs > li[data-thread="${threadId}"]`);
  if (!row) throw new Error(`no channel message ${threadId}`);
  return within(row).getByRole("article");
}

function drawer(): HTMLElement {
  return screen.getByRole("complementary", { name: "Thread" });
}

function addReply(client: FakeClient, project: string, threadId: string, body: string, minute: number) {
  const state = client.snapshot.state.projects[project]!;
  state.mail![threadId]!.messages.push({
    id: `01J00000000000000000000R${String(minute).padStart(2, "0")}`,
    author: AGY,
    body,
    created_at: `2026-02-10T14:${String(minute).padStart(2, "0")}:00.000Z`,
  });
  settle(state);
}

describe("Threads channel (a project's Threads tab)", () => {
  it("streams opening messages newest first under a day divider, with the box docked above and no subject", async () => {
    const user = userEvent.setup();
    const { client, ids } = renderChannel(["acked"], "alpha");
    expect(document.querySelector(".chan-title")).toHaveTextContent("#alpha");
    expect(screen.getAllByRole("separator").length).toBeGreaterThan(0);
    expect(screen.queryByRole("button", { name: "New" })).toBeNull();
    expect(screen.queryByRole("textbox", { name: "Subject" })).toBeNull();
    expect(screen.getByRole("button", { name: "All" })).toHaveAttribute("aria-pressed", "true");

    const parent = channelMessage(ids.acked!);
    expect(parent).toHaveAccessibleName("You");
    expect(within(parent).getByText("Header overlap")).toHaveClass("sm-lead");
    expect(within(parent).getByText("The header overlaps the list")).toBeInTheDocument();
    expect(within(parent).getByRole("button", { name: "Open step CLI ask" })).toHaveTextContent("@CLI ask");
    expect(within(parent).getByRole("button", { name: "Open image 1" })).toBeInTheDocument();
    expect(within(parent).queryByText("Waiting")).toBeNull();

    const box = screen.getByRole("textbox", { name: "Message #alpha…" });
    expect(box).toHaveFocus();
    const stream = document.querySelector<HTMLElement>(".chan-stream")!;
    let top = 480;
    Object.defineProperty(stream, "scrollTop", {
      configurable: true,
      get: () => top,
      set: (value: number) => {
        top = value;
      },
    });
    await user.type(box, "Spacing is off{Meta>}{Enter}{/Meta}");
    const sent = lastCall(client, "mail_post")!;
    expect(sent).toMatchObject({ project: "alpha", body: "Spacing is off" });
    expect(sent).not.toHaveProperty("subject");
    expect(sent).not.toHaveProperty("thread_id");
    expect(sent).not.toHaveProperty("node");
    await waitFor(() => expect(channelIds()).toHaveLength(2));
    expect(channelMessage(channelIds()[0]!)).toHaveTextContent("Spacing is off");
    expect(channelIds()[1]).toBe(ids.acked);
    await waitFor(() => expect(top).toBe(0));
    expect(box).toHaveValue("");
  });

  it("tags only what needs attention and filters the channel", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked"]);
    const waiting = post(client, { project: "alpha", body: "Is the footer done?" }).thread_id;
    const done = post(client, { project: "alpha", body: "Old footer bug" }).thread_id;
    client.snapshot.state.projects.alpha!.mail![done]!.status = "resolved";
    settle(client.snapshot.state.projects.alpha!);
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} />);

    expect(channelIds()).toEqual([done, waiting, ids.acked]);
    expect(within(channelMessage(waiting)).getByText("Waiting")).toHaveClass("mb-pill", "wait");
    expect(within(channelMessage(done)).getByText("✅ Resolved")).toHaveClass("mb-pill", "ok");
    expect(within(channelMessage(ids.acked!)).queryByText(/Waiting|Resolved/)).toBeNull();

    await user.click(screen.getByRole("button", { name: "Resolved" }));
    expect(channelIds()).toEqual([done]);
    await user.click(screen.getByRole("button", { name: "Waiting" }));
    expect(channelIds()).toEqual([waiting]);
    await user.click(screen.getByRole("button", { name: "Open" }));
    expect(channelIds()).toEqual([waiting, ids.acked]);
  });

  it("remembers the picked filter across channels and remounts", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked"]);
    const done = post(client, { project: "alpha", body: "Old footer bug" }).thread_id;
    client.snapshot.state.projects.alpha!.mail![done]!.status = "resolved";
    settle(client.snapshot.state.projects.alpha!);
    const first = render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} />);
    await user.click(screen.getByRole("button", { name: "Resolved" }));
    expect(channelIds()).toEqual([done]);
    first.unmount();

    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} />);
    expect(screen.getByRole("button", { name: "Resolved" })).toHaveAttribute("aria-pressed", "true");
    expect(channelIds()).toEqual([done]);
    expect(channelIds()).not.toContain(ids.acked);
  });

  it("archives a thread out of every filter, and deletes it from Archived on a second click", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked"]);
    const other = post(client, { project: "alpha", body: "Keep me" }).thread_id;
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} />);
    expect(channelIds()).toEqual([other, ids.acked]);
    const card = () => document.querySelector<HTMLElement>(`[data-thread="${ids.acked}"]`)!;

    await user.click(within(card()).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(channelIds()).toEqual([other]));
    expect(lastCall(client, "mail_archive")).toMatchObject({ thread_id: ids.acked, archived: true });
    expect(client.snapshot.state.projects.alpha!.mail![ids.acked!]!.needs_agent_ack).toBe(false);

    await user.click(screen.getByRole("button", { name: "Archived" }));
    expect(channelIds()).toEqual([ids.acked]);
    expect(within(card()).queryByRole("button", { name: "Resolve" })).toBeNull();
    await user.click(within(card()).getByRole("button", { name: "Delete" }));
    expect(lastCall(client, "mail_delete")).toBeUndefined();
    await user.click(within(card()).getByRole("button", { name: "Delete for good?" }));
    await waitFor(() => expect(channelIds()).toEqual([]));
    expect(lastCall(client, "mail_delete")).toMatchObject({ thread_id: ids.acked });
    expect(client.snapshot.state.projects.alpha!.mail![ids.acked!]).toBeUndefined();
  });

  it("brings an archived thread back", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked"]);
    client.mailbox.archive(client.snapshot.state.projects.alpha, { project: "alpha", thread_id: ids.acked!, archived: true });
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} />);
    expect(channelIds()).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Archived" }));
    await user.click(screen.getByRole("button", { name: "Unarchive" }));
    await user.click(screen.getByRole("button", { name: "All" }));
    await waitFor(() => expect(channelIds()).toEqual([ids.acked]));
  });

  it("puts one quiet Tags button beside the filters and filters the channel by tag", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked"]);
    const other = post(client, { project: "alpha", body: "Untagged" }).thread_id;
    client.mailbox.setTags(client.snapshot.state.projects.alpha, { project: "alpha", thread_id: ids.acked!, tags: ["layout"] });
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} />);
    const header = document.querySelector<HTMLElement>(".chan-h")!;
    const tags = within(header).getByRole("button", { name: "Tags" });
    expect(tags.closest(".mb-tagfilter")?.previousElementSibling).toHaveClass("mb-filters");
    expect(channelIds()).toEqual([other, ids.acked]);
    await user.click(tags);
    await user.click(within(screen.getByRole("listbox", { name: "Tags" })).getByRole("option", { name: /layout/ }));
    expect(channelIds()).toEqual([ids.acked]);
    await user.click(screen.getByRole("button", { name: "Clear tag filter" }));
    expect(channelIds()).toEqual([other, ids.acked]);
  });

  it("welcomes an empty channel in one line", () => {
    renderChannel([], "alpha");
    expect(screen.getByText(/^Start discussing alpha with your agents/)).toHaveClass("chan-empty");
    expect(screen.getByRole("textbox", { name: "Message #alpha…" })).toBeInTheDocument();
  });

  it("sends the same reply twice when the owner writes it twice", async () => {
    const user = userEvent.setup();
    const { client, ids } = renderChannel(["replied"], "beta");
    const posts = () =>
      client.calls
        .filter((call) => call.command === "mail_post")
        .map((call) => call.request as { body: string; request_id: string });
    await user.click(within(channelMessage(ids.replied!)).getByRole("button", { name: "Reply in thread" }));
    const box = () => within(drawer()).getByRole("textbox", { name: "Reply in thread…" });
    for (const sent of [1, 2]) {
      await user.type(box(), "ok{Meta>}{Enter}{/Meta}");
      await waitFor(() => expect(posts()).toHaveLength(sent));
      await waitFor(() => expect(box()).toHaveValue(""));
    }
    expect(posts().map((post) => post.body)).toEqual(["ok", "ok"]);
    expect(posts()[1]!.request_id).not.toBe(posts()[0]!.request_id);
  });

  it("opens a thread pane from the reply summary or Reply in thread, replies, and closes on Escape and ×", async () => {
    const user = userEvent.setup();
    const { client, ids } = renderChannel(["replied"], "beta");
    const parent = channelMessage(ids.replied!);
    const summary = within(parent).getByRole("button", { name: /^1 reply/ });
    expect(summary).toHaveAttribute("data-unread", "true");
    expect(summary).toHaveTextContent(/Last reply/);
    expect(screen.queryByRole("complementary", { name: "Thread" })).toBeNull();

    await user.click(within(parent).getByRole("button", { name: "Reply in thread" }));
    const pane = drawer();
    expect(within(pane).getByText("# beta")).toBeInTheDocument();
    expect(within(pane).getByRole("article", { name: "Antigravity" })).toHaveTextContent("Done, 2x now");
    expect(pane.querySelector(".td-div")).toHaveTextContent("1 reply");
    const unread = within(pane).getByRole("separator", { name: "New replies" });
    expect(unread).toHaveTextContent("New");
    expect(unread.nextElementSibling).toHaveTextContent("Done, 2x now");
    const box = within(pane).getByRole("textbox", { name: "Reply in thread…" });
    expect(box).toHaveFocus();
    await user.type(box, "Thanks{Meta>}{Enter}{/Meta}");
    expect(lastCall(client, "mail_post")).toMatchObject({ project: "beta", thread_id: ids.replied, body: "Thanks" });
    await waitFor(() => expect(within(drawer()).getAllByRole("article", { name: "You" })).toHaveLength(2));
    expect(within(drawer()).queryByRole("separator", { name: "New replies" })).toBeNull();
    expect(within(channelMessage(ids.replied!)).getByRole("button", { name: /^2 replies/ })).toBeInTheDocument();

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("complementary", { name: "Thread" })).toBeNull();

    await user.click(within(channelMessage(ids.replied!)).getByRole("button", { name: /^2 replies/ }));
    await user.click(within(drawer()).getByRole("button", { name: "Close thread" }));
    expect(screen.queryByRole("complementary", { name: "Thread" })).toBeNull();
  });

  it("resolves from the hover toolbar, reopens from the pane, and a reply to a resolved thread reopens it", async () => {
    const user = userEvent.setup();
    const { client, ids } = renderChannel(["replied"], "beta");
    await user.click(within(channelMessage(ids.replied!)).getByRole("button", { name: "Resolve" }));
    expect(lastCall(client, "mail_set_status")).toMatchObject({ project: "beta", thread_id: ids.replied, status: "resolved" });
    expect(await within(channelMessage(ids.replied!)).findByText("✅ Resolved")).toBeInTheDocument();

    await user.click(within(channelMessage(ids.replied!)).getByRole("button", { name: "Reply in thread" }));
    await user.click(within(drawer()).getByRole("button", { name: "Reopen" }));
    expect(lastCall(client, "mail_set_status")).toMatchObject({ status: "open" });
    await user.click(await within(drawer()).findByRole("button", { name: "Resolve" }));
    await user.type(within(drawer()).getByRole("textbox", { name: "Reply to reopen…" }), "One more");
    await user.click(within(drawer()).getByRole("button", { name: /^Reply/ }));
    expect(await within(drawer()).findByRole("button", { name: "Resolve" })).toBeInTheDocument();
    expect(client.snapshot.state.projects.beta!.mail![ids.replied!]!.status).toBe("open");
  });

  it("shows a refused status change in red and keeps the thread", async () => {
    const user = userEvent.setup();
    const { client, ids } = renderChannel(["acked"], "alpha");
    client.mailError = new Error("Vault is offline");
    await user.click(within(channelMessage(ids.acked!)).getByRole("button", { name: "Resolve" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Vault is offline");
    expect(within(channelMessage(ids.acked!)).getByRole("button", { name: "Resolve" })).toBeEnabled();
  });

  it("quick-reacts 👍, toggles reaction pills and names who reacted when", async () => {
    const user = userEvent.setup();
    const { client, ids } = renderChannel(["acked"], "alpha");
    const message = channelMessage(ids.acked!);
    const thumbs = within(message).getByRole("button", { pressed: false, name: /^👍\s?1$/u });
    expect(thumbs).toHaveAttribute("data-agent", "true");
    expect(thumbs).toHaveAttribute("title", "Antigravity · 2m ago");

    const toolbar = within(message).getByRole("toolbar", { name: "Message actions" });
    expect(within(toolbar).queryByRole("button", { name: "React 👍" })).toBeNull();
    await user.click(within(toolbar).getByRole("button", { name: "Add reaction" }));
    await user.click(within(message).getByRole("button", { name: "React 👍" }));
    expect(lastCall(client, "mail_react")).toMatchObject({ project: "alpha", thread_id: ids.acked, emoji: "👍" });
    expect(lastCall(client, "mail_react")).not.toHaveProperty("remove");
    expect(await within(message).findByRole("button", { pressed: true, name: /^👍\s?2$/u })).toBeInTheDocument();

    await user.click(within(toolbar).getByRole("button", { name: "Add reaction" }));
    await user.click(within(message).getByRole("button", { name: "React 👀" }));
    expect(lastCall(client, "mail_react")).toMatchObject({ emoji: "👀" });
    const eyes = await within(message).findByRole("button", { pressed: true, name: /^👀\s?1$/u });
    await user.click(eyes);
    expect(lastCall(client, "mail_react")).toMatchObject({ emoji: "👀", remove: true });
  });

  it("edits a human message inline and drops its image", async () => {
    const user = userEvent.setup();
    const { client, ids } = renderChannel(["acked"], "alpha");
    const message = channelMessage(ids.acked!);
    await user.click(within(message).getByRole("button", { name: "Edit" }));
    const box = within(message).getByRole("textbox", { name: "Write a message…" });
    expect(box).toHaveValue("The header overlaps the list");
    await user.clear(box);
    await user.type(box, "The header overlaps the sidebar");
    await user.click(within(message).getByRole("button", { name: "Remove image" }));
    await user.click(within(message).getByRole("button", { name: /^Save/ }));
    expect(lastCall(client, "mail_edit")).toEqual(
      expect.objectContaining({
        project: "alpha",
        thread_id: ids.acked,
        message_id: ids.acked,
        body: "The header overlaps the sidebar",
        keep_attachments: [],
      }),
    );
    const edited = channelMessage(ids.acked!);
    await waitFor(() => expect(within(edited).getByText("(edited)")).toBeInTheDocument());
    expect(within(edited).queryByRole("button", { name: "Open image 1" })).toBeNull();
  });

  it("edits only the text without touching the images; an agent's message has no Edit", async () => {
    const user = userEvent.setup();
    const { client, ids } = renderChannel(["replied"], "beta");
    const message = channelMessage(ids.replied!);
    await user.click(within(message).getByRole("button", { name: "Edit" }));
    const save = within(message).getByRole("button", { name: /^Save/ });
    expect(save).toBeDisabled();
    await user.type(within(message).getByRole("textbox", { name: "Write a message…" }), "!");
    await user.click(save);
    const request = lastCall(client, "mail_edit")!;
    expect(request.body).toBe("Make the logo bigger!");
    expect(request).not.toHaveProperty("keep_attachments");
    expect(request).not.toHaveProperty("new_images");

    await user.click(within(channelMessage(ids.replied!)).getByRole("button", { name: "Reply in thread" }));
    const agent = within(drawer()).getByRole("article", { name: "Antigravity" });
    expect(within(agent).queryByRole("button", { name: "Edit" })).toBeNull();
  });

  it("opens the step from a message's @step pill", async () => {
    const onOpenStep = vi.fn();
    const { ids } = renderChannel(["acked"], "alpha", {}, { onOpenStep });
    await userEvent.setup().click(within(channelMessage(ids.acked!)).getByRole("button", { name: "Open step CLI ask" }));
    expect(onOpenStep).toHaveBeenCalledWith("alpha", "core/one");
  });

  it("adds pasted and dropped images to the draft and refuses a seventh", async () => {
    renderChannel([], "alpha");
    const png = (name: string) => new File([new Uint8Array([1, 2, 3])], name, { type: "image/png" });
    const box = screen.getByRole("textbox", { name: "Message #alpha…" });
    fireEvent.paste(box, { clipboardData: { files: [png("a.png")], items: [], getData: () => "" } });
    expect(await screen.findByRole("img", { name: "Image 1" })).toBeInTheDocument();
    const composer = document.querySelector<HTMLElement>(".mc")!;
    fireEvent.drop(composer, {
      dataTransfer: { types: ["Files"], files: [png("b.png"), png("c.png"), png("d.png"), png("e.png"), png("f.png"), png("g.png")] },
    });
    expect(await screen.findByRole("img", { name: "Image 6" })).toBeInTheDocument();
    expect(screen.getByRole("alert")).toHaveTextContent("At most 6 images");
    expect(screen.getByRole("button", { name: "Attach file" })).toBeEnabled();
    expect(composer.querySelector(".mc-count")).toHaveTextContent("6/6");
    await userEvent.setup().click(screen.getAllByRole("button", { name: "Remove image" })[0]!);
    fireEvent.drop(composer, { dataTransfer: { types: ["Files"], files: [new File(["x"], "a.gif", { type: "image/gif" })] } });
    expect(await screen.findByRole("button", { name: "Remove a.gif" })).toBeEnabled();
  });

  it("sends a file without a message and keeps the filename and bytes", async () => {
    const { client } = renderChannel([], "beta");
    const file = new File([new Uint8Array([0, 255])], "试验 1.xlsx");
    fireEvent.change(screen.getByTestId("mail-file"), { target: { files: [file] } });
    expect(screen.getByText(file.name)).toBeVisible();
    await userEvent.setup().click(screen.getByRole("button", { name: /^Send/ }));
    await waitFor(() => expect(lastCall(client, "mail_post")).toMatchObject({
      files: [{ name: file.name, data_base64: "AP8=" }],
    }));
    expect(await screen.findByRole("button", { name: file.name })).toBeVisible();
  });

  it("sends a picked image with the message", async () => {
    const user = userEvent.setup();
    const { client } = renderChannel([], "beta");
    await user.type(screen.getByRole("textbox", { name: "Message #beta…" }), "Too tight, see the shot");
    const file = new File([new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10])], "shot.png", { type: "image/png" });
    fireEvent.change(screen.getByTestId("mail-file"), { target: { files: [file] } });
    expect(await screen.findByRole("img", { name: "Image 1" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /^Send/ }));
    const sent = lastCall(client, "mail_post")!;
    expect(sent).toMatchObject({ project: "beta", body: "Too tight, see the shot" });
    expect(sent.images).toEqual([{ data_base64: "iVBORw0KGgo=", ext: "png" }]);
    await waitFor(() => expect(channelIds()).toHaveLength(1));
  });
});

describe("Threads day dividers", () => {
  it("labels today, yesterday, then the date", () => {
    const anchor = new Date(2026, 1, 10, 15, 0).toISOString();
    expect(dayLabel(new Date(2026, 1, 10, 9, 0).toISOString(), anchor)).toBe("Today");
    expect(dayLabel(new Date(2026, 1, 9, 23, 0).toISOString(), anchor)).toBe("Yesterday");
    expect(dayLabel(new Date(2026, 1, 3, 12, 0).toISOString(), anchor)).toBe(
      new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" }).format(new Date(2026, 1, 3, 12, 0)),
    );
  });

  it("splits a channel at each local day", () => {
    const at = (day: number, hour: number) => new Date(2026, 1, day, hour).toISOString();
    const thread = (id: string, created_at: string) =>
      ({ id, created_at, updated_at: created_at, status: "open", messages: [], needs_agent_ack: false, needs_human_read: false }) as MailThreadState;
    const days = byDay([thread("c", at(10, 8)), thread("b", at(9, 18)), thread("a", at(9, 10))]);
    expect(days.map((day) => day.threads.map((item) => item.id))).toEqual([["c"], ["b", "a"]]);
    expect(days.map((day) => day.at)).toEqual([at(10, 8), at(9, 18)]);
  });

  it("files a thread under the day of its last activity, so a reply today moves it to Today", () => {
    const at = (day: number, hour: number) => new Date(2026, 1, day, hour).toISOString();
    const thread = (id: string, created_at: string, updated_at: string) =>
      ({ id, created_at, updated_at, status: "open", messages: [], needs_agent_ack: false, needs_human_read: false }) as MailThreadState;
    const anchor = at(10, 15);
    const late = thread("late", at(9, 9), at(10, 11));
    const today = thread("today", at(10, 8), at(10, 8));
    const early = thread("early", at(9, 10), at(9, 10));
    const project = { mail: { late, today, early } } as unknown as ProjectState;
    const ordered = channelThreads(project, "all");
    expect(ordered.map((item) => item.id)).toEqual(["late", "today", "early"]);
    const days = byDay(ordered);
    expect(days.map((day) => dayLabel(day.at, anchor))).toEqual(["Today", "Yesterday"]);
    expect(days.map((day) => day.threads.map((item) => item.id))).toEqual([["late", "today"], ["early"]]);
  });

  it("falls back to the opening time when a thread has no last activity", () => {
    const at = (day: number, hour: number) => new Date(2026, 1, day, hour).toISOString();
    const opened = { id: "x", created_at: at(9, 10), updated_at: "", status: "open", messages: [] } as unknown as MailThreadState;
    expect(byDay([opened])).toEqual([{ day: "2026-2-9", at: at(9, 10), threads: [opened] }]);
  });
});

describe("All Threads", () => {
  it("shows each project's avatar in the channel pills and the thread cards", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client);
    const sha = "f".repeat(64);
    client.reports.set(sha, { mime: "image/png", sha256: sha, media_token: "a".repeat(32) });
    client.snapshot.state.projects.alpha!.summary.icon = {
      host: "h-01J00000000000000000000001",
      sha256: sha,
      bytes: 67,
      ext: "png",
    };
    render(<App client={client} store={new SnapshotStore(client)} surface="main" />);
    await screen.findByRole("heading", { name: "Now" });
    await openInbox(user);
    const channels = screen.getByRole("group", { name: "Channels" });
    const alphaPill = within(channels).getByRole("button", { name: "# alpha" });
    const betaPill = within(channels).getByRole("button", { name: "# beta" });
    expect(within(channels).getByRole("button", { name: "All" }).querySelector(".av")).toBeNull();
    await waitFor(() => expect(alphaPill.querySelector(".av.sm img.av-img")).not.toBeNull());
    expect(betaPill.querySelector(".av.sm svg")).not.toBeNull();
    expect(betaPill.querySelector("img")).toBeNull();

    const acked = document.querySelector<HTMLElement>(`.tc[data-thread="${ids.acked}"]`)!;
    const badge = within(acked).getByRole("button", { name: "# alpha" });
    await waitFor(() => expect(badge.querySelector(".av.sm img.av-img")).not.toBeNull());
    const replied = document.querySelector<HTMLElement>(`.tc[data-thread="${ids.replied}"]`)!;
    expect(within(replied).getByRole("button", { name: "# beta" }).querySelector(".av.sm svg")).not.toBeNull();
  });

  it("shows cards newest first with #project, @step, reactions, replies and an inline reply box", async () => {
    const user = userEvent.setup();
    const { client, ids } = await setup();
    await openInbox(user);
    const cards = () => [...document.querySelectorAll<HTMLElement>(".tc")];
    expect(cards().map((card) => card.dataset.thread)).toEqual([ids.replied, ids.acked]);
    const channels = screen.getByRole("group", { name: "Channels" });
    expect(within(channels).getByRole("button", { name: "All" })).toHaveAttribute("aria-pressed", "true");
    expect(within(channels).getByRole("button", { name: "# beta" })).toHaveAttribute("data-unread", "true");
    expect(screen.queryByRole("combobox", { name: "Project filter" })).toBeNull();

    const [replied, acked] = cards() as [HTMLElement, HTMLElement];
    expect(within(acked).getByRole("button", { name: "# alpha" })).toBeInTheDocument();
    expect(within(acked).getByRole("button", { name: "Open step CLI ask" })).toBeInTheDocument();
    expect(within(acked).getByRole("button", { name: /^👍\s?1$/u })).toHaveAttribute("data-agent", "true");
    expect(within(acked).getByRole("button", { name: "Resolve" })).toBeInTheDocument();
    expect(replied).toHaveAttribute("data-unread", "true");
    expect(within(replied).getByRole("article", { name: "Antigravity" })).toHaveTextContent("Done, 2x now");

    const box = within(replied).getByRole("textbox", { name: "Reply…" });
    await user.click(box);
    await user.type(box, "Thanks");
    await user.click(within(replied).getByRole("button", { name: /^Reply/ }));
    expect(lastCall(client, "mail_post")).toMatchObject({ project: "beta", thread_id: ids.replied, body: "Thanks" });
    await waitFor(() => expect(within(cards()[0]!).getAllByRole("article", { name: "You" })).toHaveLength(2));

    await user.click(screen.getByRole("button", { name: "Resolved" }));
    const resolved = cards()[0]!;
    expect(resolved.dataset.thread).toBe(ids.resolved);
    expect(within(resolved).getByText("✅ Resolved")).toHaveClass("mb-pill", "ok");
    expect(within(resolved).getByRole("button", { name: "Reopen" })).toBeInTheDocument();
  });

  it("folds older middle replies behind Show N earlier replies", async () => {
    const client = new FakeClient(makeSnapshot());
    const thread = post(client, { project: "alpha", body: "Long one" }).thread_id;
    for (const minute of [51, 52, 53, 54]) addReply(client, "alpha", thread, `Reply ${minute}`, minute);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const card = document.querySelector<HTMLElement>(".tc")!;
    const replies = () => card.querySelectorAll(".tc-replies .smsg");
    expect(replies()).toHaveLength(2);
    expect(card).toHaveTextContent("Reply 54");
    expect(card).not.toHaveTextContent("Reply 51");
    await userEvent.setup().click(within(card).getByRole("button", { name: "Show 2 earlier replies" }));
    expect(replies()).toHaveLength(4);
  });

  it("scopes the feed to a channel pill and posts from the quick message bar", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const channel = screen.getByRole("button", { name: "Channel" });
    await user.click(channel);
    await user.click(within(screen.getByRole("listbox", { name: "Channel" })).getByRole("button", { name: /gamma/ }));
    expect(screen.getByRole("textbox", { name: "Message #gamma…" })).toBeInTheDocument();

    await user.click(within(screen.getByRole("group", { name: "Channels" })).getByRole("button", { name: "# beta" }));
    expect([...document.querySelectorAll<HTMLElement>(".tc")].map((card) => card.dataset.thread)).toEqual([ids.replied]);
    expect(screen.queryByRole("button", { name: "Channel" })).toBeNull();
    await user.type(screen.getByRole("textbox", { name: "Message #beta…" }), "Quick note{Meta>}{Enter}{/Meta}");
    const sent = lastCall(client, "mail_post")!;
    expect(sent).toMatchObject({ project: "beta", body: "Quick note" });
    expect(sent).not.toHaveProperty("thread_id");
    await waitFor(() => expect(document.querySelectorAll(".tc")).toHaveLength(2));
    expect(document.querySelector('.tc[data-current="true"]')).toHaveTextContent("Quick note");
  });

  it("opens a card's project on its Threads tab", async () => {
    const user = userEvent.setup();
    await setup(["acked"]);
    await openInbox(user);
    await user.click(within(document.querySelector<HTMLElement>(".tc")!).getByRole("button", { name: "# alpha" }));
    await screen.findByRole("heading", { name: "alpha", level: 2 });
    expect(screen.getByRole("tab", { name: /^Threads/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("textbox", { name: "Message #alpha…" })).toBeInTheDocument();
  });
});

describe("ImageAnnotator", () => {
  it("draws a circle and an arrow, undoes, and returns the flattened PNG with its shapes", async () => {
    const drawn = mockCanvas();
    const onApply = vi.fn();
    const onCancel = vi.fn();
    render(<ImageAnnotator src={`data:image/png;base64,${PNG}`} onApply={onApply} onCancel={onCancel} />);
    loadAnnotatorImage(3200, 1600);
    const canvas = screen.getByLabelText("Image to mark up") as HTMLCanvasElement;
    expect(canvas.width).toBe(2400);
    expect(canvas.height).toBe(1200);

    expect(screen.getByRole("button", { name: "Pen" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("button", { name: "Red" })).toHaveAttribute("aria-pressed", "true");
    drag(canvas, [10, 10], [40, 40]);
    await userEvent.setup().click(screen.getByRole("button", { name: "Circle" }));
    drag(canvas, [50, 50], [120, 90]);
    await userEvent.setup().click(screen.getByRole("button", { name: "Arrow" }));
    await userEvent.setup().click(screen.getByRole("button", { name: "Cyan" }));
    drag(canvas, [200, 200], [130, 100]);
    expect(drawn).toContain("ellipse");
    expect(drawn).toContain("quadraticCurveTo");

    fireEvent.keyDown(screen.getByRole("dialog"), { key: "z", metaKey: true });
    await userEvent.setup().click(screen.getByRole("button", { name: "Arrow" }));
    drag(canvas, [200, 200], [130, 100]);

    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Enter", metaKey: true });
    expect(onApply).toHaveBeenCalledTimes(1);
    const { dataUrl, shapes } = onApply.mock.calls[0]![0] as { dataUrl: string; shapes: { kind: string; color: string }[] };
    expect(dataUrl).toBe("data:image/png;base64,QU5OT1RBVEVE");
    expect(shapes.map((shape) => shape.kind)).toEqual(["freehand", "ellipse", "arrow"]);
    expect(shapes[0]!.color).toBe("#ef4444");
    expect(shapes[2]!.color).toBe("#06b6d4");
    expect(onCancel).not.toHaveBeenCalled();
  });

  it("places a text label, clears, and cancels on Escape", async () => {
    mockCanvas();
    const user = userEvent.setup();
    const onApply = vi.fn();
    const onCancel = vi.fn();
    render(<ImageAnnotator src={`data:image/png;base64,${PNG}`} onApply={onApply} onCancel={onCancel} />);
    loadAnnotatorImage();
    const canvas = screen.getByLabelText("Image to mark up");
    await user.click(screen.getByRole("button", { name: "Text" }));
    fireEvent.pointerDown(canvas, { button: 0, pointerId: 1, clientX: 30, clientY: 30 });
    const label = await screen.findByRole("textbox", { name: "Label text" });
    await user.type(label, "Too big{Enter}");
    expect(screen.queryByRole("textbox", { name: "Label text" })).toBeNull();
    expect(screen.getByRole("button", { name: "Undo" })).toBeEnabled();
    await user.click(screen.getByRole("button", { name: "Clear all" }));
    expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(onApply).not.toHaveBeenCalled();
  });

  it("annotates a draft image from the composer, sends the markup and reopens on the original", async () => {
    mockCanvas();
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} />);
    const file = new File([new Uint8Array([255, 216, 255])], "shot.jpg", { type: "image/jpeg" });
    fireEvent.change(screen.getByTestId("mail-file"), { target: { files: [file] } });
    const thumb = await screen.findByRole("img", { name: "Image 1" });
    const original = thumb.getAttribute("src");
    expect(original).toMatch(/^data:image\/jpeg;base64,/);

    await user.click(screen.getByRole("button", { name: "Annotate image 1" }));
    loadAnnotatorImage();
    drag(screen.getByLabelText("Image to mark up"), [10, 10], [60, 60]);
    await user.click(screen.getByRole("button", { name: /^Done/ }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByRole("img", { name: "Image 1" })).toHaveAttribute("src", "data:image/png;base64,QU5OT1RBVEVE");

    await user.click(screen.getByRole("button", { name: "Annotate image 1" }));
    const stage = document.querySelector<HTMLImageElement>(".ann-stage img")!;
    expect(stage.getAttribute("src")).toBe(original);
    loadAnnotatorImage();
    expect(screen.getByRole("button", { name: "Undo" })).toBeEnabled();
    await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Cancel" }));

    await user.type(screen.getByRole("textbox", { name: "Message #alpha…" }), "Circled");
    await user.click(screen.getByRole("button", { name: /^Send/ }));
    const images = lastCall(client, "mail_post")!.images as { data_base64: string; ext: string }[];
    expect(images).toEqual([{ data_base64: "QU5OT1RBVEVE", ext: "png" }]);
  });
});

describe("Start thread from a step", () => {
  it("opens the channel with the step linked and the box focused, and sends it with the node", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const project: ProjectState = client.snapshot.state.projects.alpha!;
    const open = vi.fn();
    render(
      <ClientContext.Provider value={client}>
        <InboxNavContext.Provider value={open}>
          <StepInspector
            project={project}
            feature={project.features["core/one"]!}
            anchor={EVALUATED_AT}
            canMutate
            onClose={vi.fn()}
            onSelectNode={vi.fn()}
          />
        </InboxNavContext.Provider>
      </ClientContext.Provider>,
    );
    await user.click(screen.getByRole("button", { name: "Start thread" }));
    expect(open).toHaveBeenCalledWith({ project: "alpha", composeNode: "core/one" });
    cleanup();

    render(<Harness client={client} initial={{ kind: "inbox", ...(open.mock.calls[0]![0] as object) }} />);
    expect(document.querySelector('.cc-tag.step[data-linked="true"]')).toHaveTextContent("CLI ask");
    const box = screen.getByRole("textbox", { name: "Message #alpha…" });
    expect(box).toHaveFocus();
    await user.type(box, "This step looks off{Meta>}{Enter}{/Meta}");
    expect(lastCall(client, "mail_post")).toMatchObject({ project: "alpha", node: "core/one", body: "This step looks off" });
    await waitFor(() => expect(document.querySelector('.cc-tag.step[data-linked="true"]')).toBeNull());
    const [thread] = channelIds();
    expect(within(channelMessage(thread!)).getByRole("button", { name: "Open step CLI ask" })).toBeInTheDocument();
  });

  it("clears a linked step with ×", async () => {
    const user = userEvent.setup();
    const { client } = renderChannel([], "alpha", { composeNode: "core/one" });
    await user.click(screen.getByRole("button", { name: "Unlink step" }));
    expect(document.querySelector('.cc-tag.step[data-linked="true"]')).toBeNull();
    await user.type(screen.getByRole("textbox", { name: "Message #alpha…" }), "No step{Meta>}{Enter}{/Meta}");
    expect(lastCall(client, "mail_post")).not.toHaveProperty("node");
  });

  it("switches to the project's Threads tab without leaving the project", async () => {
    const user = userEvent.setup();
    const { ids } = await setup(["acked"]);
    await user.click(screen.getAllByRole("button", { name: /alpha/ }).find((button) => button.dataset.row === "project:alpha")!);
    await screen.findByRole("heading", { name: "alpha", level: 2 });
    await user.click(screen.getByRole("tab", { name: /^Threads/ }));
    expect(screen.getByRole("tab", { name: /^Threads/ })).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("heading", { name: "alpha", level: 2 })).toBeInTheDocument();
    expect(screen.queryByRole("group", { name: "Channels" })).toBeNull();
    expect(channelIds()).toEqual([ids.acked]);
    expect(screen.getByRole("textbox", { name: "Message #alpha…" })).toBeInTheDocument();

    await user.click(within(channelMessage(ids.acked!)).getByRole("button", { name: "Reply in thread" }));
    act(() => (document.activeElement as HTMLElement | null)?.blur());
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.queryByRole("complementary", { name: "Thread" })).toBeNull();
    expect(screen.getByRole("heading", { name: "alpha", level: 2 })).toBeInTheDocument();
    expect(screen.getByRole("tab", { name: /^Threads/ })).toHaveAttribute("aria-selected", "true");
  });

  it("fills the pane under one compact bar: identity, tabs and filters, no project hero", async () => {
    const user = userEvent.setup();
    const { ids } = await setup(["acked"]);
    await user.click(screen.getAllByRole("button", { name: /alpha/ }).find((button) => button.dataset.row === "project:alpha")!);
    await screen.findByRole("heading", { name: "alpha", level: 2 });
    expect(document.querySelector(".phead")).not.toBeNull();
    expect(screen.getByRole("button", { name: /Archive/ })).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: /^Threads/ }));
    const view = document.querySelector<HTMLElement>(".view.pthreads");
    expect(view).not.toBeNull();
    expect(document.querySelector(".phead")).toBeNull();
    expect(screen.queryByText("A fixture project")).toBeNull();
    expect(screen.queryAllByRole("button", { name: /^Archive$/ }).filter((button) => !button.classList.contains("mb-archive"))).toHaveLength(0);
    expect(view!.firstElementChild).toHaveClass("mb", "chan");
    expect(view!.firstElementChild).toHaveAttribute("data-bar", "project");

    const bars = document.querySelectorAll<HTMLElement>(".chan-h");
    expect(bars).toHaveLength(1);
    const bar = within(bars[0]!);
    expect(bar.getByRole("heading", { name: "alpha", level: 2 })).toBeInTheDocument();
    expect(screen.getAllByRole("heading", { name: "alpha" })).toHaveLength(1);
    expect(bar.getByRole("tablist", { name: "alpha" })).toBeInTheDocument();
    expect(bar.getByRole("tab", { name: /^Threads/ })).toHaveAttribute("aria-selected", "true");
    expect(bar.getByRole("group", { name: "Filter" })).toBeInTheDocument();

    await user.click(bar.getByRole("button", { name: "Resolved" }));
    expect(channelIds()).toEqual([]);
    await user.click(bar.getByRole("button", { name: "All" }));
    expect(channelIds()).toEqual([ids.acked]);

    await user.click(within(channelMessage(ids.acked!)).getByRole("button", { name: "Reply in thread" }));
    expect(drawer().closest(".chan-body")).not.toBeNull();
    expect(bars[0]!.contains(drawer())).toBe(false);

    await user.click(bar.getByRole("tab", { name: /^Radar/ }));
    expect(document.querySelector(".view.pthreads")).toBeNull();
    expect(document.querySelector(".phead")).not.toBeNull();
    expect(screen.getByRole("tab", { name: /^Radar/ })).toHaveAttribute("aria-selected", "true");
  });
});


describe("Inline #channel and @step tags & autocomplete", () => {
  it("suggests channels on `#` and switches the target #channel tag pill on Enter", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const box = screen.getByRole("textbox", { name: "Message #alpha…" });
    await user.type(box, "#ga");
    const list = screen.getByRole("listbox", { name: "Channels" });
    expect(within(list).getByRole("option", { selected: true })).toHaveTextContent("gamma");
    await user.keyboard("{Enter}");
    expect(screen.queryByRole("listbox", { name: "Channels" })).toBeNull();
    expect(screen.getByRole("button", { name: "Channel" })).toHaveTextContent("gamma");
    expect(screen.getByRole("textbox", { name: "Message #gamma…" })).toHaveValue("");
  });

  it("suggests steps on `@`, promotes leading pick to a removable tag chip, and removes it on Backspace at start", async () => {
    const user = userEvent.setup();
    renderChannel([], "alpha");
    const box = screen.getByRole("textbox", { name: "Message #alpha…" });
    await user.type(box, "@cli");
    const list = screen.getByRole("listbox", { name: "Steps" });
    expect(within(list).getByRole("option", { selected: true })).toHaveTextContent("CLI ask");
    await user.keyboard("{Enter}");
    expect(document.querySelector('.cc-tag.step[data-linked="true"]')).toHaveTextContent("CLI ask");
    expect(box).toHaveValue("");
    await user.keyboard("{Backspace}");
    expect(document.querySelector('.cc-tag.step[data-linked="true"]')).toBeNull();
  });

  it("highlights mid-sentence #channel and @step tags, deletes a tag atomically on Backspace, and renders clickable tags", async () => {
    const user = userEvent.setup();
    const onOpenProject = vi.fn();
    const onOpenStep = vi.fn();
    const { client } = renderChannel([], "alpha", {}, { onOpenProject, onOpenStep });
    const box = screen.getByRole("textbox", { name: "Message #alpha…" });

    await user.type(box, "请对比#be");
    expect(screen.getByRole("listbox", { name: "Channels" })).toBeInTheDocument();
    await user.keyboard("{Enter}");
    expect(box).toHaveValue("请对比#beta ");
    expect([...document.querySelectorAll(".mc-hl .mc-tag")].map((el) => el.textContent)).toEqual(["#beta"]);

    await user.keyboard("{Backspace}{Backspace}");
    expect(box).toHaveValue("请对比");

    await user.type(box, "#beta 和 @cli");
    await user.keyboard("{Enter}");
    expect(box).toHaveValue("请对比#beta 和 @core/one ");
    await user.keyboard("{Meta>}{Enter}{/Meta}");
    expect(lastCall(client, "mail_post")).toMatchObject({
      project: "alpha",
      node: "core/one",
      body: "请对比#beta 和 @core/one",
    });

    const [thread] = channelIds();
    const msg = channelMessage(thread!);
    await user.click(within(msg).getByRole("button", { name: "Open #beta" }));
    expect(onOpenProject).toHaveBeenCalledWith("beta");
    const stepTags = within(msg).getAllByRole("button", { name: "Open step CLI ask" });
    await user.click(stepTags[stepTags.length - 1]!);
    expect(onOpenStep).toHaveBeenCalledWith("alpha", "core/one");
  });

  it("dismisses autocomplete on Escape without closing the Thread drawer", async () => {
    const user = userEvent.setup();
    const { ids } = renderChannel(["acked"], "alpha");
    await user.click(within(channelMessage(ids.acked!)).getByRole("button", { name: "Reply in thread" }));
    const pane = screen.getByRole("complementary", { name: "Thread" });
    const replyBox = within(pane).getByRole("textbox", { name: "Reply in thread…" });
    await user.type(replyBox, "#");
    expect(within(pane).getByRole("listbox", { name: "Channels" })).toBeInTheDocument();
    await user.keyboard("{Escape}");
    expect(within(pane).queryByRole("listbox", { name: "Channels" })).toBeNull();
    expect(screen.getByRole("complementary", { name: "Thread" })).toBeInTheDocument();
  });

  it("ignores emails, URLs, and unknown #numbers when parsing body tags", () => {
    const snapshot = makeSnapshot();
    const project = snapshot.state.projects["alpha"]!;
    const segs = parseBodyTags("email a@core/one.com url https://x.test/#alpha issue #999 valid #beta", project, snapshot);
    expect(segs.filter((seg) => seg.kind !== "text")).toEqual([
      expect.objectContaining({ kind: "project", slug: "beta", raw: "#beta" }),
    ]);
  });
});

describe("tray Threads", () => {
  it("asks the main window to open Threads", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    seed(client, ["replied"]);
    const store = new SnapshotStore(client);
    render(<App client={client} store={store} surface="popover" />);
    const button = await screen.findByRole("button", { name: /^Threads · Unread: 1/ });
    await user.click(button);
    expect(client.calls.find((call) => call.command === "show_main")?.request).toEqual({ view: "inbox" });
  });

  it("opens Threads when the tray navigates the main window there", async () => {
    const { client } = await setup(["acked"]);
    act(() => client.emit("agendar://navigate", { view: "inbox" }));
    expect(await screen.findByRole("heading", { name: "Threads", level: 1 })).toBeInTheDocument();
  });
});

describe("Threads artifacts (reports, diffs, evidence)", () => {
  it("renders report, expandable diff, and pulse evidence artifacts on a message", async () => {
    const user = userEvent.setup();
    const reportSha = "11".repeat(32);
    const diffSha = "22".repeat(32);
    const { client, ids } = renderChannel(["acked"], "alpha");
    client.reports.set(reportSha, {
      mime: "text/markdown",
      sha256: reportSha,
      text: "# Release Audit\n\nAll gates verified.",
    });
    client.reports.set(diffSha, {
      mime: "text/plain",
      sha256: diffSha,
      text: [
        "diff --git a/src/mail.rs b/src/mail.rs",
        "--- a/src/mail.rs",
        "+++ b/src/mail.rs",
        "@@ -1,2 +1,3 @@",
        "-let old = 1;",
        "+let next = 2;",
        "+let extra = 3;",
      ].join("\n"),
    });

    const state = client.snapshot.state.projects.alpha!;
    state.mail![ids.acked!]!.messages[0]!.artifacts = [
      { kind: "file", name: "budget.xlsx", blob: { host: "h1", sha256: "33".repeat(32), ext: "bin", bytes: 123 } },
      {
        kind: "report",
        report_id: "01J00000000000000000000R99",
        title: "Release Audit",
        summary: "Verified layout and checks",
        report_kind: "finding",
        domain: "code",
        blob: { host: "h1", sha256: reportSha, ext: "md", bytes: 42 },
      },
      {
        kind: "diff",
        title: "Core mail patch",
        blob: { host: "h1", sha256: diffSha, ext: "txt", bytes: 120 },
        files: 1,
        added: 2,
        removed: 1,
      },
      {
        kind: "evidence",
        item: { kind: "check", label: "cargo test", passed: true, summary: "12/12" },
      },
      {
        kind: "evidence",
        item: { kind: "ref", ref_kind: "commit", value: "a487411000", label: "agendar" },
      },
    ];

    cleanup();
    const { container } = render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    const msg = container.querySelector<HTMLElement>(`li[data-thread="${ids.acked}"]`)!;

    expect(within(msg).getByText("cargo test")).toBeInTheDocument();
    expect(within(msg).getByText("agendar")).toBeInTheDocument();

    await user.click(within(msg).getByRole("button", { name: "budget.xlsx" }));
    expect(lastCall(client, "mail_file")).toMatchObject({ action: "open", name: "budget.xlsx", project: "alpha" });
    const reportRow = within(msg).getByText("Release Audit").closest<HTMLElement>(".ma-file-row")!;
    await user.click(within(reportRow).getByRole("button", { name: /Finder|containing folder/ }));
    expect(lastCall(client, "mail_file")).toMatchObject({ action: "reveal", blob: { sha256: reportSha } });

    await user.click(within(msg).getByRole("button", { name: "Open report: Release Audit" }));
    const dialog = await screen.findByRole("dialog", { name: "Report: Release Audit" });
    expect(await within(dialog).findByText(/All gates verified/)).toBeInTheDocument();
    await user.click(within(dialog).getByRole("button", { name: "Close the report" }));
    expect(screen.queryByRole("dialog", { name: "Report: Release Audit" })).toBeNull();

    const diffBtn = within(msg).getByRole("button", { name: "Toggle diff: Core mail patch" });
    expect(diffBtn).toHaveAttribute("aria-expanded", "false");
    expect(within(msg).getByText("+2")).toBeInTheDocument();
    expect(within(msg).getByText("-1")).toBeInTheDocument();
    await user.click(diffBtn);
    expect(diffBtn).toHaveAttribute("aria-expanded", "true");
    expect(await within(msg).findByText("mail.rs")).toBeInTheDocument();
    expect(within(msg).getByText("+let next = 2;")).toBeInTheDocument();
    expect(within(msg).getByText("-let old = 1;")).toBeInTheDocument();
  });

  it("opens one viewer across every image of the thread, evidence and attachments, in reading order", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked"]);
    const state = client.snapshot.state.projects.alpha!;
    const thread = state.mail![ids.acked!]!;
    const blob = (n: number) => ({ host: "h1", sha256: String(n).repeat(64), ext: "png", bytes: 10 });
    for (const n of [3, 4, 5]) {
      client.reports.set(blob(n).sha256, { mime: "image/png", media_token: `token-${n}`, sha256: blob(n).sha256 });
    }
    thread.messages[0]!.artifacts = [{ kind: "evidence", item: { kind: "image", blob: blob(3), alt: "Before fix" } }];
    thread.messages.push({
      id: "01J00000000000000000000R07",
      author: AGY,
      body: "Fixed",
      created_at: "2026-02-10T14:59:30.000Z",
      artifacts: [
        { kind: "evidence", item: { kind: "check", label: "cargo test", passed: true } },
        { kind: "evidence", item: { kind: "image", blob: blob(4), alt: "After fix" } },
      ],
      attachments: [{ blob: blob(5), caption: "Header close-up" }],
    });
    settle(state);
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    const counter = () => within(screen.getByRole("dialog")).getByText(/^\d+ \/ \d+$/).textContent;

    const parent = channelMessage(ids.acked!);
    await user.click(within(parent).getByRole("button", { name: "Open image 1" }));
    expect(screen.getByRole("dialog")).toHaveAccessibleName("Image 1");
    expect(counter()).toBe("2 / 4");
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("dialog")).toHaveAccessibleName("After fix");
    expect(counter()).toBe("3 / 4");
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("dialog")).toHaveAccessibleName("Header close-up");
    expect(counter()).toBe("4 / 4");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    await user.click(await within(parent).findByRole("button", { name: "Open image Before fix" }));
    expect(screen.getByRole("dialog")).toHaveAccessibleName("Before fix");
    expect(counter()).toBe("1 / 4");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

    await user.click(within(parent).getByRole("button", { name: "Reply in thread" }));
    const reply = within(drawer()).getByRole("article", { name: "Antigravity" });
    await user.click(await within(reply).findByRole("button", { name: "Open image After fix" }));
    expect(counter()).toBe("3 / 4");
    await user.keyboard("{ArrowLeft}{ArrowLeft}");
    expect(screen.getByRole("dialog", { name: "Before fix" })).toBeInTheDocument();
  });

  it("attaches a project report from the composer, allows sending without prose, and removes chip via Backspace", async () => {
    const user = userEvent.setup();
    const snapshot = makeSnapshot();
    const reportId = "01J00000000000000000000RP1";
    snapshot.state.projects.alpha!.reports = [
      {
        id: reportId,
        title: "UX Deep Audit",
        summary: "Complete visual review",
        report: { host: "h1", sha256: "33".repeat(32), ext: "md", bytes: 90 },
        kind: "proposal",
        domain: "ux",
        ts: "2026-02-10T14:55:00.000Z",
        session: "01J00000000000000000000AGY",
        harness: "agy",
      },
    ];
    const client = new FakeClient(snapshot);
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);

    const sendBtn = screen.getByRole("button", { name: /^Send/ });
    expect(sendBtn).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "Attach report" }));
    const menu = screen.getByRole("listbox", { name: "Project reports" });
    await user.click(within(menu).getByRole("button", { name: /UX Deep Audit/ }));
    expect(document.querySelector(`.cc-tag.report[data-report="${reportId}"]`)).toHaveTextContent("UX Deep Audit");
    expect(sendBtn).toBeEnabled();

    const box = screen.getByRole("textbox", { name: "Message #alpha…" });
    await user.click(box);
    await user.keyboard("{Backspace}");
    expect(document.querySelector(`.cc-tag.report[data-report="${reportId}"]`)).toBeNull();
    expect(sendBtn).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "Attach report" }));
    await user.click(within(screen.getByRole("listbox", { name: "Project reports" })).getByRole("button", { name: /UX Deep Audit/ }));
    await user.click(sendBtn);
    expect(lastCall(client, "mail_post")).toMatchObject({
      project: "alpha",
      body: "",
      report_ids: [reportId],
    });
    expect(await screen.findByRole("button", { name: "Open report: UX Deep Audit" })).toBeInTheDocument();
  });
});

function agentSays(client: FakeClient, project: string, threadId: string, body: string, minute: number) {
  addReply(client, project, threadId, body, minute);
}

describe("Slack-style unread replies", () => {
  it("marks an unread card with a 6px amber dot and a New line, never the left amber border", async () => {
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked", "replied"]);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const card = (id: string) => document.querySelector<HTMLElement>(`.tc[data-thread="${id}"]`)!;

    const replied = card(ids.replied!);
    expect(replied).toHaveAttribute("data-unread", "true");
    const header = replied.querySelector<HTMLElement>(".tc-h")!;
    expect(within(header).getByRole("img", { name: "Unread replies" })).toHaveClass("tc-dot");
    const line = within(replied).getByRole("separator", { name: "New replies" });
    expect(line).toHaveTextContent(/^New$/);
    expect(line.tagName).toBe("LI");
    expect(line.nextElementSibling).toHaveTextContent("Done, 2x now");

    expect(within(card(ids.acked!)).queryByRole("img", { name: "Unread replies" })).toBeNull();
    expect(within(card(ids.acked!)).queryByRole("separator", { name: "New replies" })).toBeNull();

    expect(mailboxCss).not.toMatch(/inset 3px 0 0 var\(--amber\)/);
    expect(mailboxCss).toMatch(/\.tc-dot \{[^}]*width: 6px;[^}]*height: 6px;[^}]*background: var\(--amber\);/);
    expect(mailboxCss).toMatch(/\.mb-new::before \{[^}]*color-mix\(in srgb, var\(--amber\) 45%, transparent\)/);
  });

  it("puts the New line above the first unread reply, or the first visible one when it is folded", async () => {
    const client = new FakeClient(makeSnapshot());
    const thread = post(client, { project: "alpha", body: "Please check" }).thread_id;
    for (const minute of [51, 52, 53, 54]) agentSays(client, "alpha", thread, `Reply ${minute}`, minute);
    const state = client.snapshot.state.projects.alpha!.mail![thread]!;
    expect(state.needs_human_read).toBe(true);
    expect(firstUnreadIndex(state)).toBe(1);

    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const card = document.querySelector<HTMLElement>(".tc")!;
    let line = within(card).getByRole("separator", { name: "New replies" });
    expect(line.nextElementSibling).toHaveTextContent("Reply 53");
    await userEvent.setup().click(within(card).getByRole("button", { name: "Show 2 earlier replies" }));
    line = within(card).getByRole("separator", { name: "New replies" });
    expect(line.nextElementSibling).toHaveTextContent("Reply 51");
  });

  it("starts unread after the latest message the human wrote or reacted to", () => {
    const client = new FakeClient(makeSnapshot());
    const thread = post(client, { project: "alpha", body: "Please check" }).thread_id;
    for (const minute of [51, 52, 53]) agentSays(client, "alpha", thread, `Reply ${minute}`, minute);
    const state = client.snapshot.state.projects.alpha!.mail![thread]!;
    state.messages[2]!.reactions = [{ emoji: "👀", actor: { role: "human" }, at: "2026-02-10T14:55:00.000Z" }];
    delete state.first_unread_message_id;
    expect(firstUnreadIndex(state)).toBe(3);
    expect(newLineAt(state, [0, 3])).toBe(3);
    expect(newLineAt(state, [0, 1, 2])).toBe(-1);
    state.needs_human_read = false;
    expect(firstUnreadIndex(state)).toBe(-1);
  });
});

describe("Message hover toolbar", () => {
  it("offers one emoji button that opens the reaction palette, with no separate 👍", async () => {
    const user = userEvent.setup();
    const { client, ids } = renderChannel(["replied"], "beta");
    const message = channelMessage(ids.replied!);
    const toolbar = within(message).getByRole("toolbar", { name: "Message actions" });
    const emoji = within(toolbar).getAllByRole("button").filter((button) => button.querySelector(".lucide-smile-plus"));
    expect(emoji).toHaveLength(1);
    expect(within(toolbar).queryByRole("button", { name: "React 👍" })).toBeNull();
    expect(toolbar).not.toHaveTextContent("👍");

    await user.click(within(toolbar).getByRole("button", { name: "Add reaction" }));
    expect(within(toolbar).getByRole("button", { name: "Add reaction" })).toHaveAttribute("aria-expanded", "true");
    const palette = within(message).getByRole("group", { name: "Add reaction" });
    expect(within(palette).getAllByRole("button").map((button) => button.textContent)).toEqual(["👍", "👀", "✅"]);
    await user.click(within(palette).getByRole("button", { name: "React 👍" }));
    expect(lastCall(client, "mail_react")).toMatchObject({ project: "beta", thread_id: ids.replied, emoji: "👍" });
  });
});

describe("Threads Markdown", () => {
  it("parses blocks: headings, nested lists, quotes, fences and rules", () => {
    const blocks = parseMarkdown(
      [
        "## Plan",
        "1. **First** step",
        "   - nested",
        "2. Second",
        "",
        "> quoted",
        "",
        "```ts",
        "const a = **b**;",
        "```",
        "---",
        "tail line one",
        "line two",
      ].join("\n"),
    );
    expect(blocks.map((block) => block.kind)).toEqual(["h", "ol", "quote", "code", "hr", "p"]);
    const list = blocks[1] as Extract<(typeof blocks)[number], { kind: "ol" }>;
    expect(list.items).toHaveLength(2);
    expect(list.items[0]!.children[0]).toMatchObject({ kind: "ul", items: [{ text: "nested" }] });
    expect(blocks[3]).toEqual({ kind: "code", line: 8, lang: "ts", text: "const a = **b**;" });
    expect(blocks[5]).toEqual({ kind: "p", line: 12, text: "tail line one\nline two" });
  });

  it("parses inline emphasis without breaking snake_case, and only https links", () => {
    expect(parseInline("call mail_post and needs_you_now")).toEqual([
      { kind: "text", text: "call mail_post and needs_you_now" },
    ]);
    expect(parseInline("**bold** *it* _also_ ~~gone~~ `x*y*z`")).toEqual([
      { kind: "strong", children: [{ kind: "text", text: "bold" }] },
      { kind: "text", text: " " },
      { kind: "em", children: [{ kind: "text", text: "it" }] },
      { kind: "text", text: " " },
      { kind: "em", children: [{ kind: "text", text: "also" }] },
      { kind: "text", text: " " },
      { kind: "del", children: [{ kind: "text", text: "gone" }] },
      { kind: "text", text: " " },
      { kind: "code", text: "x*y*z" },
    ]);
    expect(parseInline("2 * 3 * 4")).toEqual([{ kind: "text", text: "2 * 3 * 4" }]);
    expect(parseInline("see https://example.com/a_(b).")).toEqual([
      { kind: "text", text: "see " },
      { kind: "link", href: "https://example.com/a_(b)", children: [{ kind: "text", text: "https://example.com/a_(b)" }] },
      { kind: "text", text: "." },
    ]);
    expect(parseInline("[x](javascript:alert(1)) [y](http://plain.test)")).toEqual([
      { kind: "text", text: "[x](javascript:alert(1)) [y](http://plain.test)" },
    ]);
  });

  it("renders an AI reply as escaped React nodes with clickable #project, @step and agendar:// pills outside code", async () => {
    const user = userEvent.setup();
    const onOpenStep = vi.fn();
    const onOpenProject = vi.fn();
    const onOpenDeepLink = vi.fn();
    const client = new FakeClient(makeSnapshot());
    const thread = post(client, { project: "alpha", body: "Proposal?" }).thread_id;
    agentSays(
      client,
      "alpha",
      thread,
      [
        "### Summary",
        "1. **提案走 Needs you 决策系统**: wire @core/one through `mail_post`",
        "2. Keep needs_you as is, see #beta",
        "",
        "- *quick* check: [the docs](https://docs.example.com/x) and https://example.com/y",
        "- unsafe [click](javascript:alert(1)) <img src=x onerror=alert(1)>",
        "",
        `> Decide in agendar://ask/${ASK_ONE} — **@core/one** first`,
        "",
        "```rust",
        "let tag = \"@core/one #beta agendar://step/core/one\";",
        "```",
      ].join("\n"),
      55,
    );
    render(
      <Harness
        client={client}
        initial={{ kind: "inbox", project: "alpha" }}
        embedded={false}
        onOpenStep={onOpenStep}
        onOpenProject={onOpenProject}
        onOpenDeepLink={onOpenDeepLink}
      />,
    );
    const reply = within(document.querySelector<HTMLElement>(".tc-replies")!).getByRole("article", { name: "Antigravity" });
    const body = reply.querySelector<HTMLElement>(".sm-body.md")!;

    expect(within(body).getByRole("heading", { name: "Summary" })).toBeInTheDocument();
    const ordered = body.querySelector("ol")!;
    expect(ordered.querySelectorAll(":scope > li")).toHaveLength(2);
    expect(within(ordered).getByText("提案走 Needs you 决策系统").tagName).toBe("STRONG");
    expect(within(ordered).getByText("mail_post").tagName).toBe("CODE");
    expect(ordered).toHaveTextContent("Keep needs_you as is");
    expect(body).not.toHaveTextContent("**");
    expect(within(body).getByText("quick").tagName).toBe("EM");

    const docs = within(body).getByRole("link", { name: "the docs" });
    expect(docs).toHaveAttribute("href", "https://docs.example.com/x");
    expect(docs).toHaveAttribute("target", "_blank");
    expect(docs).toHaveAttribute("rel", "noopener noreferrer");
    expect(within(body).getByRole("link", { name: "https://example.com/y" })).toHaveAttribute("href", "https://example.com/y");
    expect(within(body).getAllByRole("link")).toHaveLength(2);
    expect(body).toHaveTextContent("[click](javascript:alert(1)) <img src=x onerror=alert(1)>");
    expect(body.querySelector("img")).toBeNull();

    await user.click(within(ordered).getByRole("button", { name: "Open step CLI ask" }));
    expect(onOpenStep).toHaveBeenCalledWith("alpha", "core/one");
    await user.click(within(ordered).getByRole("button", { name: "Open #beta" }));
    expect(onOpenProject).toHaveBeenCalledWith("beta");
    const quote = body.querySelector("blockquote")!;
    expect(within(quote).getByText("CLI ask", { exact: false }).closest("strong")).not.toBeNull();
    await user.click(within(quote).getByRole("button", { name: "Open How should answers reach idle agents?" }));
    expect(onOpenDeepLink).toHaveBeenCalledWith({ kind: "decision", project: "alpha", id: ASK_ONE });

    const pre = body.querySelector("pre.md-pre")!;
    expect(pre).toHaveAttribute("data-lang", "rust");
    expect(pre).toHaveTextContent('let tag = "@core/one #beta agendar://step/core/one";');
    expect(pre.querySelector("button")).toBeNull();
  });

  it("keeps a plain message plain", () => {
    const { ids } = renderChannel(["acked"], "alpha");
    const body = channelMessage(ids.acked!).querySelector(".sm-body")!;
    expect(body.querySelectorAll("p")).toHaveLength(1);
    expect(body).toHaveTextContent(/^The header overlaps the list$/);
  });
});

describe("agendar:// deep links", () => {
  it("parses ask, report, step and thread links into pills with live titles", () => {
    const snapshot = makeSnapshot();
    const alpha = snapshot.state.projects.alpha!;
    alpha.reports = [
      {
        id: "01J00000000000000000000RP7",
        title: "Latency audit",
        summary: "",
        report: { host: "h1", sha256: "44".repeat(32), ext: "md", bytes: 9 },
        ts: "2026-02-10T14:55:00.000Z",
        session: "01J00000000000000000000AGY",
        harness: "agy",
      },
    ];
    const text = `Ask agendar://ask/${ASK_ONE}, read agendar://report/alpha/01J00000000000000000000RP7 then agendar://step/beta/core/two.`;
    const links = parseBodyTags(text, alpha, snapshot).filter((segment) => segment.kind === "link");
    expect(links.map((segment) => segment.kind === "link" && [segment.target, segment.label])).toEqual([
      [{ kind: "decision", project: "alpha", id: ASK_ONE }, "How should answers reach idle agents?"],
      [{ kind: "report", project: "alpha", id: "01J00000000000000000000RP7" }, "Latency audit"],
      [{ kind: "step", project: "beta", node: "core/two" }, snapshot.state.projects.beta!.features["core/two"]?.title ?? "core/two"],
    ]);
    expect(parseBodyTags(text, alpha, snapshot).at(-1)).toEqual({ kind: "text", text: "." });
    expect(parseBodyTags("agendar://nope/1", alpha, snapshot)).toEqual([{ kind: "text", text: "agendar://nope/1" }]);
  });

  it("jumps from a Threads link to its Needs you card in the app", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const thread = post(client, { project: "alpha", body: "Where is the proposal?" }).thread_id;
    agentSays(client, "alpha", thread, `Filed it: agendar://ask/${ASK_ONE}`, 55);
    const store = new SnapshotStore(client);
    render(<App client={client} store={store} surface="main" />);
    await screen.findByRole("heading", { name: "Now" });
    await openInbox(user);
    expect(screen.queryByRole("heading", { name: "How should answers reach idle agents?" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Open How should answers reach idle agents?" }));
    expect(await screen.findByRole("heading", { name: "How should answers reach idle agents?" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Threads", level: 1 })).toBeNull();
  });

  it("opens a thread link in Threads even when the filter hides it", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["resolved"]);
    const thread = post(client, { project: "alpha", body: `Same as agendar://thread/gamma/${ids.resolved}` }).thread_id;
    const store = new SnapshotStore(client);
    render(<App client={client} store={store} surface="main" />);
    await screen.findByRole("heading", { name: "Now" });
    await openInbox(user);
    const card = document.querySelector<HTMLElement>(`.tc[data-thread="${thread}"]`)!;
    await user.click(within(card).getByRole("button", { name: "Open Old thing" }));
    await waitFor(() =>
      expect(document.querySelector(`.tc[data-thread="${ids.resolved}"]`)).toHaveAttribute("data-current", "true"),
    );
    expect(screen.getByRole("button", { name: "All", pressed: true })).toBeInTheDocument();
  });
});

describe("Decision artifact card", () => {
  function withDecision(client: FakeClient) {
    const thread = post(client, { project: "alpha", body: "", ask_ids: [ASK_ONE] });
    expect(thread.artifacts).toEqual([
      { kind: "decision", ask_id: ASK_ONE, question: "How should answers reach idle agents?" },
    ]);
    return thread.thread_id;
  }

  it("resolves ask_ids in the fixture and refuses an unknown one", () => {
    const client = new FakeClient(makeSnapshot());
    withDecision(client);
    const refused = client.mailbox.post(client.snapshot.state.projects.alpha, {
      project: "alpha",
      body: "x",
      ask_ids: ["01J0000000000000000000NOPE"],
    });
    expect(refused).toMatchObject({ refused: { code: "E_NOT_FOUND", field: "/ask_ids/0" } });
  });

  it("shows a waiting decision in amber with Review, and jumps to its Needs you card", async () => {
    const user = userEvent.setup();
    const onOpenDeepLink = vi.fn();
    const client = new FakeClient(makeSnapshot());
    withDecision(client);
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} onOpenDeepLink={onOpenDeepLink} />);
    const card = screen.getByRole("button", { name: "Review decision: How should answers reach idle agents?" });
    expect(card).toHaveClass("ma-card", "ma-decision");
    expect(card).toHaveAttribute("data-state", "open");
    expect(within(card).getByText("Needs you")).toHaveClass("ma-badge");
    expect(card).toHaveTextContent("Review");
    await user.click(card);
    expect(onOpenDeepLink).toHaveBeenCalledWith({ kind: "decision", project: "alpha", id: ASK_ONE });
  });

  it("shows an answered decision in green with the chosen option, and a withdrawn one muted", async () => {
    const user = userEvent.setup();
    const onOpenDeepLink = vi.fn();
    const client = new FakeClient(makeSnapshot());
    withDecision(client);
    const alpha = client.snapshot.state.projects.alpha!;
    const decision = alpha.decisions[ASK_ONE]!;
    const chose = decision.card.options[0]!;
    const receipt = "01J00000000000000000000RC1";
    decision.lifecycle = "answered";
    decision.effective_receipt = receipt;
    alpha.receipts[receipt] = {
      id: receipt,
      ask: ASK_ONE,
      node: decision.node,
      source: "human",
      chose,
      ruled_out: [],
      done_when: [],
      created_at: "2026-02-10T14:56:00.000Z",
    };
    client.snapshot.needs = client.snapshot.needs.filter((need) => need.source !== ASK_ONE);
    alpha.needs_you = [];

    const view = render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} onOpenDeepLink={onOpenDeepLink} />);
    const card = screen.getByRole("button", { name: "Open decision: How should answers reach idle agents?" });
    expect(card).toHaveAttribute("data-state", "answered");
    expect(within(card).getByText("Answered")).toHaveClass("ma-badge");
    expect(card).toHaveTextContent(`Chose ${chose.label}`);
    expect(card).not.toHaveTextContent("Review");
    await user.click(card);
    expect(onOpenDeepLink).toHaveBeenCalledWith({ kind: "decision", project: "alpha", id: ASK_ONE });

    view.unmount();
    decision.lifecycle = "withdrawn";
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} onOpenDeepLink={onOpenDeepLink} />);
    expect(screen.getByRole("button", { name: "Open decision: How should answers reach idle agents?" })).toHaveAttribute(
      "data-state",
      "withdrawn",
    );
    expect(screen.getByText("Withdrawn")).toHaveClass("ma-badge");
  });

  it("opens the Needs you card from the artifact inside the app", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    withDecision(client);
    const store = new SnapshotStore(client);
    render(<App client={client} store={store} surface="main" />);
    await screen.findByRole("heading", { name: "Now" });
    await openInbox(user);
    await user.click(screen.getByRole("button", { name: "Review decision: How should answers reach idle agents?" }));
    expect(await screen.findByRole("heading", { name: "How should answers reach idle agents?" })).toBeInTheDocument();
  });
});

describe("Report picker", () => {
  it("scrolls a long report list inside a bounded menu", () => {
    expect(mailboxCss).toMatch(
      /\.mc-report-menu \{[^}]*width: 320px;[^}]*max-width: min\(360px, calc\(100vw - 48px\)\);[^}]*max-height: 260px;[^}]*overflow-y: auto;[^}]*overscroll-behavior: contain;/,
    );
  });
});

describe("read is not resolved", () => {
  it("marks a thread read in the fixture without resolving or reordering it", () => {
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["replied"]);
    const beta = client.snapshot.state.projects.beta!;
    const thread = beta.mail![ids.replied!]!;
    const updated = thread.updated_at;
    expect(thread.first_unread_message_id).toBe("01J00000000000000000000R01");
    expect(beta.summary.mail_unread_replies).toBe(1);

    const first = client.mailbox.markRead(beta, { project: "beta", thread_id: thread.id });
    expect(first).toMatchObject({ already: false, event_id: expect.any(String) });
    expect(thread).toMatchObject({ status: "open", needs_human_read: false, human_read_up_to: "01J00000000000000000000R01" });
    expect(thread.updated_at).toBe(updated);
    expect(thread.first_unread_message_id).toBeUndefined();
    expect(beta.summary.mail_unread_replies).toBeUndefined();
    expect(beta.summary.mail_open).toBe(1);
    expect(client.mailbox.markRead(beta, { project: "beta", thread_id: thread.id })).toEqual({ event_id: null, already: true });
  });

  it("puts the New line where the host says the unread messages start", () => {
    const client = new FakeClient(makeSnapshot());
    const thread = post(client, { project: "alpha", body: "Please check" }).thread_id;
    for (const minute of [51, 52, 53]) agentSays(client, "alpha", thread, `Reply ${minute}`, minute);
    const state = client.snapshot.state.projects.alpha!.mail![thread]!;
    expect(firstUnreadIndex(state)).toBe(1);
    state.first_unread_message_id = "01J00000000000000000000R53";
    expect(firstUnreadIndex(state)).toBe(3);
    state.first_unread_message_id = "01J0000000000000000000GONE";
    expect(firstUnreadIndex(state)).toBe(1);
  });

  it("marks a thread read when its pane opens, once, keeping the New line for this visit", async () => {
    const { client, ids } = renderChannel(["replied"], "beta");
    await userEvent.setup().click(within(channelMessage(ids.replied!)).getByRole("button", { name: "Reply in thread" }));
    await waitFor(() => expect(lastCall(client, "mail_mark_read")).toBeDefined());
    expect(lastCall(client, "mail_mark_read")).toMatchObject({
      project: "beta",
      thread_id: ids.replied,
      read_up_to: "01J00000000000000000000R01",
    });
    const thread = client.snapshot.state.projects.beta!.mail![ids.replied!]!;
    await waitFor(() => expect(thread.needs_human_read).toBe(false));
    expect(thread.status).toBe("open");
    const line = within(drawer()).getByRole("separator", { name: "New replies" });
    expect(line.nextElementSibling).toHaveTextContent("Done, 2x now");
    expect(client.calls.filter((call) => call.command === "mail_mark_read")).toHaveLength(1);
  });

  it("lets an All Threads card be marked read without resolving it", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked", "replied"]);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const card = () => document.querySelector<HTMLElement>(`.tc[data-thread="${ids.replied}"]`)!;
    expect(document.querySelector(`.tc[data-thread="${ids.acked}"] .mb-mark-read`)).toBeNull();
    await user.click(within(card()).getByRole("button", { name: "Mark read" }));
    expect(lastCall(client, "mail_mark_read")).toMatchObject({ project: "beta", thread_id: ids.replied });
    await waitFor(() => expect(card()).not.toHaveAttribute("data-unread"));
    expect(within(card()).queryByRole("button", { name: "Mark read" })).toBeNull();
    expect(within(card()).queryByRole("separator", { name: "New replies" })).toBeNull();
    expect(within(card()).getByRole("button", { name: "Resolve" })).toBeInTheDocument();
    expect(lastCall(client, "mail_set_status")).toBeUndefined();
  });

  it("marks a card read from its unread dot and when its folded replies unfold", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const thread = post(client, { project: "alpha", body: "Please check" }).thread_id;
    for (const minute of [51, 52, 53, 54]) agentSays(client, "alpha", thread, `Reply ${minute}`, minute);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(screen.getByRole("button", { name: "Show 2 earlier replies" }));
    expect(lastCall(client, "mail_mark_read")).toMatchObject({ project: "alpha", thread_id: thread, read_up_to: "01J00000000000000000000R54" });
    await waitFor(() => expect(document.querySelector(".tc")).not.toHaveAttribute("data-unread"));
    cleanup();

    agentSays(client, "alpha", thread, "Reply 55", 55);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(screen.getByRole("img", { name: "Unread replies" }));
    expect(lastCall(client, "mail_mark_read")).toMatchObject({ read_up_to: "01J00000000000000000000R55" });
    await waitFor(() => expect(screen.queryByRole("img", { name: "Unread replies" })).toBeNull());
  });
});

describe("thread pane width", () => {
  beforeEach(() => window.localStorage.clear());

  function grip(): HTMLElement {
    return screen.getByRole("separator", { name: "Thread pane width" });
  }
  function chanBody(): HTMLElement {
    return document.querySelector<HTMLElement>(".chan-body")!;
  }
  async function openPane() {
    const result = renderChannel(["replied"], "beta");
    await userEvent.setup().click(within(channelMessage(result.ids.replied!)).getByRole("button", { name: "Reply in thread" }));
    return result;
  }

  it("uses the adaptive CSS default until dragged, and keeps the channel at least 320px", () => {
    expect(mailboxCss).toMatch(
      /\.mb\.chan\[data-drawer="true"\] \.chan-body \{[^}]*grid-template-columns: minmax\(0, 1fr\) var\(--td-w, min\(clamp\(460px, 42%, 560px\), max\(360px, 100% - 320px\)\)\);/,
    );
    expect(mailboxCss).toMatch(/width: min\(var\(--td-w, 480px\), 92%\);/);
    expect(drawerDefault(1200)).toBe(504);
    expect(drawerDefault(700)).toBe(380);
    expect(clampDrawer(2000, 1400)).toBe(840);
    expect(clampDrawer(900, 1000)).toBe(680);
    expect(clampDrawer(100, 1000)).toBe(360);
    expect(clampDrawer(900, 500)).toBe(360);
  });

  it("drags from the left edge (left widens), clamps, remembers, and resets on double-click", async () => {
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
      left: 0, right: 1200, top: 0, bottom: 800, width: 1200, height: 800, x: 0, y: 0, toJSON: () => ({}),
    } as DOMRect);
    await openPane();
    expect(chanBody().style.getPropertyValue("--td-w")).toBe("");
    const handle = grip();
    expect(handle).toHaveAttribute("aria-orientation", "vertical");
    expect(handle).toHaveAttribute("tabindex", "0");

    fireEvent.pointerDown(handle, { button: 0, pointerId: 1, clientX: 696 });
    expect(chanBody()).toHaveAttribute("data-resizing", "true");
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 700 });
    expect(chanBody().style.getPropertyValue("--td-w")).toBe("500px");
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 100 });
    expect(chanBody().style.getPropertyValue("--td-w")).toBe("840px");
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 1150 });
    expect(chanBody().style.getPropertyValue("--td-w")).toBe("360px");
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 680 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: 680 });
    expect(chanBody()).not.toHaveAttribute("data-resizing");
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: 100 });
    expect(chanBody().style.getPropertyValue("--td-w")).toBe("520px");
    expect(window.localStorage.getItem(DRAWER_KEY)).toBe("520");

    cleanup();
    await openPane();
    expect(chanBody().style.getPropertyValue("--td-w")).toBe("520px");

    fireEvent.doubleClick(grip());
    expect(chanBody().style.getPropertyValue("--td-w")).toBe("");
    expect(window.localStorage.getItem(DRAWER_KEY)).toBeNull();
  });

  it("steps 16px with the arrow keys: left widens, right narrows", async () => {
    await openPane();
    fireEvent.keyDown(grip(), { key: "ArrowLeft" });
    expect(chanBody().style.getPropertyValue("--td-w")).toBe("520px");
    fireEvent.keyDown(grip(), { key: "ArrowRight" });
    fireEvent.keyDown(grip(), { key: "ArrowRight" });
    expect(chanBody().style.getPropertyValue("--td-w")).toBe("488px");
    expect(grip()).toHaveAttribute("aria-valuenow", "488");
  });
});

describe("channel and composer layout", () => {
  it("draws the Needs you count as the same rounded amber pill as a project row's, never red", () => {
    const styles = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../styles");
    const ux = readFileSync(path.join(styles, "ux-status.css"), "utf8");
    const layout = readFileSync(path.join(styles, "layout.css"), "utf8");
    const pill = ux.match(/\.side \.gh \.n\.on \{([^}]*)\}/)?.[1] ?? "";
    for (const rule of ["display: inline-flex;", "padding: 0 6px;", "min-width: 18px;", "height: 17px;", "border-radius: 999px;", "background: var(--amber);"]) {
      expect(pill).toContain(rule);
    }
    const row = ux.match(/\.prow2 \.pneed \{([^}]*)\}/)?.[1] ?? "";
    expect(row).toMatch(/background: color-mix\(in srgb, var\(--amber\) \d+%, transparent\);/);
    expect(row).toContain("color: var(--amber-ink);");
    expect(`${pill}${row}`).not.toMatch(/#e5484d|var\(--red\)/);
    const unread = mailboxCss.match(/\.inbox-pill\.unread \{([^}]*)\}/)?.[1] ?? "";
    expect(unread).not.toMatch(/--amber|--red/);
    expect(ux).toMatch(/\.side \.gh:has\(\.n\.on\) \{[^}]*align-items: center;/);
    expect(layout).toMatch(/@container side \(max-width: 150px\)[\s\S]*?\.gh \.n\.on \{[^}]*display: inline-flex;/);
  });

  it("starts a short channel at the top instead of sinking it to the message box", () => {
    expect(mailboxCss).not.toMatch(/\.chan-stream > :first-child \{[^}]*margin-top: auto/);
  });

  it("docks a project channel's message box and wake above the newest-first stream, like All Threads", () => {
    const client = new FakeClient(makeSnapshot());
    seed(client, ["acked"]);
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} />);
    const main = document.querySelector<HTMLElement>(".chan-main")!;
    const children = [...main.children].map((child) => child.className);
    expect(children).toEqual(["chan-foot", "chan-stream"]);
    const foot = main.querySelector(".chan-foot")!;
    expect(foot).toContainElement(screen.getByRole("textbox", { name: "Message #alpha…" }));
    expect(main.querySelector(".chan-stream .chan-foot, .chan-stream .mc")).toBeNull();
  });

  it("lays the channel out box first, stacked over the sticky day dividers, with the lists' content-visibility kept", () => {
    const main = mailboxCss.match(/\.chan-main \{([^}]*)\}/)?.[1] ?? "";
    expect(main).toContain("grid-template-rows: auto minmax(0, 1fr);");
    const foot = mailboxCss.match(/\n\.chan-foot \{([^}]*)\}/)?.[1] ?? "";
    expect(foot).toContain("position: relative;");
    const z = Number(foot.match(/z-index: (\d+);/)?.[1]);
    const divider = Number(mailboxCss.match(/\n\.chan-divider \{[^}]*z-index: (\d+);/)?.[1]);
    expect(z).toBeGreaterThan(divider);
    expect(foot).toContain("border-bottom: 1px solid var(--line);");
    expect(mailboxCss).toMatch(/\.chan-msgs > li \{[^}]*content-visibility: auto;/);
    expect(mailboxCss).toMatch(/\.tc \{[^}]*content-visibility: auto;/);
    expect(mailboxCss).not.toMatch(/(\.chan-msgs > li|\.tc):hover,\n[^{]*\{\s*content-visibility/);
    expect(mailboxCss).toMatch(/\.chan-msgs > li:focus-within,\n\.chan-msgs > li:has\(\.mc\) \{\s*content-visibility: visible;/);
    expect(mailboxCss).toMatch(/\.tc:focus-within,\n\.tc:has\(\.mc\) \{\s*content-visibility: visible;/);
    expect(mailboxCss).toMatch(/\.chan-msgs > li \.sm-tools \{\s*top: 2px;/);
    expect(mailboxCss).not.toMatch(/\.sm-summary \.ic \{[^}]*opacity: 0/);
    expect(mailboxCss).toMatch(/\.sm-summary > \.ic \{\s*opacity: 0;/);
    const hoverZ = Number(mailboxCss.match(/\.chan-msgs > li:hover,\n\.chan-msgs > li:focus-within \{[^}]*z-index: (\d+);/)?.[1]);
    expect(hoverZ).toBeGreaterThan(0);
    expect(hoverZ).toBeLessThan(divider);
  });

  it("shows a labelled Resolve / Reopen button directly on each project channel row header", async () => {
    const user = userEvent.setup();
    const { ids } = renderChannel(["acked"], "alpha");
    const row = channelMessage(ids.acked!);
    const header = row.querySelector<HTMLElement>(".sm-h")!;
    const resolveBtn = within(header).getByRole("button", { name: "Resolve" });
    expect(resolveBtn).toHaveTextContent("Resolve");
    const toolbar = within(row).getByRole("toolbar", { name: "Message actions" });
    expect(within(toolbar).queryByRole("button", { name: "Resolve" })).toBeNull();
    await user.click(resolveBtn);
    await waitFor(() => expect(within(header).getByRole("button", { name: "Reopen" })).toHaveTextContent("Reopen"));
  });

  it("opens a project channel box's menus downward, over the stream", async () => {
    const user = userEvent.setup();
    renderChannel(["acked"], "alpha");
    const foot = document.querySelector<HTMLElement>(".chan-foot")!;
    await user.click(within(foot).getByRole("button", { name: "Tag this thread" }));
    const picker = within(foot).getByRole("listbox", { name: "Tag this thread" });
    expect(picker).toHaveClass("cc-tag-menu", "cc-tagpick", "down");
    expect(picker).not.toHaveClass("up");
    await user.keyboard("{Escape}");
    const box = within(foot).getByRole("textbox", { name: "Message #alpha…" });
    await user.type(box, "#be");
    expect(within(foot).getByRole("listbox", { name: "Channels" })).toHaveClass("mc-suggest", "down");
    await user.keyboard("{Escape}");
    await user.clear(box);
    await user.type(box, "@cli");
    expect(within(foot).getByRole("listbox", { name: "Steps" })).toHaveClass("mc-suggest", "down");
  });

  it("never gives an inline @step highlight the bare step class (the step list's grid)", () => {
    const client = new FakeClient(makeSnapshot());
    render(
      <ClientContext.Provider value={client}>
        <MailComposer
          project="alpha"
          snapshot={client.snapshot}
          projectState={client.snapshot.state.projects.alpha}
          placeholder="Reply"
          submitLabel="Reply"
          canMutate
          initialBody="see #beta and @core/one now"
          onSubmit={async () => true}
        />
      </ClientContext.Provider>,
    );
    const marks = [...document.querySelectorAll<HTMLElement>(".mc-hl mark")];
    expect(marks.map((mark) => mark.className)).toEqual(
      expect.arrayContaining([expect.stringMatching(/^mc-tag mc-tag-proj$/), expect.stringMatching(/^mc-tag mc-tag-step$/)]),
    );
    for (const mark of marks) expect(mark.classList.contains("step")).toBe(false);
    expect(mailboxCss).toMatch(/\.mc-tag \{[^}]*display: inline;/);
    expect(mailboxCss).not.toMatch(/\.mc-tag\.step/);
  });
});

describe("Reading by looking (auto mark read when visible)", () => {
  class FakeObserver {
    static all = new Set<FakeObserver>();
    static shown = new Map<Element, boolean>();
    static inViewByDefault = true;
    readonly targets = new Set<Element>();
    readonly root = null;
    readonly rootMargin = "0px";
    readonly thresholds: number[];
    constructor(
      private readonly callback: IntersectionObserverCallback,
      options?: IntersectionObserverInit,
    ) {
      this.thresholds = [Number(options?.threshold ?? 0)];
      FakeObserver.all.add(this);
    }
    observe(target: Element) {
      this.targets.add(target);
      this.report(target, FakeObserver.shown.get(target) ?? FakeObserver.inViewByDefault);
    }
    unobserve(target: Element) {
      this.targets.delete(target);
    }
    disconnect() {
      this.targets.clear();
      FakeObserver.all.delete(this);
    }
    takeRecords(): IntersectionObserverEntry[] {
      return [];
    }
    report(target: Element, isIntersecting: boolean) {
      const entry = { target, isIntersecting, intersectionRatio: isIntersecting ? 1 : 0 } as IntersectionObserverEntry;
      this.callback([entry], this as unknown as IntersectionObserver);
    }
  }

  let pageState: DocumentVisibilityState = "visible";

  beforeEach(() => {
    FakeObserver.all.clear();
    FakeObserver.shown.clear();
    FakeObserver.inViewByDefault = true;
    pageState = "visible";
    vi.stubGlobal("IntersectionObserver", FakeObserver);
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => pageState });
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
    delete (document as { visibilityState?: unknown }).visibilityState;
  });

  function scroll(target: Element, inView: boolean) {
    FakeObserver.shown.set(target, inView);
    act(() => {
      for (const observer of [...FakeObserver.all]) if (observer.targets.has(target)) observer.report(target, inView);
    });
  }

  function setPage(state: DocumentVisibilityState) {
    pageState = state;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
  }

  async function wait(ms: number) {
    await act(async () => {
      await vi.advanceTimersByTimeAsync(ms);
    });
  }

  function marks(client: FakeClient) {
    return client.calls.filter((call) => call.command === "mail_mark_read").map((call) => call.request as Record<string, unknown>);
  }

  function renderAll() {
    const client = new FakeClient(makeSnapshot());
    const ids = seed(client, ["acked", "replied"]);
    const view = render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const card = () => document.querySelector<HTMLElement>(`.tc[data-thread="${ids.replied}"]`)!;
    const latest = () => card().querySelector<HTMLElement>(".tc-replies ol > li:last-child")!;
    const betaPill = () => within(screen.getByRole("group", { name: "Channels" })).getByRole("button", { name: "# beta" });
    return { client, ids, view, card, latest, betaPill };
  }

  it("marks a visible unread card read after a 600ms dwell, keeping the New line for this visit", async () => {
    const { client, ids, card, betaPill } = renderAll();
    expect(card()).toHaveAttribute("data-unread", "true");
    expect(betaPill()).toHaveAttribute("data-unread", "true");

    await wait(599);
    expect(marks(client)).toHaveLength(0);
    expect(card()).toHaveAttribute("data-unread", "true");

    await wait(1);
    expect(marks(client)).toEqual([
      expect.objectContaining({ project: "beta", thread_id: ids.replied, read_up_to: "01J00000000000000000000R01" }),
    ]);
    expect(card()).not.toHaveAttribute("data-unread");
    expect(within(card()).queryByRole("img", { name: "Unread replies" })).toBeNull();
    expect(betaPill()).not.toHaveAttribute("data-unread");
    expect(client.snapshot.state.projects.beta!.summary.mail_unread_replies).toBeUndefined();
    const line = within(card()).getByRole("separator", { name: "New replies" });
    expect(line.nextElementSibling).toHaveTextContent("Done, 2x now");

    await wait(2000);
    expect(marks(client)).toHaveLength(1);
  });

  it("leaves an off-screen card unread until it scrolls in and dwells", async () => {
    FakeObserver.inViewByDefault = false;
    const { client, card, latest } = renderAll();
    await wait(5000);
    expect(marks(client)).toHaveLength(0);
    expect(card()).toHaveAttribute("data-unread", "true");

    scroll(latest(), true);
    await wait(599);
    expect(marks(client)).toHaveLength(0);
    await wait(1);
    expect(marks(client)).toHaveLength(1);
    expect(card()).not.toHaveAttribute("data-unread");
  });

  it("waits while the window is hidden and dwells again once it is visible", async () => {
    pageState = "hidden";
    const { client, card } = renderAll();
    await wait(5000);
    expect(marks(client)).toHaveLength(0);

    setPage("visible");
    await wait(300);
    setPage("hidden");
    await wait(5000);
    expect(marks(client)).toHaveLength(0);
    expect(card()).toHaveAttribute("data-unread", "true");

    setPage("visible");
    await wait(600);
    expect(marks(client)).toHaveLength(1);
    expect(card()).not.toHaveAttribute("data-unread");
  });

  it("cancels the pending mark when the card leaves the viewport first", async () => {
    const { client, card, latest } = renderAll();
    await wait(400);
    scroll(latest(), false);
    await wait(5000);
    expect(marks(client)).toHaveLength(0);
    expect(card()).toHaveAttribute("data-unread", "true");

    scroll(latest(), true);
    await wait(400);
    expect(marks(client)).toHaveLength(0);
    await wait(200);
    expect(marks(client)).toHaveLength(1);
  });

  it("marks a new reply read when it arrives in a card already on screen", async () => {
    const { client, ids, view, card } = renderAll();
    await wait(600);
    expect(marks(client)).toHaveLength(1);
    expect(card()).not.toHaveAttribute("data-unread");

    addReply(client, "beta", ids.replied!, "One more thing", 59);
    view.rerender(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    expect(card()).toHaveAttribute("data-unread", "true");
    await wait(599);
    expect(marks(client)).toHaveLength(1);
    await wait(1);
    expect(marks(client)).toHaveLength(2);
    expect(marks(client)[1]).toMatchObject({ thread_id: ids.replied, read_up_to: "01J00000000000000000000R59" });
    expect(card()).not.toHaveAttribute("data-unread");
  });

  it("does nothing without IntersectionObserver", async () => {
    vi.stubGlobal("IntersectionObserver", undefined);
    const { client, card } = renderAll();
    await wait(5000);
    expect(marks(client)).toHaveLength(0);
    expect(card()).toHaveAttribute("data-unread", "true");
  });

  it("in a channel, reads a visible one-message thread but leaves a thread with replies for its pane", async () => {
    const client = new FakeClient(makeSnapshot());
    const single = post(client, { project: "alpha", body: "Build is green" }).thread_id;
    const alpha = client.snapshot.state.projects.alpha!;
    alpha.mail![single]!.messages[0]!.author = AGY;
    settle(alpha);
    const multi = post(client, { project: "alpha", body: "Please check" }).thread_id;
    addReply(client, "alpha", multi, "Checked", 58);
    expect(alpha.mail![single]!.needs_human_read).toBe(true);
    expect(alpha.mail![multi]!.needs_human_read).toBe(true);
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} />);

    await wait(599);
    expect(marks(client)).toHaveLength(0);
    await wait(1);
    expect(marks(client)).toEqual([expect.objectContaining({ project: "alpha", thread_id: single })]);
    expect(alpha.mail![single]!.needs_human_read).toBe(false);

    await wait(5000);
    expect(marks(client)).toHaveLength(1);
    expect(alpha.mail![multi]!.needs_human_read).toBe(true);
    act(() => {
      fireEvent.click(within(channelMessage(multi)).getByRole("button", { name: /^1 reply/ }));
    });
    await wait(0);
    expect(drawer()).toBeInTheDocument();
    expect(marks(client)).toHaveLength(2);
    expect(marks(client)[1]).toMatchObject({ thread_id: multi });
    expect(alpha.mail![multi]!.needs_human_read).toBe(false);
  });
});
