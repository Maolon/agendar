import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client";
import { ClientContext } from "../api/store";
import type { BlobRef, MailArtifact, MailThreadState, ProjectState, ReportState } from "../api/types";
import { MailArtifacts } from "../components/MailArtifacts";
import { ReportPanel, type ReportAnnotateTarget } from "../components/Report";
import { ReportCards } from "../components/Reports";
import { clearDrafts, loadDrafts } from "../state/annotations";
import { FakeClient, makeDeliverySnapshot, sha, ulid } from "./fixtures";

const here = path.dirname(fileURLToPath(import.meta.url));

const BLOB: BlobRef = { host: "h-fixture", sha256: sha(0x95), bytes: 300, ext: "md" };
const TEXT = [
  "# Plan",
  "",
  "Ship the reader first, then the rail.",
  "",
  "## Risks",
  "",
  "Tables may clip in narrow panels.",
  "",
].join("\n");

const REPORT_ID = ulid(900);
const SESSION = "s-author";
const THREAD = ulid(901);
const BATCH = ulid(902);
const REPLY = ulid(903);

function client(): FakeClient {
  const fake = new FakeClient(makeDeliverySnapshot());
  fake.reports.set(BLOB.sha256, { mime: "text/markdown", text: TEXT, sha256: BLOB.sha256 });
  const project = fake.snapshot.state.projects.alpha!;
  const report: ReportState = {
    id: REPORT_ID,
    title: "Plan",
    summary: "The plan.",
    report: BLOB,
    ts: "2026-02-10T14:00:00.000Z",
    session: SESSION,
    harness: "claude_code",
  };
  project.reports = [...(project.reports ?? []), report];
  return fake;
}

function seedThread(fake: FakeClient, extra: Partial<Record<"quote", string>> = {}): MailThreadState {
  const project = fake.snapshot.state.projects.alpha!;
  const anchor = (block: string, line: number, quote: string, section: string[]) => ({ block, line, quote, section });
  const thread: MailThreadState = {
    id: THREAD,
    subject: "Annotations · Plan",
    status: "open",
    created_at: "2026-02-10T14:10:00.000Z",
    updated_at: "2026-02-10T14:20:00.000Z",
    needs_agent_ack: false,
    needs_human_read: true,
    messages: [
      {
        id: BATCH,
        author: { role: "human" },
        body: "**Annotations · Plan**",
        created_at: "2026-02-10T14:10:00.000Z",
        artifacts: [
          {
            kind: "annotations",
            doc: BLOB,
            report_id: REPORT_ID,
            items: [
              { anchor: anchor("1", 3, "reader first", ["Plan"]), text: "Why first?" },
              { anchor: anchor("3", 7, "Tables may clip", ["Plan", "Risks"]), text: "Fixed already?" },
              { anchor: anchor("1", 3, "the rail", ["Plan"]), text: "Rail width?" },
              { anchor: anchor("9", 40, extra.quote ?? "nowhere in this report", []), text: "Lost one." },
            ],
          },
        ],
      },
      {
        id: REPLY,
        author: { role: "agent", agent: { session: "s-agent", harness: "codex" } },
        body: "Answers.",
        created_at: "2026-02-10T14:20:00.000Z",
        artifacts: [
          {
            kind: "annotation_replies",
            to: BATCH,
            items: [
              { n: 1, state: "addressed", text: "Reordered the plan." },
              { n: 2, state: "declined", text: "Out of scope." },
              { n: 3, state: "question", text: "Which width do you prefer?" },
            ],
          },
        ],
      },
    ],
  };
  project.mail = { ...(project.mail ?? {}), [THREAD]: thread };
  return thread;
}

function open(fake: FakeClient, annotate?: ReportAnnotateTarget, onClose = vi.fn()) {
  render(
    <ClientContext.Provider value={fake}>
      <ReportPanel project="alpha" blob={BLOB} title="Plan" onClose={onClose} annotate={annotate} />
    </ClientContext.Provider>,
  );
  return onClose;
}

async function dialog() {
  const found = await screen.findByRole("dialog");
  await waitFor(() => expect(found.querySelector(".report-md")).not.toBeNull());
  return found;
}

const calls = (fake: FakeClient, command: string) => fake.calls.filter((call) => call.command === command);

function selectText(el: Element, needle: string) {
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const at = (node as Text).data.indexOf(needle);
    if (at < 0) continue;
    const range = document.createRange();
    range.setStart(node, at);
    range.setEnd(node, at + needle.length);
    const selection = window.getSelection()!;
    selection.removeAllRanges();
    selection.addRange(range);
    return;
  }
  throw new Error(`no text ${needle}`);
}

