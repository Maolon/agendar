import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ClientContext, SnapshotStore } from "../api/store";
import type { MailPostRequest, Snapshot } from "../api/types";
import { buildFixtureSnapshot } from "../dev/fixtures";
import { channelThreads, matchesTag, threadRows } from "../state/mailbox";
import { buildSearchIndex, completeTag, parseSearchQuery, runSearch, tagFragmentAt } from "../state/search";
import { countTags, normalizeTag, unionTags } from "../state/tags";
import type { InboxSelection } from "../state/ui";
import { MailboxView } from "../views/MailboxView";
import { FakeClient, makeSnapshot } from "./fixtures";

const mailboxCss = readFileSync(
  path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../styles/mailbox.css"),
  "utf8",
);

function post(client: FakeClient, request: MailPostRequest): string {
  const result = client.mailbox.post(client.snapshot.state.projects[request.project], request);
  if ("refused" in result) throw new Error(result.refused.message);
  return result.thread_id;
}

function tag(client: FakeClient, project: string, threadId: string, tags: string[]): void {
  const result = client.mailbox.setTags(client.snapshot.state.projects[project], { project, thread_id: threadId, tags });
  if ("refused" in result) throw new Error(result.refused.message);
}

function seed(client: FakeClient) {
  const ids = {
    popover: post(client, { project: "alpha", subject: "Popover clips the list", body: "The tray popover cuts the last row" }),
    header: post(client, { project: "alpha", subject: "Header color", body: "Make the header calmer" }),
    release: post(client, { project: "alpha", subject: "Release notes", body: "Write the notes for the ui refresh" }),
    logo: post(client, { project: "beta", subject: "Logo size", body: "Make the logo bigger" }),
    plain: post(client, { project: "alpha", subject: "Nothing tagged", body: "Plain thread" }),
  };
  tag(client, "alpha", ids.popover, ["UI", "popover", "bug", "focus"]);
  tag(client, "alpha", ids.header, ["ui"]);
  tag(client, "alpha", ids.release, ["release"]);
  tag(client, "beta", ids.logo, ["ui", "brand"]);
  return ids;
}

function seeded(): { client: FakeClient; ids: ReturnType<typeof seed> } {
  const client = new FakeClient(makeSnapshot());
  return { client, ids: seed(client) };
}

function lastCall(client: FakeClient, command: string) {
  return client.calls.filter((call) => call.command === command).at(-1)?.request as Record<string, unknown> | undefined;
}

function threadTitles(snapshot: Snapshot, query: string): string[] {
  return (
    runSearch(buildSearchIndex(snapshot), query)
      .find((group) => group.kind === "thread")
      ?.hits.map((hit) => hit.item.title) ?? []
  );
}

describe("normalizeTag mirrors the core", () => {
  it("folds case, width, `#` / `tag:` prefixes and separators into one ASCII slug", () => {
    expect(normalizeTag("UI")).toBe("ui");
    expect(normalizeTag("  #Cold Wake ")).toBe("cold-wake");
    expect(normalizeTag("tag:ui_bug")).toBe("ui-bug");
    expect(normalizeTag("ＵＩ")).toBe("ui");
    expect(normalizeTag("a/b.c")).toBe("a-b-c");
    expect(normalizeTag("--x--")).toBe("x");
    expect(normalizeTag("a  --  b")).toBe("a-b");
    expect(normalizeTag("x".repeat(24))).toBe("x".repeat(24));
  });

  it("refuses non-ASCII, empty, too long and reserved words", () => {
    expect(normalizeTag("界面")).toBeNull();
    expect(normalizeTag("")).toBeNull();
    expect(normalizeTag("#")).toBeNull();
    expect(normalizeTag("x".repeat(25))).toBeNull();
    for (const word of ["open", "waiting", "resolved", "all", "untagged", "tag", "Tag:Open"]) {
      expect(normalizeTag(word)).toBeNull();
    }
  });
});

