import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { App } from "../App";
import { SnapshotStore } from "../api/store";
import {
  durableSelection,
  loadLastPage,
  rememberedThreads,
  saveLastPage,
  saveProjectPage,
  withRememberedTab,
} from "../state/lastPage";
import { LOCAL_KEYS, readText, writeText } from "../state/localStore";
import { FakeClient, makeSnapshot } from "./fixtures";

describe("last page store", () => {
  it("keeps only what is worth reopening", () => {
    expect(durableSelection({ kind: "project", id: "alpha", tab: "threads", point: "x" })).toEqual({
      kind: "project",
      id: "alpha",
      tab: "threads",
    });
    expect(durableSelection({ kind: "inbox", project: "alpha", threadId: "t1", tag: "bug", compose: true, composeNode: "n" })).toEqual({
      kind: "inbox",
      project: "alpha",
      threadId: "t1",
      tag: "bug",
    });
    saveLastPage({ kind: "settings", id: "about" });
    expect(loadLastPage()).toEqual({ kind: "settings", id: "about" });
  });

  it("ignores unreadable or foreign values", () => {
    writeText(LOCAL_KEYS.lastPage, "{not json");
    expect(loadLastPage()).toBeNull();
    writeText(LOCAL_KEYS.lastPage, JSON.stringify({ kind: "project", id: "alpha", tab: "nope" }));
    expect(loadLastPage()).toEqual({ kind: "project", id: "alpha" });
    writeText(LOCAL_KEYS.projectPages, JSON.stringify({ alpha: { tab: 3 } }));
    expect(rememberedThreads("alpha")).toEqual({ kind: "inbox", project: "alpha" });
  });

  it("returns a project to its last tab, except deep links, explicit tabs and a click on the open project", () => {
    saveProjectPage("alpha", { tab: "threads" });
    expect(withRememberedTab({ kind: "project", id: "alpha" }, null)).toEqual({ kind: "project", id: "alpha", tab: "threads" });
    expect(withRememberedTab({ kind: "project", id: "alpha", point: "p" }, null)).toEqual({ kind: "project", id: "alpha", point: "p" });
    expect(withRememberedTab({ kind: "project", id: "alpha", tab: "agents" }, null)).toEqual({ kind: "project", id: "alpha", tab: "agents" });
    expect(withRememberedTab({ kind: "project", id: "alpha" }, { kind: "project", id: "alpha", tab: "threads" })).toEqual({
      kind: "project",
      id: "alpha",
    });
    expect(withRememberedTab({ kind: "project", id: "beta" }, null)).toEqual({ kind: "project", id: "beta" });
  });

  it("merges the open thread and tag into the project's page", () => {
    saveProjectPage("alpha", { tab: "threads" });
    saveProjectPage("alpha", { threadId: "t1", tag: "bug" });
    expect(rememberedThreads("alpha")).toEqual({ kind: "inbox", project: "alpha", threadId: "t1", tag: "bug" });
    saveProjectPage("alpha", { threadId: undefined, tag: undefined });
    expect(rememberedThreads("alpha")).toEqual({ kind: "inbox", project: "alpha" });
  });
});

describe("the app remembers where the human was", () => {
  it("reopens the last page on launch", async () => {
    saveLastPage({ kind: "inbox" });
    const client = new FakeClient(makeSnapshot());
    render(<App client={client} store={new SnapshotStore(client)} surface="main" />);
    expect(await screen.findByRole("heading", { name: "Threads", level: 1 })).toBeInTheDocument();
  });

  it("falls back to Now when the remembered project is gone", async () => {
    saveLastPage({ kind: "project", id: "no-such-project", tab: "threads" });
    const client = new FakeClient(makeSnapshot());
    render(<App client={client} store={new SnapshotStore(client)} surface="main" />);
    expect(await screen.findByRole("heading", { name: "Now" })).toBeInTheDocument();
  });

  it("the popover neither restores nor records", async () => {
    saveLastPage({ kind: "inbox" });
    const client = new FakeClient(makeSnapshot());
    render(<App client={client} store={new SnapshotStore(client)} surface="popover" />);
    await waitFor(() => expect(readText(LOCAL_KEYS.lastPage)).toBe(JSON.stringify({ kind: "inbox" })));
  });

  it("opens a project from the sidebar on the tab last used there", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    render(<App client={client} store={new SnapshotStore(client)} surface="main" />);
    await screen.findByRole("heading", { name: "Now" });
    const row = () => document.querySelector<HTMLElement>('[data-row="project:alpha"]')!;
    const tab = (name: string) => document.querySelector<HTMLElement>(`[data-project-tab="${name}"]`);

    await user.click(row());
    await waitFor(() => expect(tab("radar")).toHaveAttribute("aria-selected", "true"));
    await user.click(tab("agents")!);
    await waitFor(() => expect(tab("agents")).toHaveAttribute("aria-selected", "true"));

    await user.click(document.querySelector<HTMLElement>('[data-row="inbox"]')!);
    await screen.findByRole("heading", { name: "Threads", level: 1 });
    await user.click(row());
    await waitFor(() => expect(tab("agents")).toHaveAttribute("aria-selected", "true"));
    await user.click(row());
    await waitFor(() => expect(tab("radar")).toHaveAttribute("aria-selected", "true"));
  });
});
