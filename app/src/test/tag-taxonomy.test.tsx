import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { MailPostRequest, ProjectMailTag } from "../api/types";
import { ChannelComposer } from "../components/ChannelComposer";
import { MailTagEditor } from "../components/MailTagEditor";
import { TagFilter, TagPills } from "../components/TagPill";
import {
  isTriageTag,
  normalizeTag,
  normalizeTagSlug,
  orderTags,
  STANDARD_TRIAGE_TAGS,
  withStandardTriageTags,
} from "../state/tags";
import { FakeClient, makeSnapshot } from "./fixtures";

function entry(tag: string, threads: number): ProjectMailTag {
  return { tag, threads, open_threads: threads, last_used_at: "2026-11-01T00:00:00.000Z" };
}

function post(client: FakeClient, request: MailPostRequest): string {
  const result = client.mailbox.post(client.snapshot.state.projects[request.project], request);
  if ("refused" in result) throw new Error(result.refused.message);
  return result.thread_id;
}

describe("tags.ts triage taxonomy", () => {
  it("lists the five standard triage tags", () => {
    expect(STANDARD_TRIAGE_TAGS).toEqual(["feature", "bug", "question", "polish", "plan"]);
    for (const tag of STANDARD_TRIAGE_TAGS) expect(isTriageTag(tag)).toBe(true);
    expect(isTriageTag("ui")).toBe(false);
    expect(isTriageTag("bugs")).toBe(false);
  });

  it("maps explicit human intent onto the triage tags, like the core", () => {
    expect(normalizeTag("feature request")).toBe("feature");
    expect(normalizeTag("Feature-Requests")).toBe("feature");
    expect(normalizeTag("#feat")).toBe("feature");
    expect(normalizeTag("bug report")).toBe("bug");
    expect(normalizeTag("bug_reports")).toBe("bug");
    expect(normalizeTag("BugFix")).toBe("bug");
    expect(normalizeTag("Bug")).toBe("bug");
    expect(normalizeTag("bugs")).toBe("bugs");
    expect(normalizeTag("featured")).toBe("featured");
    expect(normalizeTagSlug("feature request")).toBe("feature-request");
  });

  it("orders triage tags first in canonical order, scope tags as given", () => {
    expect(orderTags(["ui", "ios", "feature"])).toEqual(["feature", "ui", "ios"]);
    expect(orderTags(["watch", "polish", "cli", "bug"])).toEqual(["bug", "polish", "watch", "cli"]);
    expect(orderTags(["ui", "cli"])).toEqual(["ui", "cli"]);
    expect(orderTags([])).toEqual([]);
  });

  it("puts every standard triage tag first with its real count or 0, then scope tags by count and name", () => {
    const vocab = [entry("ui", 3), entry("bug", 2), entry("cli", 3), entry("ios", 1)];
    expect(withStandardTriageTags(vocab).map((item) => [item.tag, item.threads])).toEqual([
      ["feature", 0],
      ["bug", 2],
      ["question", 0],
      ["polish", 0],
      ["plan", 0],
      ["cli", 3],
      ["ui", 3],
      ["ios", 1],
    ]);
    expect(vocab.map((item) => item.tag)).toEqual(["ui", "bug", "cli", "ios"]);
    expect(withStandardTriageTags([]).map((item) => item.tag)).toEqual(["feature", "bug", "question", "polish", "plan"]);
  });
});