describe("parseSearchQuery", () => {
  it("pulls tag: words out, normalized, and keeps the rest as words", () => {
    expect(parseSearchQuery("tag:ui")).toEqual({ tokens: [], tags: ["ui"] });
    expect(parseSearchQuery("tag:ui tag:bug")).toEqual({ tokens: [], tags: ["ui", "bug"] });
    expect(parseSearchQuery("TAG:UI popover")).toEqual({ tokens: ["popover"], tags: ["ui"] });
    expect(parseSearchQuery("tag:Cold_Wake tag:cold-wake")).toEqual({ tokens: [], tags: ["cold-wake"] });
  });

  it("never reads #ui as a tag, and ignores a bare tag: still being typed", () => {
    expect(parseSearchQuery("#ui")).toEqual({ tokens: ["#ui"], tags: [] });
    expect(parseSearchQuery("tag:")).toEqual({ tokens: [], tags: [] });
    expect(parseSearchQuery("tag:界面").tags).toHaveLength(1);
  });

  it("finds the tag: word at the caret and completes it", () => {
    expect(tagFragmentAt("tag:u", 5)).toEqual({ start: 0, end: 5, prefix: "u" });
    expect(tagFragmentAt("popover tag:", 12)).toEqual({ start: 8, end: 12, prefix: "" });
    expect(tagFragmentAt("popover tag:ui", 3)).toBeNull();
    expect(tagFragmentAt("#ui", 3)).toBeNull();
    const fragment = tagFragmentAt("popover tag:u", 13)!;
    expect(completeTag("popover tag:u", fragment, "ui")).toEqual({ value: "popover tag:ui ", caret: 15 });
  });
});

describe("thread search", () => {
  it("indexes every thread with its project, tags and state as context", () => {
    const { client, ids } = seeded();
    const index = buildSearchIndex(client.snapshot);
    const popover = index.find((item) => item.key === `thread:alpha/${ids.popover}`)!;
    expect(popover).toMatchObject({
      kind: "thread",
      title: "Popover clips the list",
      context: ["alpha", "bug · ui · popover · focus", "Waiting"],
      open: true,
      tags: ["bug", "ui", "popover", "focus"],
      target: { kind: "thread", project: "alpha", threadId: ids.popover },
    });
  });

  it("caps one thread's indexed text at 2000 characters", () => {
    const client = new FakeClient(makeSnapshot());
    const id = post(client, { project: "alpha", subject: "Long one", body: `${"a".repeat(3990)} needle` });
    const item = buildSearchIndex(client.snapshot).find((entry) => entry.key === `thread:alpha/${id}`)!;
    expect(item.body.length).toBeLessThanOrEqual(2000 + 1);
    expect(threadTitles(client.snapshot, "needle")).toEqual([]);
  });

  it("finds threads by keyword in subject, body and tags", () => {
    const { client } = seeded();
    expect(threadTitles(client.snapshot, "logo")).toEqual(["Logo size"]);
    expect(threadTitles(client.snapshot, "calmer")).toEqual(["Header color"]);
    expect(threadTitles(client.snapshot, "brand")).toEqual(["Logo size"]);
  });

  it("keeps only threads carrying every tag: alone, AND, mixed with words", () => {
    const { client } = seeded();
    expect(threadTitles(client.snapshot, "tag:ui").sort()).toEqual(["Header color", "Logo size", "Popover clips the list"]);
    expect(threadTitles(client.snapshot, "tag:ui tag:bug")).toEqual(["Popover clips the list"]);
    expect(threadTitles(client.snapshot, "tag:ui popover")).toEqual(["Popover clips the list"]);
    expect(threadTitles(client.snapshot, "tag:UI   tag:brand")).toEqual(["Logo size"]);
    expect(threadTitles(client.snapshot, "tag:nothing-here")).toEqual([]);
    const groups = runSearch(buildSearchIndex(client.snapshot), "tag:ui");
    expect(groups.map((group) => group.kind)).toEqual(["thread"]);
  });

  it("does not treat #ui as tag syntax", () => {
    const { client } = seeded();
    expect(threadTitles(client.snapshot, "#ui")).toEqual([]);
  });

  it("ranks a tag-word match like a title match, open threads first", () => {
    const { client, ids } = seeded();
    client.mailbox.setStatus(client.snapshot.state.projects.alpha, { project: "alpha", thread_id: ids.header, status: "resolved" });
    const titles = threadTitles(client.snapshot, "tag:ui");
    expect(titles.at(-1)).toBe("Header color");
    expect(threadTitles(client.snapshot, "release")).toEqual(["Release notes"]);
  });
});

