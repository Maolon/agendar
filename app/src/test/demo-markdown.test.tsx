import { useState } from "react";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DeliveryState, Demo, ReviewComment, ReviewDeliveryRequest } from "../api/types";
import { ClientContext, SnapshotStore, StoreContext } from "../api/store";
import { DemoView } from "../components/Demo";
import { MediaViewer } from "../components/MediaViewer";
import { pastComments, type DemoComments } from "../state/comments";
import { DeepLinkContext } from "../state/deepLinks";
import { Delivery } from "../views/Delivery";
import { FakeClient, makeDeliveryProject, makeDeliverySnapshot, sha, textBlob } from "./fixtures";

const MD_BLOB = textBlob(sha(0xe1), "md");
const TXT_BLOB = textBlob(sha(0xe2), "txt");

const MD_LINES = [
  "# Search check",
  "",
  "Ran **three** queries with `shelf search`.",
  "",
  "## Results",
  "",
  "- **Alias**: finds the author",
  "- Title search still works",
  "",
  "| Query | Hits |",
  "| --- | ---: |",
  "| tolkien | 4 |",
  "| le guin | 2 |",
  "",
  "---",
  "",
  "```sh",
  "$ shelf search tolkien",
  "```",
];
const MD = `${MD_LINES.join("\n")}\n`;
const TXT = "$ shelf search\n# not a heading\n**4** books\n";

const MD_DEMO: Demo = { kind: "cli_transcript", body: { blob: MD_BLOB } };
const TXT_DEMO: Demo = { kind: "cli_transcript", body: { blob: TXT_BLOB } };

function makeClient(): FakeClient {
  const client = new FakeClient(makeDeliverySnapshot());
  client.reports.set(MD_BLOB.sha256, { mime: "text/markdown", text: MD, sha256: MD_BLOB.sha256 });
  client.reports.set(TXT_BLOB.sha256, { mime: "text/plain", text: TXT, sha256: TXT_BLOB.sha256 });
  return client;
}

function liveComments(overrides: Partial<DemoComments> = {}): DemoComments {
  return {
    demo: 1,
    enabled: true,
    editable: true,
    pins: [],
    onAdd: vi.fn(),
    onRemove: vi.fn(),
    onEdit: vi.fn(),
    ...overrides,
  };
}

function renderDemo(demo: Demo, comments?: DemoComments, client = makeClient()) {
  const view = render(
    <ClientContext.Provider value={client}>
      <DemoView project="alpha" demo={demo} comments={comments} />
    </ClientContext.Provider>,
  );
  return { client, ...view };
}

const body = async (): Promise<HTMLElement> =>
  waitFor(() => {
    const node = document.querySelector<HTMLElement>(".demo-md-body");
    expect(node).not.toBeNull();
    return node!;
  });

const viewButton = (name: "Preview" | "Source", within_: HTMLElement = document.body) =>
  within(within_).getByRole("button", { name });

afterEach(() => {
  vi.restoreAllMocks();
});