describe("TagPills and TagFilter lead with triage tags", () => {
  it("shows triage pills first with data-triage, never folded behind +N", () => {
    render(<TagPills tags={["ui", "ios", "cli", "feature"]} />);
    const pills = [...document.querySelectorAll<HTMLElement>(".mb-tag.topic")];
    expect(pills.map((pill) => pill.textContent)).toEqual(["feature", "ui", "ios"]);
    expect(pills[0]).toHaveAttribute("data-triage", "true");
    expect(pills[1]).not.toHaveAttribute("data-triage");
    expect(document.querySelector(".mb-tag-more")).toHaveAttribute("title", "cli");
  });

  it("lists Type (with 0 counts) above Scope and moves across both with the arrows", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<TagFilter value={undefined} tags={[entry("ui", 2), entry("bug", 1)]} onChange={onChange} />);
    await user.click(screen.getByRole("button", { name: "Tags" }));
    const list = screen.getByRole("listbox", { name: "Tags" });
    const options = within(list).getAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual(["feature0", "bug1", "question0", "polish0", "plan0", "ui2"]);
    expect(options.slice(0, 5).every((option) => option.dataset.triage === "true")).toBe(true);
    expect(options[5]).not.toHaveAttribute("data-triage");
    expect([...list.querySelectorAll(".mb-tagfilter-sec")].map((node) => node.textContent)).toEqual(["Type", "Scope"]);
    await user.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}{Enter}");
    expect(onChange).toHaveBeenLastCalledWith("ui");
  });

  it("filters both sections by the typed word", async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<TagFilter value={undefined} tags={[entry("ui", 2), entry("polish-copy", 1)]} onChange={onChange} />);
    await user.click(screen.getByRole("button", { name: "Tags" }));
    await user.type(screen.getByRole("textbox", { name: "Filter by tag" }), "pol");
    const list = screen.getByRole("listbox", { name: "Tags" });
    expect(within(list).getAllByRole("option").map((option) => option.textContent)).toEqual(["polish0", "polish-copy1"]);
    await user.keyboard("{Enter}");
    expect(onChange).toHaveBeenLastCalledWith("polish");
    await user.click(screen.getByRole("button", { name: "Tags" }));
    await user.type(screen.getByRole("textbox", { name: "Filter by tag" }), "u");
    expect(within(screen.getByRole("listbox", { name: "Tags" })).getAllByRole("option").map((option) => option.textContent)).toEqual([
      "ui2",
      "feature0",
      "bug0",
      "question0",
    ]);
  });
});

describe("MailTagEditor offers the built-in triage tags", () => {
  function editor() {
    const client = new FakeClient(makeSnapshot());
    const id = post(client, { project: "alpha", subject: "Dark mode", body: "Feature request: dark mode" });
    const project = client.snapshot.state.projects.alpha!;
    const onRefresh = vi.fn();
    render(
      <ClientContext.Provider value={client}>
        <MailTagEditor project={project} thread={project.mail![id]!} onDone={vi.fn()} onRefresh={onRefresh} />
      </ClientContext.Provider>,
    );
    return { client, id };
  }

  it("tops a brand-new project's suggestions with the triage tags, never as Create, one click each", async () => {
    const user = userEvent.setup();
    const { client, id } = editor();
    const list = screen.getByRole("listbox", { name: "Tags" });
    const options = within(list).getAllByRole("option");
    expect(options.map((option) => option.textContent)).toEqual(["feature0", "bug0", "question0", "polish0", "plan0"]);
    expect(options.some((option) => option.dataset.new === "true")).toBe(false);
    await user.click(options[0]!);
    await waitFor(() =>
      expect(client.calls.filter((call) => call.command === "mail_set_tags").at(-1)?.request).toEqual({
        project: "alpha",
        thread_id: id,
        tags: ["feature"],
      }),
    );
  });

  it("reads a typed `feature request` as the built-in tag, with no Create", async () => {
    const user = userEvent.setup();
    const { client, id } = editor();
    await user.type(screen.getByRole("combobox", { name: "Add tag" }), "ios{Enter}");
    await waitFor(() => expect(client.snapshot.state.projects.alpha!.mail![id]!.tags).toEqual(["ios"]));
    await user.type(screen.getByRole("combobox", { name: "Add tag" }), "feature request");
    const options = within(screen.getByRole("listbox", { name: "Tags" })).getAllByRole("option");
    expect(options.some((option) => option.dataset.new === "true")).toBe(false);
    await user.keyboard("{Enter}");
    await waitFor(() =>
      expect(client.calls.filter((call) => call.command === "mail_set_tags").at(-1)?.request).toMatchObject({
        tags: ["feature", "ios"],
      }),
    );
  });
});