describe("tag state", () => {
  it("filters rows and the channel by tag", () => {
    const { client, ids } = seeded();
    const alpha = client.snapshot.state.projects.alpha!;
    const beta = client.snapshot.state.projects.beta!;
    expect(matchesTag(alpha.mail![ids.popover]!, "bug")).toBe(true);
    expect(matchesTag(alpha.mail![ids.plain]!, "bug")).toBe(false);
    expect(matchesTag(alpha.mail![ids.plain]!, undefined)).toBe(true);
    expect(threadRows([alpha, beta], "all", "ui").map((row) => row.thread.subject).sort()).toEqual([
      "Header color",
      "Logo size",
      "Popover clips the list",
    ]);
    expect(channelThreads(alpha, "all", "ui").map((thread) => thread.subject)).toEqual([
      "Header color",
      "Popover clips the list",
    ]);
    expect(channelThreads(alpha, "all")).toHaveLength(4);
  });

  it("counts the vocabulary like the core: most threads first, then by name; a union sums", () => {
    const { client } = seeded();
    const alpha = client.snapshot.state.projects.alpha!;
    const beta = client.snapshot.state.projects.beta!;
    expect(alpha.mail_tags?.map((entry) => [entry.tag, entry.threads])).toEqual([
      ["ui", 2],
      ["bug", 1],
      ["focus", 1],
      ["popover", 1],
      ["release", 1],
    ]);
    expect(countTags([alpha])).toEqual(alpha.mail_tags);
    expect(unionTags([alpha, beta]).slice(0, 2).map((entry) => [entry.tag, entry.threads])).toEqual([
      ["ui", 3],
      ["brand", 1],
    ]);
  });
});

describe("fixture mail_set_tags / mail_merge_tags", () => {
  it("normalizes, answers already for the same set, and never moves updated_at or read state", () => {
    const client = new FakeClient(makeSnapshot());
    const id = post(client, { project: "alpha", subject: "S", body: "B" });
    const thread = client.snapshot.state.projects.alpha!.mail![id]!;
    const before = { updated_at: thread.updated_at, needs_agent_ack: thread.needs_agent_ack };
    const first = client.mailbox.setTags(client.snapshot.state.projects.alpha, { project: "alpha", thread_id: id, tags: ["#UI", "ui", "Cold Wake"] });
    expect(first).toMatchObject({ already: false });
    expect(thread.tags).toEqual(["ui", "cold-wake"]);
    expect(thread.tags_by).toBe("human");
    expect(thread.tagged_at).toBeDefined();
    expect({ updated_at: thread.updated_at, needs_agent_ack: thread.needs_agent_ack }).toEqual(before);
    expect(client.mailbox.setTags(client.snapshot.state.projects.alpha, { project: "alpha", thread_id: id, tags: ["ui", "cold-wake"] })).toEqual({
      event_id: null,
      already: true,
    });
    client.mailbox.setTags(client.snapshot.state.projects.alpha, { project: "alpha", thread_id: id, tags: [] });
    expect(thread.tags).toBeUndefined();
  });

  it("refuses a fifth tag, a non-slug and a reserved word", async () => {
    const client = new FakeClient(makeSnapshot());
    const id = post(client, { project: "alpha", subject: "S", body: "B" });
    for (const tags of [["a", "b", "c", "d", "e"], ["界面"], ["open"]]) {
      await expect(client.mailSetTags({ project: "alpha", thread_id: id, tags })).rejects.toMatchObject({ code: "E_VALIDATION" });
    }
  });

  it("merges tags into another and undoes the alias", async () => {
    const { client, ids } = seeded();
    const alpha = client.snapshot.state.projects.alpha!;
    const merged = await client.mailMergeTags({ project: "alpha", from: ["popover", "focus"], to: "ui" });
    expect(merged).toMatchObject({ from: ["popover", "focus"], to: "ui", already: false });
    expect(alpha.mail![ids.popover]!.tags).toEqual(["bug", "ui"]);
    expect(alpha.mail_tag_aliases).toEqual({ popover: "ui", focus: "ui" });
    expect(await client.mailMergeTags({ project: "alpha", from: ["popover"], to: "ui" })).toMatchObject({ already: true, event_id: null });
    await client.mailMergeTags({ project: "alpha", from: ["popover"], to: "popover" });
    expect(alpha.mail_tag_aliases).toEqual({ focus: "ui" });
    expect(alpha.mail![ids.popover]!.tags).toEqual(["bug", "ui", "popover"]);
  });

  it("seeds tagged threads in the dev fixture snapshot", () => {
    const panes = buildFixtureSnapshot().state.projects.panes!;
    const threads = Object.values(panes.mail ?? {});
    expect(threads.some((thread) => thread.tags?.length === 4)).toBe(true);
    expect(threads.some((thread) => !thread.tags)).toBe(true);
    expect(panes.mail_tags?.[0]).toMatchObject({ tag: "bug", threads: 2 });
  });
});