describe("a Markdown transcript in the delivery review", () => {
  it("renders the parsed tree, not the Markdown source", async () => {
    renderDemo(MD_DEMO);
    const md = await body();

    expect(within(md).getByRole("heading", { level: 3, name: "Search check" })).toBeInTheDocument();
    expect(within(md).getByRole("heading", { level: 4, name: "Results" })).toBeInTheDocument();
    expect(md.querySelector("p strong")?.textContent).toBe("three");
    expect(md.querySelector("p code.md-code")?.textContent).toBe("shelf search");
    const items = [...md.querySelectorAll("ul > li")];
    expect(items.map((item) => item.textContent)).toEqual(["Alias: finds the author", "Title search still works"]);
    expect(items[0]!.querySelector("strong")?.textContent).toBe("Alias");
    const table = within(md).getByRole("table");
    expect(within(table).getAllByRole("columnheader").map((cell) => cell.textContent)).toEqual(["Query", "Hits"]);
    expect(within(table).getAllByRole("row")).toHaveLength(3);
    expect(within(table).getByRole("cell", { name: "tolkien" })).toBeInTheDocument();
    expect(md.querySelector("hr")).not.toBeNull();
    expect(md.querySelector(".md-codeblock pre code")?.textContent).toBe("$ shelf search tolkien");
    expect(md.querySelector(".md-lang")?.textContent).toBe("sh");

    const prose = [...md.querySelectorAll("h3, h4, p, li, th, td")].map((node) => node.textContent ?? "").join("\n");
    expect(prose).not.toMatch(/##|\*\*|`|\|/);
    expect(md.textContent).not.toContain("# Search check");
    expect(md.textContent).not.toContain("| --- |");
    expect(document.querySelector("pre.term")).toBeNull();

    expect(md).toHaveClass("md", "report-md", "demo-md-body");
    expect(md).not.toHaveClass("can-comment", "md-annot");
    expect(md.closest(".demo-md-scroll")?.parentElement).toHaveClass("demo-md");

    const bar = document.querySelector<HTMLElement>(".demo-md-bar")!;
    expect(within(bar).getByText("Markdown")).toHaveClass("demo-md-label");
    const seg = within(bar).getByRole("group", { name: "Report view" });
    expect(seg).toHaveClass("rp-seg");
    expect(viewButton("Preview", seg)).toHaveAttribute("aria-pressed", "true");
    expect(viewButton("Source", seg)).toHaveAttribute("aria-pressed", "false");
    expect(within(bar).getByRole("button", { name: "Copy the report source" })).toHaveClass("btn", "rp-copy");
    expect(document.querySelector(".md-add")).toBeNull();
    expect(document.querySelector(".demo-md-draft, .demo-md-pins")).toBeNull();
  });

  it("switches to the terminal source and back", async () => {
    const user = userEvent.setup();
    renderDemo(MD_DEMO);
    await body();

    await user.click(viewButton("Source"));
    expect(viewButton("Source")).toHaveAttribute("aria-pressed", "true");
    expect(document.querySelector(".demo-md-body")).toBeNull();
    const term = document.querySelector<HTMLElement>(".demo-md > pre.term")!;
    expect(term.textContent).toBe(MD);
    expect(term).not.toHaveClass("lines");

    await user.click(viewButton("Preview"));
    expect(document.querySelector("pre.term")).toBeNull();
    expect(within(await body()).getByRole("heading", { level: 3, name: "Search check" })).toBeInTheDocument();
  });

  it("shows the source line by line on the review page, raw Markdown and all", async () => {
    const user = userEvent.setup();
    renderDemo(MD_DEMO, liveComments());
    await body();

    await user.click(viewButton("Source"));
    const term = document.querySelector<HTMLElement>(".demo-md > pre.term")!;
    expect(term).toHaveClass("term", "lines", "can-comment");
    const lines = [...term.querySelectorAll(".term-line .tx")].map((node) => node.textContent);
    expect(lines).toHaveLength(MD_LINES.length);
    expect(lines[0]).toBe("# Search check");
    expect(lines[6]).toBe("- **Alias**: finds the author");
    expect(lines[9]).toBe("| Query | Hits |");
    expect(screen.getByRole("button", { name: "Comment on Transcript line 11" })).toBeInTheDocument();

    await user.click(viewButton("Preview"));
    expect(document.querySelector("pre.term")).toBeNull();
    expect(await body()).toHaveClass("can-comment", "md-annot");
  });

  it("copies the Markdown source", async () => {
    const user = userEvent.setup();
    const writeText = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    renderDemo(MD_DEMO);
    await body();
    await user.click(screen.getByRole("button", { name: "Copy the report source" }));
    expect(writeText).toHaveBeenCalledWith(MD);
  });

  it("treats a blob stored with a Markdown type as Markdown, whatever its extension", async () => {
    const client = makeClient();
    client.reports.set(TXT_BLOB.sha256, { mime: "text/markdown; charset=utf-8", text: MD, sha256: TXT_BLOB.sha256 });
    renderDemo(TXT_DEMO, undefined, client);
    expect(within(await body()).getByRole("heading", { level: 4, name: "Results" })).toBeInTheDocument();
  });

  it("renders without a snapshot store, and resolves agendar:// links with one", async () => {
    const text = "See [the plan](agendar://step/core/one).\n";
    const client = makeClient();
    client.reports.set(MD_BLOB.sha256, { mime: "text/markdown", text, sha256: MD_BLOB.sha256 });

    const alone = renderDemo(MD_DEMO, undefined, client);
    const md = await body();
    expect(md.textContent).toBe("See the plan.");
    expect(md.querySelector(".mb-tag, a")).toBeNull();
    alone.unmount();

    const store = new SnapshotStore(client);
    await store.refresh();
    const onOpen = vi.fn();
    render(
      <ClientContext.Provider value={client}>
        <StoreContext.Provider value={store}>
          <DeepLinkContext.Provider value={onOpen}>
            <DemoView project="alpha" demo={MD_DEMO} />
          </DeepLinkContext.Provider>
        </StoreContext.Provider>
      </ClientContext.Provider>,
    );
    await userEvent.click(await screen.findByRole("button", { name: "Open the plan" }));
    expect(onOpen).toHaveBeenCalledWith({ kind: "step", project: "alpha", node: "core/one" });
  });
});

describe("anchored comments on a rendered Markdown transcript", () => {
  const add = (line: number): HTMLElement => {
    const button = document.querySelector<HTMLElement>(`.demo-md-body [data-md-line="${line}"] .md-add`);
    expect(button, `the "+" of line ${line}`).not.toBeNull();
    return button!;
  };

  it("comments on a block at its exact source line, from Preview", async () => {
    const user = userEvent.setup();
    const comments = liveComments();
    renderDemo(MD_DEMO, comments);
    await body();
    expect(document.querySelector(".demo-md-draft")).toBeNull();

    await user.click(add(7));
    const draft = document.querySelector<HTMLElement>(".demo-md-draft")!;
    expect(draft.closest(".demo-md-scroll")).toBeNull();
    expect(draft.previousElementSibling).toHaveClass("demo-md-scroll");
    expect(within(draft).getByText("Transcript line 7")).toHaveClass("cm-loc");
    expect(draft.querySelector(".demo-md-quote")?.textContent).toBe("- **Alias**: finds the author");
    const box = within(draft).getByRole("textbox", { name: "Comment on Transcript line 7" });
    expect(box).toHaveFocus();
    await user.type(box, "Which alias?{Enter}");
    expect(comments.onAdd).toHaveBeenCalledTimes(1);
    expect(comments.onAdd).toHaveBeenCalledWith(
      { kind: "transcript_line", demo: 1, line: 7, quote: "- **Alias**: finds the author" },
      "Which alias?",
    );
    expect(document.querySelector(".demo-md-draft")).toBeNull();

    for (const [line, quote] of [
      [5, "## Results"],
      [12, "| tolkien | 4 |"],
      [17, "```sh"],
    ] as const) {
      await user.click(add(line));
      await user.type(screen.getByRole("textbox", { name: `Comment on Transcript line ${line}` }), "Note{Enter}");
      expect(comments.onAdd).toHaveBeenLastCalledWith({ kind: "transcript_line", demo: 1, line, quote }, "Note");
    }
    expect(comments.onAdd).toHaveBeenCalledTimes(4);
  });

  it("moves an open box to another block, closes it on the same '+', and cancels on Escape", async () => {
    const user = userEvent.setup();
    const comments = liveComments();
    renderDemo(MD_DEMO, comments);
    await body();

    await user.click(add(3));
    await user.type(screen.getByRole("textbox", { name: "Comment on Transcript line 3" }), "half");
    await user.click(add(1));
    expect(screen.queryByRole("textbox", { name: "Comment on Transcript line 3" })).toBeNull();
    expect(screen.getByRole("textbox", { name: "Comment on Transcript line 1" })).toHaveValue("");
    await user.click(add(1));
    expect(document.querySelector(".demo-md-draft")).toBeNull();

    await user.click(add(1));
    await user.type(screen.getByRole("textbox", { name: "Comment on Transcript line 1" }), "draft{Escape}");
    expect(document.querySelector(".demo-md-draft")).toBeNull();
    expect(comments.onAdd).not.toHaveBeenCalled();
  });

  it("clips a long line's quote like the terminal does", async () => {
    const long = `${"x".repeat(260)}`;
    const client = makeClient();
    client.reports.set(MD_BLOB.sha256, { mime: "text/markdown", text: `# T\n\n${long}\n`, sha256: MD_BLOB.sha256 });
    const comments = liveComments();
    renderDemo(MD_DEMO, comments, client);
    await body();
    await userEvent.click(add(3));
    await userEvent.type(screen.getByRole("textbox", { name: "Comment on Transcript line 3" }), "Long{Enter}");
    expect(comments.onAdd).toHaveBeenCalledWith(
      { kind: "transcript_line", demo: 1, line: 3, quote: `${"x".repeat(199)}…` },
      "Long",
    );
  });

  it("keeps block lines on the host's numbering across CRLF and a lone CR", async () => {
    const text = "# One\rstill one\r\n\r\nsecond block\r\n";
    const client = makeClient();
    client.reports.set(MD_BLOB.sha256, { mime: "text/markdown", text, sha256: MD_BLOB.sha256 });
    const comments = liveComments();
    renderDemo(MD_DEMO, comments, client);
    await body();
    await userEvent.click(add(3));
    await userEvent.type(screen.getByRole("textbox", { name: "Comment on Transcript line 3" }), "Here{Enter}");
    expect(comments.onAdd).toHaveBeenCalledWith(
      { kind: "transcript_line", demo: 1, line: 3, quote: "second block" },
      "Here",
    );
  });

  it("lists the demo's comments under the rendered document, by line", async () => {
    const user = userEvent.setup();
    const pins = [
      { n: 1, comment: { anchor: { kind: "transcript_line", demo: 1, line: 12, quote: "| tolkien | 4 |" }, text: "Only 4?" } },
      { n: 3, comment: { anchor: { kind: "transcript_line", demo: 1, line: 5, quote: "## Results" }, text: "Rename" } },
      { n: 4, comment: { anchor: { kind: "transcript_line", demo: 1, line: 12, quote: "| tolkien | 4 |" }, text: "Sort" } },
    ] satisfies { n: number; comment: ReviewComment }[];
    renderDemo(MD_DEMO, liveComments({ pins }));
    await body();

    const bar = document.querySelector<HTMLElement>(".demo-md-pins")!;
    expect(bar.closest(".demo-md-scroll")).toBeNull();
    const rows = within(bar).getAllByRole("listitem");
    expect(rows.map((row) => row.querySelector(".cm-loc")?.textContent)).toEqual([
      "Transcript line 5",
      "Transcript line 12",
    ]);
    expect(rows.map((row) => row.querySelector(".demo-md-quote")?.textContent)).toEqual([
      "## Results",
      "| tolkien | 4 |",
    ]);
    expect([...rows[0]!.querySelectorAll(".cm-pins .cm-pin")].map((pin) => pin.textContent)).toEqual(["3"]);
    expect([...rows[1]!.querySelectorAll(".cm-pins .cm-pin")].map((pin) => pin.textContent)).toEqual(["1", "4"]);
    expect(within(rows[1]!).getByText("1")).toHaveAttribute("title", "Only 4?");
    expect(document.querySelector(".demo-md-body table")).not.toBeNull();

    await user.click(within(bar).getByRole("button", { name: "Show in Source" }));
    expect(viewButton("Source")).toHaveAttribute("aria-pressed", "true");
    expect(document.querySelector(".demo-md-pins")).toBeNull();
    const term = document.querySelector<HTMLElement>(".demo-md > pre.term.lines")!;
    const line12 = term.querySelectorAll(".term-line")[11]!;
    expect(line12.querySelector(".tx")?.textContent).toBe("| tolkien | 4 |");
    expect([...line12.querySelectorAll(".cm-pins .cm-pin")].map((pin) => pin.textContent)).toEqual(["1", "4"]);
  });

  it("ignores comments that are not on transcript lines, and offers no '+' once commenting stops", async () => {
    const pins = [
      { n: 1, comment: { anchor: { kind: "region", demo: 1, x: 0, y: 0, w: 10, h: 10 }, text: "Area" } },
    ] satisfies { n: number; comment: ReviewComment }[];
    renderDemo(MD_DEMO, liveComments({ enabled: false, pins }));
    const md = await body();
    expect(document.querySelector(".demo-md-pins")).toBeNull();
    expect(document.querySelector(".md-add")).toBeNull();
    expect(md).not.toHaveClass("can-comment");
  });

  it("reads a sent-back version's comments in Preview, the one asked for in focus", async () => {
    const user = userEvent.setup();
    const sent: ReviewComment[] = [
      { anchor: { kind: "transcript_line", demo: 1, line: 3, quote: "Ran **three** queries" }, text: "Which three?" },
      { anchor: { kind: "transcript_line", demo: 1, line: 12, quote: "| tolkien | 4 |" }, text: "Only 4?" },
    ];
    renderDemo(MD_DEMO, pastComments(sent, 1, 2));
    await body();

    expect(document.querySelector(".md-add")).toBeNull();
    const bar = document.querySelector<HTMLElement>(".demo-md-pins")!;
    const notes = within(bar).getAllByRole("note");
    expect(notes.map((note) => note.textContent)).toEqual(["1Which three?", "2Only 4?"]);
    expect(notes[1]).toHaveClass("hot");
    await waitFor(() => expect(notes[1]).toHaveFocus());
    expect(within(bar).getAllByRole("listitem").map((row) => row.querySelector(".cm-loc")?.textContent)).toEqual([
      "Transcript line 3",
      "Transcript line 12",
    ]);

    await user.click(within(bar).getByRole("button", { name: "Show in Source" }));
    const pinned = [...document.querySelectorAll(".demo-md > pre.term .term-line.pinned")];
    expect(pinned.map((line) => line.querySelector(".tx")?.textContent)).toEqual([
      "Ran **three** queries with `shelf search`.",
      "| tolkien | 4 |",
    ]);
    expect(within(pinned[1] as HTMLElement).getByRole("note")).toHaveClass("hot");
  });

  it("sends a Preview comment back with the delivery, numbered with the rest", async () => {
    const client = makeClient();
    const fixture = makeDeliveryProject();
    const delivery: DeliveryState = { ...fixture.delivery, demos: [TXT_DEMO, MD_DEMO] };
    fixture.project.deliveries[delivery.id] = delivery;
    function Harness() {
      const [open, setOpen] = useState(false);
      return (
        <ClientContext.Provider value={client}>
          <Delivery
            project={fixture.project}
            delivery={delivery}
            need={fixture.need}
            anchor="2026-02-10T15:00:00.000Z"
            canMutate
            sendBackOpen={open}
            onSendBackOpen={setOpen}
            onResolved={vi.fn()}
            onRefresh={vi.fn()}
          />
        </ClientContext.Provider>
      );
    }
    render(<Harness />);
    await body();

    await userEvent.click(await screen.findByRole("button", { name: "Comment on Transcript line 1" }));
    await userEvent.type(screen.getByRole("textbox", { name: /^Comment on/ }), "Which shelf?{Enter}");
    await userEvent.click(add(13));
    await userEvent.type(screen.getByRole("textbox", { name: "Comment on Transcript line 13" }), "Only 2?{Enter}");

    const bar = document.querySelector<HTMLElement>(".demo-md-pins")!;
    expect(within(bar).getByText("2", { selector: ".cm-pin" })).toHaveAttribute("title", "Only 2?");
    expect(within(bar).getByText("Transcript line 13")).toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: /Send back with 2 comments/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send back with 2 comments" }));
    await waitFor(() => expect(client.order).toContain("review_delivery"));
    const review = client.calls.find((call) => call.command === "review_delivery")?.request as ReviewDeliveryRequest;
    expect(review.comments).toEqual([
      { anchor: { kind: "transcript_line", demo: 0, line: 1, quote: "$ shelf search" }, text: "Which shelf?" },
      { anchor: { kind: "transcript_line", demo: 1, line: 13, quote: "| le guin | 2 |" }, text: "Only 2?" },
    ]);
  });
});

describe("a plain transcript in the delivery review", () => {
  it("stays one terminal block, with no Preview | Source", async () => {
    const { container } = renderDemo(TXT_DEMO);
    const term = await waitFor(() => {
      const node = container.querySelector<HTMLElement>("pre.term");
      expect(node?.textContent).toBe(TXT);
      return node!;
    });
    expect(term.parentElement).toHaveClass("demo");
    expect(term.className).toBe("term");
    expect(term.children).toHaveLength(0);
    expect(container.querySelector(".demo-md, .md, .rp-seg, h3, strong")).toBeNull();
    expect(screen.queryByRole("button", { name: "Preview" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Source" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Copy the report source" })).toBeNull();
  });

  it("stays line by line on the review page", async () => {
    const comments = liveComments();
    const { container } = renderDemo(TXT_DEMO, comments);
    const term = await waitFor(() => {
      const node = container.querySelector<HTMLElement>("pre.term.lines");
      expect(node).not.toBeNull();
      return node!;
    });
    expect(term.parentElement).toHaveClass("demo");
    expect(term.className).toBe("term lines can-comment");
    expect([...term.querySelectorAll(".term-line .tx")].map((node) => node.textContent)).toEqual([
      "$ shelf search",
      "# not a heading",
      "**4** books",
    ]);
    expect(container.querySelector(".demo-md, .rp-seg")).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "Comment on Transcript line 3" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Comment on Transcript line 3" }), "Bold?{Enter}");
    expect(comments.onAdd).toHaveBeenCalledWith(
      { kind: "transcript_line", demo: 1, line: 3, quote: "**4** books" },
      "Bold?",
    );
  });
});

describe("a transcript in the full-window viewer", () => {
  function renderViewer(blob = MD_BLOB, client = makeClient()) {
    const onClose = vi.fn();
    render(
      <ClientContext.Provider value={client}>
        <MediaViewer project="alpha" items={[{ kind: "text", blob, title: "search-v2 · Transcript" }]} onClose={onClose} />
      </ClientContext.Provider>,
    );
    return { onClose, dialog: screen.getByRole("dialog", { name: "search-v2 · Transcript" }) };
  }

  it("renders a Markdown transcript on a sheet, with Preview | Source and Copy", async () => {
    const user = userEvent.setup();
    const writeText = vi.spyOn(navigator.clipboard, "writeText").mockResolvedValue();
    const { dialog, onClose } = renderViewer();
    const sheet = await within(dialog).findByRole("region", { name: "search-v2 · Transcript" });
    expect(sheet).toHaveClass("mv-md-sheet");
    expect(sheet).toHaveAttribute("tabindex", "0");
    expect(sheet.parentElement).toHaveClass("mv-reader");

    const md = sheet.querySelector<HTMLElement>(".md")!;
    expect(md).toHaveClass("report-md");
    expect(within(md).getByRole("heading", { level: 3, name: "Search check" })).toBeInTheDocument();
    expect(within(md).getByRole("heading", { level: 4, name: "Results" })).toBeInTheDocument();
    expect(within(md).getByRole("table")).toBeInTheDocument();
    expect(md.querySelector("li strong")?.textContent).toBe("Alias");
    expect(md.textContent).not.toContain("## Results");
    expect(sheet.querySelector("pre.mv-text")).toBeNull();
    expect(sheet.querySelector(".md-add")).toBeNull();

    const seg = within(sheet).getByRole("group", { name: "Report view" });
    expect(seg).toHaveClass("rp-seg");
    expect(viewButton("Preview", seg)).toHaveAttribute("aria-pressed", "true");
    await user.click(within(sheet).getByRole("button", { name: "Copy the report source" }));
    expect(writeText).toHaveBeenCalledWith(MD);

    await user.click(viewButton("Source", seg));
    expect(viewButton("Source", seg)).toHaveAttribute("aria-pressed", "true");
    expect(sheet.querySelector(".md")).toBeNull();
    expect(sheet.querySelector("pre.mv-text")?.textContent).toBe(MD);

    await user.click(viewButton("Preview", seg));
    expect(sheet.querySelector("pre.mv-text")).toBeNull();
    expect(within(sheet).getByRole("heading", { level: 3, name: "Search check" })).toBeInTheDocument();

    expect(onClose).not.toHaveBeenCalled();
    await user.keyboard("{Escape}");
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("keeps Tab inside the viewer across the sheet's controls", async () => {
    const user = userEvent.setup();
    const { dialog } = renderViewer();
    const sheet = await within(dialog).findByRole("region", { name: "search-v2 · Transcript" });
    const close = within(dialog).getByRole("button", { name: "Close" });
    await waitFor(() => expect(close).toHaveFocus());
    await user.tab();
    expect(sheet).toHaveFocus();
    await user.tab();
    expect(viewButton("Preview", sheet)).toHaveFocus();
    close.focus();
    await user.tab({ shift: true });
    expect(dialog.contains(document.activeElement)).toBe(true);
    expect(document.activeElement).not.toBe(close);
  });

  it("keeps a plain transcript as the terminal text", async () => {
    const { dialog } = renderViewer(TXT_BLOB);
    const pre = await waitFor(() => {
      const node = dialog.querySelector<HTMLElement>("pre.mv-text");
      expect(node).not.toBeNull();
      return node!;
    });
    expect(pre.textContent).toBe(TXT);
    expect(pre.className).toBe("mv-text");
    expect(pre).toHaveAttribute("tabindex", "0");
    expect(pre).toHaveAttribute("aria-label", "search-v2 · Transcript");
    expect(pre.parentElement).toHaveClass("mv-reader");
    expect(pre.children).toHaveLength(0);
    expect(dialog.querySelector(".mv-md-sheet, .md, .rp-seg")).toBeNull();
    expect(within(dialog).queryByRole("button", { name: "Preview" })).toBeNull();
    expect(within(dialog).queryByRole("button", { name: "Source" })).toBeNull();
  });
});

describe("Markdown transcript styles", () => {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const read = (file: string) => readFileSync(path.join(here, "..", file), "utf8");
  const css = read("styles/markdown.css");
  const tokens = read("styles/tokens.css");
  const added = css.slice(css.indexOf("\n.demo-md-body.report-md,"));

  function rule(selector: string): Record<string, string> {
    const escaped = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&").replace(/,\s*/g, ",\\s*");
    const match = new RegExp(`(?:^|\\})\\s*${escaped}\\s*\\{([^}]*)\\}`, "m").exec(added);
    expect(match, selector).not.toBeNull();
    const body = match![1] ?? "";
    return Object.fromEntries(
      body
        .split(";")
        .map((entry) => entry.trim())
        .filter(Boolean)
        .map((entry) => {
          const at = entry.indexOf(":");
          return [entry.slice(0, at).trim(), entry.slice(at + 1).trim()];
        }),
    );
  }

  function linear(channel: number): number {
    return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
  }
  function luminance(hex: string): number {
    const value = hex.replace("#", "");
    const [r, g, b] = [0, 2, 4].map((at) => parseInt(value.slice(at, at + 2), 16) / 255) as [number, number, number];
    return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
  }
  function contrast(a: string, b: string): number {
    const [lighter, darker] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
    return (lighter + 0.05) / (darker + 0.05);
  }
  function token(name: string): { light: string; dark: string } {
    const light = new RegExp(`:root \\{[^}]*?--${name}:\\s*(#[0-9a-fA-F]{6})`).exec(tokens)?.[1];
    const dark = new RegExp(`\\[data-theme="dark"\\] \\{[^}]*?--${name}:\\s*(#[0-9a-fA-F]{6})`).exec(tokens)?.[1];
    expect(light, `--${name} (light)`).toBeDefined();
    expect(dark, `--${name} (dark)`).toBeDefined();
    return { light: light!, dark: dark! };
  }

  it("uses theme tokens only, and only ones the token set defines", () => {
    expect(added.length).toBeGreaterThan(0);
    expect(added).not.toMatch(/#[0-9a-fA-F]{3,8}\b|rgba?\(|hsla?\(/);
    const used = new Set([...added.matchAll(/var\((--[a-z0-9-]+)/g)].map((match) => match[1]!));
    expect(used.size).toBeGreaterThan(0);
    for (const name of used) expect(tokens, name).toContain(`${name}:`);
  });

  it("frames the transcript as a bordered card on the page surface", () => {
    const card = rule(".demo-md");
    expect(card.border).toBe("1px solid var(--line)");
    expect(card["border-radius"]).toBe("10px");
    expect(card.background).toBe("var(--win)");
    expect(card.overflow).toBe("hidden");
    expect(card["min-width"]).toBe("0");
    const bar = rule(".demo-md-bar");
    expect(bar["border-bottom"]).toBe("1px solid var(--line)");
    expect(bar.background).toBe("var(--fill)");
    const bars = rule(".demo-md-draft, .demo-md-pins");
    expect(bars["border-top"]).toBe("1px solid var(--line)");
    expect(bars.background).toBe("var(--fill)");
  });

  it("scrolls inside its own box and never widens the page", () => {
    const scroll = rule(".demo-md-scroll");
    expect(scroll["max-height"]).toBe("460px");
    expect(scroll["overflow-y"]).toBe("auto");
    expect(scroll["min-width"]).toBe("0");
    const doc = rule(".demo-md-body.report-md, .mv-md-sheet > .report-md");
    expect(doc.display).toBe("grid");
    expect(doc["grid-template-columns"]).toBe("minmax(0, 1fr)");
    expect(doc["overflow-wrap"]).toBe("break-word");
    expect(doc.color).toBe("var(--fg)");
    expect(css).toMatch(/\.report-md > \* \{\s*min-width: 0;/);
    expect(css).toMatch(/\.md-table-wrap \{[^}]*max-width: 100%;[^}]*overflow-x: auto;/);
    const term = rule(".demo-md > .term");
    expect(term["border-radius"]).toBe("0");
    expect(term["max-height"]).toBe("460px");
  });

  it("leaves room for the '+' so it never clips at the scroll box's edge", () => {
    expect(rule(".demo-md-body").padding).toBe("14px 18px 16px");
    const pad = parseInt(rule(".demo-md-body.can-comment")["padding-left"] ?? "", 10);
    expect(pad).toBe(28);
    const annotations = read("styles/annotations.css");
    const offset = (selector: string) =>
      Math.abs(parseInt(new RegExp(`${selector} \\{[^}]*left: (-?\\d+)px`).exec(annotations)?.[1] ?? "NaN", 10));
    const block = offset("\\.md-add");
    const item = offset("\\.md-annot li > \\.md-add");
    const listIndent = parseInt(/\.report-md :is\(ul, ol\) \{[^}]*padding-left: (\d+)px/.exec(css)?.[1] ?? "NaN", 10);
    expect(block).toBe(20);
    expect(pad - block).toBeGreaterThanOrEqual(6);
    expect(pad + listIndent - item).toBeGreaterThanOrEqual(6);
    const taskIndent = parseInt(/\.md :is\(ul, ol\)\.md-tasks \{[^}]*padding-left: (\d+)px/.exec(css)?.[1] ?? "NaN", 10);
    const task = Math.abs(parseInt(rule(".demo-md-body.md-annot .md-tasks > li > .md-add").left ?? "", 10));
    expect(pad + taskIndent - task).toBeGreaterThanOrEqual(6);
    const quotePad = /\.report-md blockquote \{[^}]*padding: 2px 0 2px (\d+)px;[^}]*border-left: (\d+)px/.exec(css);
    const quoted = Math.abs(parseInt(rule(".demo-md-body.md-annot > blockquote > [data-md-block] > .md-add").left ?? "", 10));
    const inQuote = pad + Number(quotePad?.[1]) + Number(quotePad?.[2]) - quoted;
    expect(inQuote).toBeGreaterThanOrEqual(6);
    expect(inQuote + 18).toBeLessThanOrEqual(pad);
  });

  it("reads crisply on the sheet in both themes", () => {
    const sheet = rule(".mv-md-sheet");
    expect(sheet.background).toBe("var(--win)");
    expect(sheet.color).toBe("var(--fg)");
    expect(sheet.overflow).toBe("auto");
    expect(sheet.border).toBe("1px solid var(--line)");
    expect(rule(".mv-md-bar").position).toBe("sticky");

    const win = token("win");
    const fill = token("fill");
    const fg = token("fg");
    const fg2 = token("fg2");
    for (const theme of ["light", "dark"] as const) {
      expect(contrast(fg[theme], win[theme]), `${theme} text on the card`).toBeGreaterThanOrEqual(7);
      expect(contrast(fg[theme], fill[theme]), `${theme} text on a bar`).toBeGreaterThanOrEqual(7);
      expect(contrast(fg2[theme], fill[theme]), `${theme} label on a bar`).toBeGreaterThanOrEqual(4.5);
      expect(contrast(fg2[theme], win[theme]), `${theme} muted text on the card`).toBeGreaterThanOrEqual(4.5);
    }
  });

  it("holds no HTML sinks in the transcript renderers", () => {
    for (const file of ["components/Demo.tsx", "components/MediaViewer.tsx"]) {
      expect(read(file), file).not.toMatch(/dangerouslySetInnerHTML|\.innerHTML|<iframe|<script/);
    }
  });
});