describe("ChannelComposer quick tags", () => {
  function composer(client = new FakeClient(makeSnapshot())) {
    const onSent = vi.fn();
    render(
      <ClientContext.Provider value={client}>
        <ChannelComposer snapshot={client.snapshot} project="alpha" canMutate onSent={onSent} />
      </ClientContext.Provider>,
    );
    return { client, onSent };
  }

  it("posts the thread, then sets the picked tags triage first, and clears the picks", async () => {
    const user = userEvent.setup();
    const { client, onSent } = composer();
    await user.click(screen.getByRole("button", { name: "Tag this thread" }));
    const menu = screen.getByRole("listbox", { name: "Tag this thread" });
    const choices = within(menu).getAllByRole("option");
    expect(choices.slice(0, 5).map((option) => option.textContent)).toEqual(["feature", "bug", "question", "polish", "plan"]);
    expect(choices[0]).toHaveAttribute("data-triage", "true");
    await user.click(within(menu).getByRole("button", { name: "feature" }));
    expect(within(menu).getByRole("option", { name: "feature" })).toHaveAttribute("aria-selected", "true");
    await user.keyboard("{Escape}");
    const chip = document.querySelector<HTMLElement>('.cc-tag.topic[data-thread-tag="feature"]')!;
    expect(chip).toHaveAttribute("data-triage", "true");
    expect(within(chip).getByRole("button", { name: "Remove feature" })).toBeInTheDocument();

    await user.type(screen.getByRole("textbox"), "Please add a dark mode");
    await user.click(screen.getByRole("button", { name: /^Send/ }));
    await waitFor(() => expect(onSent).toHaveBeenCalled());
    const commands = client.calls.map((call) => call.command).filter((command) => command.startsWith("mail_"));
    expect(commands).toEqual(["mail_post", "mail_set_tags"]);
    const posted = onSent.mock.calls[0]![1] as string;
    expect(client.calls.find((call) => call.command === "mail_set_tags")?.request).toEqual({
      project: "alpha",
      thread_id: posted,
      tags: ["feature"],
    });
    expect(client.snapshot.state.projects.alpha!.mail![posted]!.tags).toEqual(["feature"]);
    expect(document.querySelector(".cc-tag.topic")).toBeNull();
  });

  it("orders several picks triage first and removes one with ×", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const seeded = post(client, { project: "alpha", subject: "Old", body: "Old" });
    client.mailbox.setTags(client.snapshot.state.projects.alpha, { project: "alpha", thread_id: seeded, tags: ["ios"] });
    const { onSent } = composer(client);
    await user.click(screen.getByRole("button", { name: "Tag this thread" }));
    const menu = screen.getByRole("listbox", { name: "Tag this thread" });
    expect([...menu.querySelectorAll(".cc-tagpick-sec")].map((node) => node.textContent)).toEqual(["Type", "Scope"]);
    await user.click(within(menu).getByRole("button", { name: /^ios/ }));
    await user.click(within(menu).getByRole("button", { name: "bug" }));
    await user.click(within(menu).getByRole("button", { name: "polish" }));
    await user.keyboard("{Escape}");
    expect([...document.querySelectorAll<HTMLElement>(".cc-tag.topic")].map((node) => node.dataset.threadTag)).toEqual([
      "bug",
      "polish",
      "ios",
    ]);
    await user.click(screen.getByRole("button", { name: "Remove polish" }));
    await user.type(screen.getByRole("textbox"), "The app crashes on launch");
    await user.click(screen.getByRole("button", { name: /^Send/ }));
    await waitFor(() => expect(onSent).toHaveBeenCalled());
    expect(client.calls.filter((call) => call.command === "mail_set_tags").at(-1)?.request).toMatchObject({ tags: ["bug", "ios"] });
  });

  it("keeps the posted thread and says so when the tags fail to save", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    vi.spyOn(client, "mailSetTags").mockRejectedValueOnce(new Error("The Vault is read-only."));
    const { onSent } = composer(client);
    await user.click(screen.getByRole("button", { name: "Tag this thread" }));
    await user.click(within(screen.getByRole("listbox", { name: "Tag this thread" })).getByRole("button", { name: "bug" }));
    await user.keyboard("{Escape}");
    await user.type(screen.getByRole("textbox"), "Crash on launch");
    await user.click(screen.getByRole("button", { name: /^Send/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Sent, but the tags were not saved: The Vault is read-only.");
    expect(onSent).toHaveBeenCalledTimes(1);
    const posted = onSent.mock.calls[0]![1] as string;
    expect(client.snapshot.state.projects.alpha!.mail![posted]).toBeDefined();
    expect(screen.getByRole("textbox")).toHaveValue("");
  });

  it("sends without a tag call when nothing is picked", async () => {
    const user = userEvent.setup();
    const { client, onSent } = composer();
    await user.type(screen.getByRole("textbox"), "Just a note");
    await user.click(screen.getByRole("button", { name: /^Send/ }));
    await waitFor(() => expect(onSent).toHaveBeenCalled());
    expect(client.calls.some((call) => call.command === "mail_set_tags")).toBe(false);
  });
});