async function addBlockDraft(panel: HTMLElement, path: string, text: string) {
  const block = panel.querySelector(`[data-md-block="${path}"]`)!;
  await userEvent.click(within(block as HTMLElement).getByRole("button", { name: "Comment on this block" }));
  const box = within(panel).getByRole("textbox", { name: "Annotation" });
  await userEvent.type(box, `${text}{Enter}`);
}

afterEach(() => {
  vi.restoreAllMocks();
  clearDrafts("alpha", BLOB.sha256);
  window.localStorage.clear();
  window.getSelection()?.removeAllRanges();
});

describe("annotating a report from a Thread", () => {
  it("adds a block draft, keeps it locally, and sends it as a reply with a readable body and the structured artifact", async () => {
    const fake = client();
    const thread = await fake.mailPost({ project: "alpha", subject: "Review", body: "Please look." });
    open(fake, { threadId: thread.thread_id, reportId: REPORT_ID });
    const panel = await dialog();

    const toggle = within(panel).getByRole("button", { name: "Annotate" });
    expect(toggle).not.toHaveClass("primary");
    await addBlockDraft(panel, "1", "Say why the reader goes first.");

    expect(panel).toHaveAttribute("data-full", "");
    expect(panel).toHaveAttribute("data-rail", "");
    const rail = within(panel).getByRole("complementary", { name: "Annotations" });
    expect(within(rail).getByText("Say why the reader goes first.")).toBeInTheDocument();
    expect(within(panel).getByRole("button", { name: "Annotate, 1 open" })).toBeInTheDocument();
    expect(loadDrafts("alpha", BLOB.sha256)).toHaveLength(1);
    const mark = panel.querySelector<HTMLElement>("mark.an-mark[data-draft]")!;
    expect(mark.textContent).toBe("Ship the reader first, then the rail.");

    const send = within(rail).getByRole("button", { name: "Send 1 annotation" });
    expect(send).toHaveClass("btn", "primary");
    await userEvent.click(send);

    const posts = calls(fake, "mail_post");
    const request = posts[posts.length - 1]!.request as Record<string, unknown>;
    expect(request).toMatchObject({
      project: "alpha",
      thread_id: thread.thread_id,
      annotations: {
        doc: BLOB,
        report_id: REPORT_ID,
        items: [
          {
            anchor: {
              block: "1",
              line: 3,
              quote: "Ship the reader first, then the rail.",
              prefix: "",
              suffix: "",
              section: ["Plan"],
            },
            text: "Say why the reader goes first.",
          },
        ],
      },
    });
    expect(request).not.toHaveProperty("subject");
    expect(request).not.toHaveProperty("report_ids");
    expect(request.body).toMatch(/^\*\*Annotations · Plan\*\* \(1 · `report:/);
    expect(request.body).toContain("> Ship the reader first, then the rail.");
    const items = (request.annotations as { items: { anchor: object }[] }).items;
    expect(Object.keys(items[0]!.anchor).sort()).toEqual(["block", "line", "prefix", "quote", "section", "suffix"]);

    expect(await within(rail).findByRole("status")).toHaveTextContent("Sent to Thread");
    expect(loadDrafts("alpha", BLOB.sha256)).toEqual([]);
    await waitFor(() => expect(calls(fake, "report_annotations").length).toBeGreaterThanOrEqual(2));
    const sent = await within(rail).findByRole("list");
    expect(within(sent).getByText("Open")).toBeInTheDocument();
    expect(panel.querySelector("mark.an-mark[data-draft]")).toBeNull();
    expect(panel.querySelector('mark.an-mark[data-status="open"]')).not.toBeNull();
  });

  it("annotates a text selection through the floating button and with ⌘⌥M", async () => {
    const fake = client();
    open(fake, { threadId: THREAD });
    const panel = await dialog();
    const main = panel.querySelector(".report-main")!;

    selectText(panel.querySelector('[data-md-block="3"]')!, "may clip");
    fireEvent.mouseUp(main);
    await waitFor(() => expect(panel.querySelector(".an-float")).not.toBeNull());
    const floating = panel.querySelector<HTMLElement>(".an-float")!;
    expect(floating).toHaveAttribute("title", "Annotate the selection (⌘⌥M)");
    await userEvent.click(floating);
    expect(within(panel).getByRole("complementary").querySelector(".an-quote")).toHaveTextContent("may clip");
    await userEvent.type(within(panel).getByRole("textbox", { name: "Annotation" }), "Check WebKit.{Enter}");

    selectText(panel.querySelector('[data-md-block="1"]')!, "the rail");
    fireEvent.keyDown(main, { key: "µ", code: "KeyM", metaKey: true, altKey: true });
    await userEvent.type(within(panel).getByRole("textbox", { name: "Annotation" }), "How wide?{Enter}");

    const drafts = loadDrafts("alpha", BLOB.sha256);
    expect(drafts.map((draft) => [draft.anchor.block, draft.anchor.quote, draft.anchor.section])).toEqual([
      ["3", "may clip", ["Plan", "Risks"]],
      ["1", "the rail", ["Plan"]],
    ]);
    const cards = [...panel.querySelectorAll(".an-card")].map((card) => card.querySelector(".an-text")?.textContent);
    expect(cards).toEqual(["How wide?", "Check WebKit."]);
  });

  it("edits and deletes drafts, and keeps them when sending fails", async () => {
    const fake = client();
    open(fake, { threadId: THREAD });
    const panel = await dialog();
    await addBlockDraft(panel, "1", "First.");
    await addBlockDraft(panel, "3", "Second.");
    const rail = within(panel).getByRole("complementary");

    await userEvent.click(within(rail).getAllByRole("button", { name: "Edit" })[0]!);
    const box = within(rail).getByRole("textbox", { name: "Annotation" });
    await userEvent.clear(box);
    await userEvent.type(box, "First, edited.{Enter}");
    await userEvent.click(within(rail).getByRole("button", { name: "Delete annotation D2" }));
    expect(loadDrafts("alpha", BLOB.sha256).map((draft) => draft.text)).toEqual(["First, edited."]);

    fake.mailError = new ApiError({ code: "E_IO", message: "Vault is offline.", hint: "", retryable: true });
    await userEvent.click(within(rail).getByRole("button", { name: "Send 1 annotation" }));
    expect(await within(rail).findByRole("alert")).toHaveTextContent("Vault is offline.");
    expect(loadDrafts("alpha", BLOB.sha256)).toHaveLength(1);
    expect(within(rail).getByText("First, edited.")).toBeInTheDocument();
  });

  it("closes the composer on Esc before closing the panel", async () => {
    const fake = client();
    const onClose = open(fake, { threadId: THREAD });
    const panel = await dialog();
    const block = panel.querySelector('[data-md-block="1"]') as HTMLElement;
    await userEvent.click(within(block).getByRole("button", { name: "Comment on this block" }));
    expect(within(panel).getByRole("textbox", { name: "Annotation" })).toHaveFocus();

    await userEvent.keyboard("{Escape}");
    expect(within(panel).queryByRole("textbox", { name: "Annotation" })).toBeNull();
    expect(onClose).not.toHaveBeenCalled();

    await userEvent.click(within(block).getByRole("button", { name: "Comment on this block" }));
    fireEvent.keyDown(panel, { key: "Escape" });
    expect(within(panel).queryByRole("textbox", { name: "Annotation" })).toBeNull();
    expect(onClose).not.toHaveBeenCalled();

    fireEvent.keyDown(panel, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("leaving full screen closes the rail", async () => {
    const fake = client();
    open(fake, { threadId: THREAD });
    const panel = await dialog();
    await userEvent.click(within(panel).getByRole("button", { name: "Annotate" }));
    expect(panel).toHaveAttribute("data-rail", "");
    await userEvent.click(within(panel).getByRole("button", { name: "Exit full screen" }));
    expect(panel).not.toHaveAttribute("data-full");
    expect(panel).not.toHaveAttribute("data-rail");
    expect(within(panel).queryByRole("complementary")).toBeNull();
  });
});

describe("annotating from the Reports list", () => {
  it("opens a new Thread on the report, aimed at its author", async () => {
    const fake = client();
    const report = fake.snapshot.state.projects.alpha!.reports!.find((item) => item.id === REPORT_ID)!;
    render(
      <ClientContext.Provider value={fake}>
        <ReportCards project="alpha" reports={[report]} anchor="2026-02-10T15:00:00.000Z" />
      </ClientContext.Provider>,
    );
    await userEvent.click(screen.getByRole("button", { name: "Read the full report: Plan" }));
    const panel = await dialog();
    await addBlockDraft(panel, "3", "Is this fixed?");
    await userEvent.click(within(panel).getByRole("button", { name: "Send 1 annotation" }));

    await waitFor(() => expect(calls(fake, "mail_post")).toHaveLength(1));
    const request = calls(fake, "mail_post")[0]!.request as Record<string, unknown>;
    expect(request).toMatchObject({
      project: "alpha",
      subject: "Annotations · Plan",
      report_ids: [REPORT_ID],
      target_session: SESSION,
      annotations: { doc: BLOB, report_id: REPORT_ID, items: [{ text: "Is this fixed?" }] },
    });
    expect(request).not.toHaveProperty("thread_id");
    const threads = Object.values(fake.snapshot.state.projects.alpha!.mail ?? {});
    const created = threads.find((thread) => thread.subject === "Annotations · Plan")!;
    expect(created.target_session).toBe(SESSION);
    expect(created.messages[0]!.artifacts!.map((artifact) => artifact.kind)).toEqual(["report", "annotations"]);
  });
});

describe("read-only panels (Delivery)", () => {
  it("shows no Annotate controls without an annotate target", async () => {
    const fake = client();
    open(fake);
    const panel = await dialog();
    expect(within(panel).queryByRole("button", { name: /^Annotate/ })).toBeNull();
    expect(within(panel).queryByRole("button", { name: "Comment on this block" })).toBeNull();
    expect(panel.querySelector(".md-annot")).toBeNull();
  });

  it("Delivery keeps its own send-back flow: it never passes annotate", () => {
    const source = readFileSync(path.join(here, "../views/Delivery.tsx"), "utf8");
    const call = source.slice(source.indexOf("<ReportPanel"), source.indexOf("/>", source.indexOf("<ReportPanel")));
    expect(call).toContain("blob={report.blob}");
    expect(call).not.toContain("annotate");
  });

  it("still shows annotations already sent on the document, read only", async () => {
    const fake = client();
    seedThread(fake);
    open(fake);
    const panel = await dialog();
    await waitFor(() => expect(panel.querySelectorAll("mark.an-mark").length).toBe(3));
    await userEvent.click(within(panel).getByRole("button", { name: "Annotate, 1 open" }));
    const rail = within(panel).getByRole("complementary");
    expect(within(rail).queryByRole("button", { name: /^Send/ })).toBeNull();
    expect(within(rail).queryByRole("button", { name: "Edit" })).toBeNull();
    expect(within(panel).queryByRole("button", { name: "Comment on this block" })).toBeNull();
  });
});

describe("persisted annotations", () => {
  it("renders highlights, status badges, agent replies and unlocated anchors in document order", async () => {
    const fake = client();
    seedThread(fake);
    open(fake, { threadId: THREAD });
    const panel = await dialog();
    await waitFor(() => expect(panel.querySelectorAll("mark.an-mark").length).toBe(3));
    expect(calls(fake, "report_annotations")[0]!.request).toEqual({ project: "alpha", doc_sha256: BLOB.sha256 });

    const marks = [...panel.querySelectorAll<HTMLElement>("mark.an-mark")];
    expect(marks.map((mark) => [mark.textContent, mark.dataset.status])).toEqual([
      ["reader first", "addressed"],
      ["the rail", "question"],
      ["Tables may clip", "declined"],
    ]);
    await userEvent.click(within(panel).getByRole("button", { name: "Annotate, 1 open" }));
    const rail = within(panel).getByRole("complementary");
    const cards = [...rail.querySelectorAll<HTMLElement>(".an-card")];
    expect(cards.map((card) => card.querySelector(".an-status")?.textContent)).toEqual([
      "Addressed",
      "Question",
      "Declined",
      "Open",
    ]);
    expect(within(cards[0]!).getByText("Reordered the plan.")).toBeInTheDocument();
    expect(within(cards[0]!).getByText("Codex")).toBeInTheDocument();
    expect(within(cards[1]!).getByText("Which width do you prefer?")).toBeInTheDocument();
    expect(within(cards[2]!).getByText("§Plan › Risks · L7")).toBeInTheDocument();
    expect(within(cards[3]!).getByText("Unlocated")).toBeInTheDocument();
    expect(within(cards[3]!).getByText("Lost one.")).toBeInTheDocument();
  });

  it("links highlights and rail cards both ways", async () => {
    const fake = client();
    seedThread(fake);
    open(fake, { threadId: THREAD });
    const panel = await dialog();
    await waitFor(() => expect(panel.querySelectorAll("mark.an-mark").length).toBe(3));

    await userEvent.click(panel.querySelector<HTMLElement>('mark[data-mark-id$=":2"]')!);
    expect(panel).toHaveAttribute("data-rail", "");
    const rail = within(panel).getByRole("complementary");
    const active = rail.querySelector<HTMLElement>(".an-card[data-active]")!;
    expect(active).toHaveTextContent("Fixed already?");

    await userEvent.click(within(rail).getByRole("button", { name: "Annotation 1" }));
    const mark = panel.querySelector<HTMLElement>('mark[data-mark-id$=":1"]')!;
    expect(mark).toHaveAttribute("data-active", "");
    expect(mark).toHaveAttribute("data-flash", "");
    expect(rail.querySelector(".an-card[data-active]")).toHaveTextContent("Why first?");

    await userEvent.click(within(panel).getByRole("button", { name: "Comment 3" }));
    expect(rail.querySelector(".an-card[data-active]")).toHaveTextContent("Rail width?");
  });

  it("shows nothing sent when the host has no annotations command (a browser preview)", async () => {
    const fake = client();
    fake.annotationsError = new ApiError({ code: "E_IO", message: "not implemented", hint: "", retryable: false });
    open(fake, { threadId: THREAD });
    const panel = await dialog();
    await userEvent.click(within(panel).getByRole("button", { name: "Annotate" }));
    expect(within(within(panel).getByRole("complementary")).getByText("No annotations yet.")).toBeInTheDocument();
  });
});

describe("annotation artifacts in Threads", () => {
  function renderArtifacts(fake: FakeClient, artifacts: MailArtifact[]) {
    const project: ProjectState = fake.snapshot.state.projects.alpha!;
    render(
      <ClientContext.Provider value={fake}>
        <MailArtifacts project={project} artifacts={artifacts} threadId={THREAD} />
      </ClientContext.Provider>,
    );
  }

  it("shows a compact annotations chip that opens the report on its rail in the thread", async () => {
    const fake = client();
    const thread = seedThread(fake);
    renderArtifacts(fake, thread.messages[0]!.artifacts!);
    const chip = screen.getByRole("button", { name: "Open the report with its annotations" });
    expect(chip).toHaveTextContent("4 annotations");
    expect(chip).toHaveTextContent(BLOB.sha256.slice(0, 12));
    await userEvent.click(chip);
    const panel = await dialog();
    expect(panel).toHaveAccessibleName("Report: Plan");
    expect(panel).toHaveAttribute("data-rail", "");
    expect(within(panel).getByRole("complementary")).toBeInTheDocument();

    await addBlockDraft(panel, "1", "One more.");
    await userEvent.click(within(panel).getByRole("button", { name: "Send 1 annotation" }));
    await waitFor(() => expect(calls(fake, "mail_post")).toHaveLength(1));
    expect(calls(fake, "mail_post")[0]!.request).toMatchObject({ thread_id: THREAD, annotations: { report_id: REPORT_ID } });
  });

  it("shows per-item answer pills with their text", () => {
    const fake = client();
    const thread = seedThread(fake);
    renderArtifacts(fake, thread.messages[1]!.artifacts!);
    const list = screen.getByRole("list", { name: "Answers to annotations" });
    const pills = within(list).getAllByRole("listitem");
    expect(pills.map((pill) => pill.textContent)).toEqual([
      "#1AddressedReordered the plan.",
      "#2DeclinedOut of scope.",
      "#3QuestionWhich width do you prefer?",
    ]);
    expect(pills[1]).toHaveAttribute("title", "Out of scope.");
  });

  it("opens a Thread's report card annotatable as a reply in that thread", async () => {
    const fake = client();
    renderArtifacts(fake, [{ kind: "report", report_id: REPORT_ID, title: "Plan", blob: BLOB }]);
    await userEvent.click(screen.getByRole("button", { name: "Open report: Plan" }));
    const panel = await dialog();
    expect(panel).not.toHaveAttribute("data-rail");
    expect(within(panel).getByRole("button", { name: "Annotate" })).toBeInTheDocument();
  });
});

describe("annotation sources", () => {
  it("hold no HTML sinks", () => {
    for (const file of ["../components/AnnotationRail.tsx", "../components/Report.tsx", "../components/MailArtifacts.tsx"]) {
      const source = readFileSync(path.join(here, file), "utf8");
      expect(source, file).not.toMatch(/dangerouslySetInnerHTML|\.innerHTML|\.outerHTML|insertAdjacentHTML|classList\.|setAttribute\(/);
    }
  });
});