describe("tag styling", () => {
  it("draws tags neutral and square-cornered, never amber", () => {
    const block = (selector: string) => {
      const at = mailboxCss.indexOf(`\n${selector} {`);
      expect(at).toBeGreaterThan(-1);
      return mailboxCss.slice(at, mailboxCss.indexOf("}", at));
    };
    const pill = block(".mb-tag.topic");
    expect(pill).toContain("border-radius: 4px");
    expect(pill).toContain("color: var(--fg3)");
    expect(pill).toContain("border: 1px solid var(--line)");
    expect(pill).toContain("font-size: 11px");
    const section = mailboxCss.indexOf("\n.mb-tag.topic {");
    expect(section).toBeGreaterThan(0);
    expect(mailboxCss.slice(section)).not.toMatch(/amber/);
  });
});

function Harness({ client, initial, embedded = false }: { client: FakeClient; initial: InboxSelection; embedded?: boolean }) {
  const [selection, setSelection] = useState<InboxSelection>(initial);
  const [, setTick] = useState(0);
  return (
    <ClientContext.Provider value={client}>
      <div data-testid="selection" data-tag={selection.tag ?? ""} data-thread={selection.threadId ?? ""} />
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

function cardTitles(): string[] {
  return [...document.querySelectorAll<HTMLElement>(".tc .sm-lead")].map((node) => node.textContent ?? "");
}

function selected(): { tag: string; thread: string } {
  const node = screen.getByTestId("selection");
  return { tag: node.dataset.tag ?? "", thread: node.dataset.thread ?? "" };
}

describe("Threads tag filter and pills", () => {
  it("filters All Threads from the quiet Tags button and clears it with ×", async () => {
    const { client } = seeded();
    const user = userEvent.setup();
    render(<Harness client={client} initial={{ kind: "inbox" }} />);
    expect(cardTitles()).toHaveLength(5);

    const button = screen.getByRole("button", { name: "Tags" });
    expect(button.closest(".all-top")).not.toBeNull();
    await user.click(button);
    const list = screen.getByRole("listbox", { name: "Tags" });
    const names = within(list)
      .getAllByRole("option")
      .map((option) => option.textContent);
    expect(names.slice(0, 6)).toEqual(["feature0", "bug1", "question0", "polish0", "plan0", "ui3"]);
    expect([...list.querySelectorAll(".mb-tagfilter-sec")].map((node) => node.textContent)).toEqual(["Type", "Scope"]);
    await user.type(screen.getByRole("textbox", { name: "Filter by tag" }), "bra");
    expect(within(list).getAllByRole("option").map((option) => option.textContent)).toEqual(["brand1"]);
    await user.keyboard("{Enter}");

    expect(selected().tag).toBe("brand");
    expect(cardTitles()).toEqual(["Logo size"]);
    expect(screen.getByRole("button", { name: "brand", pressed: true })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Clear tag filter" }));
    expect(selected().tag).toBe("");
    expect(cardTitles()).toHaveLength(5);
  });

  it("shows at most three pills and +1 on a card, and a pill filters by its tag", async () => {
    const { client, ids } = seeded();
    const user = userEvent.setup();
    render(<Harness client={client} initial={{ kind: "inbox" }} />);
    const card = document.querySelector<HTMLElement>(`.tc[data-thread="${ids.popover}"]`)!;
    const header = card.querySelector<HTMLElement>(".tc-h")!;
    const pills = within(header).getAllByRole("button", { name: /^(ui|popover|bug|focus)$/ });
    expect(pills.map((pill) => pill.textContent)).toEqual(["bug", "ui", "popover"]);
    expect(pills[0]).toHaveAttribute("data-triage", "true");
    expect(pills[1]).not.toHaveAttribute("data-triage");
    expect(header.querySelector(".mb-tag-more")).toHaveTextContent("+1");
    expect(header.querySelector(".mb-tag-more")).toHaveAttribute("title", "focus");
    for (const pill of pills) expect(pill.textContent).not.toContain("#");

    await user.click(within(header).getByRole("button", { name: "bug" }));
    expect(selected().tag).toBe("bug");
    expect(cardTitles()).toEqual(["Popover clips the list"]);
  });

  it("filters a project's channel, with pills on its opening messages", async () => {
    const { client, ids } = seeded();
    const user = userEvent.setup();
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    const message = document.querySelector<HTMLElement>(`[data-thread="${ids.header}"] .sm-h`)!;
    await user.click(within(message).getByRole("button", { name: "ui" }));
    expect(selected().tag).toBe("ui");
    const shown = [...document.querySelectorAll<HTMLElement>(".chan-msgs > li")].map((item) => item.dataset.thread);
    expect(shown).toEqual([ids.header, ids.popover]);
    await user.click(screen.getByRole("button", { name: "ui", pressed: true }));
    const options = within(screen.getByRole("listbox", { name: "Tags" })).getAllByRole("option");
    expect(options.map((option) => option.querySelector(".mb-tagfilter-name")?.textContent)).not.toContain("brand");
  });
});

describe("thread pane tags and MailTagEditor", () => {
  function openPane(threadId: string) {
    const { client, ids } = seeded();
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha", threadId: ids[threadId as keyof typeof ids] }} embedded />);
    return { client, ids, pane: screen.getByRole("complementary", { name: "Thread" }) };
  }

  it("shows every tag under the header; a tag pill filters the channel", async () => {
    const user = userEvent.setup();
    const { pane, ids } = openPane("popover");
    const row = pane.querySelector<HTMLElement>(".td-tags")!;
    expect(within(row).getAllByRole("button", { name: /^(ui|popover|bug|focus)$/ }).map((pill) => pill.textContent)).toEqual([
      "bug",
      "ui",
      "popover",
      "focus",
    ]);
    await user.click(within(row).getByRole("button", { name: "popover" }));
    expect(selected()).toEqual({ tag: "popover", thread: ids.popover });
  });

  it("adds an existing tag and a new one with Create, then saves the whole set", async () => {
    const user = userEvent.setup();
    const { client, pane, ids } = openPane("header");
    await user.click(within(pane).getByRole("button", { name: "Edit tags" }));
    const field = within(pane).getByRole("combobox", { name: "Add tag" });
    expect(field).toHaveFocus();

    await user.type(field, "pop");
    const list = within(pane).getByRole("listbox", { name: "Tags" });
    const [create, popover] = within(list).getAllByRole("option");
    expect(create).toHaveTextContent("Create “pop”");
    expect(popover).toHaveTextContent("popover");
    expect(popover).toHaveAttribute("aria-selected", "true");
    await user.keyboard("{Enter}");
    await waitFor(() => expect(lastCall(client, "mail_set_tags")).toEqual({ project: "alpha", thread_id: ids.header, tags: ["ui", "popover"] }));

    await user.type(field, "Dark Mode");
    const fresh = within(pane).getAllByRole("option")[0]!;
    expect(fresh).toHaveTextContent("Create “dark-mode”");
    await user.keyboard("{Enter}");
    await waitFor(() => expect(lastCall(client, "mail_set_tags")).toMatchObject({ tags: ["ui", "popover", "dark-mode"] }));
    expect(client.snapshot.state.projects.alpha!.mail![ids.header]!.tags).toEqual(["ui", "popover", "dark-mode"]);
  });

  it("stops at four tags, removes with Backspace and ×, and says why a word is not a tag", async () => {
    const user = userEvent.setup();
    const { client, pane } = openPane("popover");
    await user.click(within(pane).getByRole("button", { name: "Edit tags" }));
    const field = within(pane).getByRole("combobox", { name: "Add tag" });
    expect(within(pane).getByText("At most 4 tags", { selector: ".mb-tagedit-hint" })).toBeInTheDocument();
    expect(field).toHaveAttribute("readonly");
    expect(within(pane).queryByRole("listbox")).not.toBeInTheDocument();

    await user.keyboard("{Backspace}");
    await waitFor(() => expect(lastCall(client, "mail_set_tags")).toMatchObject({ tags: ["bug", "ui", "popover"] }));
    expect(field).not.toHaveAttribute("readonly");

    await user.click(within(pane).getByRole("button", { name: "Remove popover" }));
    await waitFor(() => expect(lastCall(client, "mail_set_tags")).toMatchObject({ tags: ["bug", "ui"] }));

    await user.type(field, "界面");
    expect(within(pane).getByText("Use a–z, 0–9 and dashes")).toBeInTheDocument();
    expect(field).toHaveAttribute("aria-invalid", "true");
  });

  it("shows a refused save honestly and puts the chips back", async () => {
    const user = userEvent.setup();
    const { client, pane } = openPane("header");
    client.mailError = new Error("The Vault is read-only.");
    await user.click(within(pane).getByRole("button", { name: "Edit tags" }));
    await user.type(within(pane).getByRole("combobox", { name: "Add tag" }), "bug{Enter}");
    expect(await within(pane).findByRole("alert")).toHaveTextContent("The Vault is read-only.");
    expect(within(pane).queryByText("bug", { selector: ".mb-tagedit-chip" })).not.toBeInTheDocument();
  });

  it("closes the editor on Escape without closing the pane", async () => {
    const user = userEvent.setup();
    const { pane } = openPane("header");
    await user.click(within(pane).getByRole("button", { name: "Edit tags" }));
    await user.keyboard("{Escape}");
    expect(within(pane).queryByRole("combobox", { name: "Add tag" })).not.toBeInTheDocument();
    expect(screen.getByRole("complementary", { name: "Thread" })).toBeInTheDocument();
  });

  it("offers no editor without write access", () => {
    const { client, ids } = seeded();
    render(
      <ClientContext.Provider value={client}>
        <MailboxView
          snapshot={client.snapshot}
          selection={{ kind: "inbox", project: "alpha", threadId: ids.plain }}
          canMutate={false}
          embedded
          onNavigate={vi.fn()}
          onOpenProject={vi.fn()}
          onOpenStep={vi.fn()}
          onRefresh={vi.fn()}
        />
      </ClientContext.Provider>,
    );
    expect(screen.queryByRole("button", { name: "Edit tags" })).not.toBeInTheDocument();
    expect(document.querySelector(".td-tags")).toBeNull();
  });
});

describe("⌘K search over threads", () => {
  async function setup() {
    const { client, ids } = seeded();
    const store = new SnapshotStore(client);
    render(<App client={client} store={store} surface="main" />);
    await screen.findByRole("heading", { name: "Now" });
    const user = userEvent.setup();
    const input = screen.getByRole("combobox", { name: "Search everything" });
    return { client, ids, user, input };
  }

  it("finds a thread by keyword under Threads and opens it in Threads", async () => {
    const { user, input, ids } = await setup();
    await user.click(input);
    await user.type(input, "calmer");
    const list = await screen.findByRole("listbox", { name: "Search results" });
    const group = within(list).getByRole("group", { name: /Threads/ });
    const option = within(group).getByRole("option", { name: /Header color/ });
    expect(option).toHaveTextContent("alpha · ui · Waiting");
    await user.click(option);
    expect(await screen.findByRole("heading", { name: "Threads", level: 1 })).toBeInTheDocument();
    await waitFor(() => expect(document.querySelector(`.tc[data-thread="${ids.header}"]`)).toHaveAttribute("data-current", "true"));
  });

  it("suggests tags with counts after tag:, completes one and lists its threads", async () => {
    const { user, input } = await setup();
    await user.click(input);
    await user.type(input, "tag:");
    const tags = await screen.findByRole("listbox", { name: "Tags" });
    const options = within(tags).getAllByRole("option");
    expect(options.length).toBeLessThanOrEqual(8);
    expect(options[0]).toHaveTextContent(/^ui3$/);
    await user.type(input, "po");
    expect(within(tags).getAllByRole("option").map((option) => option.textContent)).toEqual(["popover1"]);
    await user.keyboard("{Enter}");
    expect(input).toHaveValue("tag:popover ");
    await waitFor(() => {
      const list = screen.getByRole("listbox", { name: "Search results" });
      expect(within(list).getAllByRole("option").map((option) => option.querySelector(".sr-title")?.textContent)).toEqual([
        "Popover clips the list",
      ]);
    });
  });

  it("lists every thread carrying tag:ui with no other words", async () => {
    const { user, input } = await setup();
    await user.click(input);
    await user.type(input, "tag:ui ");
    await waitFor(() => {
      const list = screen.getByRole("listbox", { name: "Search results" });
      const titles = within(list)
        .getAllByRole("option")
        .map((option) => option.querySelector(".sr-title")?.textContent);
      expect(titles.sort()).toEqual(["Header color", "Logo size", "Popover clips the list"]);
    });
  });

  it("shows no tag suggestions for #", async () => {
    const { user, input } = await setup();
    await user.click(input);
    await user.type(input, "#u");
    expect(screen.queryByRole("listbox", { name: "Tags" })).not.toBeInTheDocument();
  });
});
