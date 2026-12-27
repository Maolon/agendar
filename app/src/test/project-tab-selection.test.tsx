import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";
import { App } from "../App";
import { ClientContext, SnapshotStore } from "../api/store";
import { viewTransitionKey } from "../motion/grammar";
import type { Selection } from "../state/ui";
import { Project } from "../views/Project";
import { FakeClient, makeSnapshot, projectProps } from "./fixtures";

afterEach(cleanup);

async function setup(seed?: (client: FakeClient) => void) {
  const client = new FakeClient(makeSnapshot());
  seed?.(client);
  const store = new SnapshotStore(client);
  render(<App client={client} store={store} surface="main" />);
  await screen.findByRole("heading", { name: "Now" });
  return { client, store };
}

function sidebarRow(row: string): HTMLElement {
  const element = document.querySelector<HTMLElement>(`[data-row="${row}"]`);
  if (!element) throw new Error(`no sidebar row ${row}`);
  return element;
}

function workingRow(key: string): HTMLElement {
  const element = within(screen.getByTestId("working-now"))
    .queryAllByRole("button")
    .find((button) => button.dataset.working === key);
  if (!element) throw new Error(`no Working now row ${key}`);
  return element;
}

function onThreads(): boolean {
  return document.querySelector(".view.pthreads") !== null;
}

function nowCard(node: string): HTMLElement | null {
  return document.querySelector<HTMLElement>(`.ncard[data-feat="${node}"]`);
}

async function expectRadarWithStep(node: string) {
  await waitFor(() => expect(onThreads()).toBe(false));
  expect(screen.getByRole("tab", { name: /^Radar/ })).toHaveAttribute("aria-selected", "true");
  expect(screen.getByRole("tab", { name: /^Threads/ })).toHaveAttribute("aria-selected", "false");
  await waitFor(() => expect(nowCard(node)).not.toBeNull());
  expect(nowCard(node)).toHaveAttribute("aria-pressed", "true");
  expect(document.querySelector(".view.inspecting")).not.toBeNull();
}

async function openProject(user: ReturnType<typeof userEvent.setup>, slug: string) {
  await user.click(sidebarRow(`project:${slug}`));
  await screen.findByRole("heading", { name: slug, level: 2 });
}

describe("project tab in the selection", () => {
  it("Working now for the open project leaves its Threads tab for Radar with the step selected", async () => {
    const user = userEvent.setup();
    await setup();
    await openProject(user, "alpha");
    await user.click(screen.getByRole("tab", { name: /^Threads/ }));
    expect(onThreads()).toBe(true);
    expect(screen.getByRole("tab", { name: /^Threads/ })).toHaveAttribute("aria-selected", "true");

    await user.click(workingRow("alpha/core/one"));
    await expectRadarWithStep("core/one");
    expect(screen.getByRole("heading", { name: "alpha", level: 2 })).toBeInTheDocument();
  });

  it("Working now for another project from a project's Threads tab opens that project's Radar", async () => {
    const user = userEvent.setup();
    await setup();
    await openProject(user, "alpha");
    await user.click(screen.getByRole("tab", { name: /^Threads/ }));
    expect(onThreads()).toBe(true);

    await user.click(workingRow("beta/core/one"));
    await screen.findByRole("heading", { name: "beta", level: 2 });
    await expectRadarWithStep("core/one");
  });

  it("Working now from All Threads opens the project on Radar with the step selected", async () => {
    const user = userEvent.setup();
    await setup();
    await user.click(sidebarRow("inbox"));
    await screen.findByRole("heading", { name: "Threads", level: 1 });

    await user.click(workingRow("alpha/core/one"));
    await screen.findByRole("heading", { name: "alpha", level: 2 });
    await expectRadarWithStep("core/one");
  });

  it("a project opened from All Threads lands on Threads, then its sidebar row returns to Radar", async () => {
    const user = userEvent.setup();
    await setup((client) => {
      const posted = client.mailbox.post(client.snapshot.state.projects.alpha!, {
        project: "alpha",
        subject: "Header overlap",
        body: "The header overlaps the list",
      });
      if ("refused" in posted) throw new Error(posted.refused.message);
    });
    await user.click(sidebarRow("inbox"));
    await screen.findByRole("heading", { name: "Threads", level: 1 });
    await waitFor(() => expect(document.querySelector(".tc")).not.toBeNull());

    await user.click(within(document.querySelector<HTMLElement>(".tc")!).getByRole("button", { name: "# alpha" }));
    await screen.findByRole("heading", { name: "alpha", level: 2 });
    expect(onThreads()).toBe(true);
    expect(screen.getByRole("tab", { name: /^Threads/ })).toHaveAttribute("aria-selected", "true");
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(onThreads()).toBe(true);

    await user.click(sidebarRow("project:alpha"));
    await waitFor(() => expect(onThreads()).toBe(false));
    expect(screen.getByRole("tab", { name: /^Radar/ })).toHaveAttribute("aria-selected", "true");
    expect(document.querySelector(".phead")).not.toBeNull();

    await user.click(workingRow("alpha/core/one"));
    await expectRadarWithStep("core/one");
  });

  it("the sidebar row of the open project returns its Threads tab to Radar", async () => {
    const user = userEvent.setup();
    await setup();
    await openProject(user, "alpha");
    await user.click(screen.getByRole("tab", { name: /^Threads/ }));
    expect(onThreads()).toBe(true);

    await user.click(sidebarRow("project:alpha"));
    await waitFor(() => expect(onThreads()).toBe(false));
    expect(screen.getByRole("tab", { name: /^Radar/ })).toHaveAttribute("aria-selected", "true");
  });

  it("a search result in the open project leaves its Threads tab for Radar with the step selected", async () => {
    const user = userEvent.setup();
    await setup();
    await openProject(user, "alpha");
    await user.click(screen.getByRole("tab", { name: /^Threads/ }));
    expect(onThreads()).toBe(true);

    const input = screen.getByRole("combobox", { name: "Search everything" });
    await user.click(input);
    await user.type(input, "CLI ask");
    const list = await screen.findByRole("listbox", { name: "Search results" });
    const steps = within(list).getByRole("group", { name: /Steps/ });
    const option = within(steps)
      .getAllByRole("option")
      .find((item) => item.textContent?.includes("alpha · core/one"));
    expect(option).toBeDefined();
    await user.click(option!);
    await expectRadarWithStep("core/one");
    expect(screen.getByRole("heading", { name: "alpha", level: 2 })).toBeInTheDocument();
  });

  it("switches Radar ↔ Threads with the tabs; another project opens on Radar", async () => {
    const user = userEvent.setup();
    await setup();
    await openProject(user, "alpha");
    await user.click(screen.getByRole("tab", { name: /^Threads/ }));
    expect(onThreads()).toBe(true);
    await user.click(screen.getByRole("tab", { name: /^Radar/ }));
    expect(onThreads()).toBe(false);
    await user.click(screen.getByRole("tab", { name: /^Threads/ }));
    expect(onThreads()).toBe(true);

    await openProject(user, "beta");
    expect(onThreads()).toBe(false);
    expect(screen.getByRole("tab", { name: /^Radar/ })).toHaveAttribute("aria-selected", "true");
  });
});

describe("Project tab props", () => {
  function renderProject(props: Partial<Parameters<typeof Project>[0]> = {}) {
    const client = new FakeClient(makeSnapshot());
    const snapshot = client.snapshot;
    return render(
      <ClientContext.Provider value={client}>
        <Project {...projectProps(snapshot.state.projects.alpha!, client)} snapshot={snapshot} {...props} />
      </ClientContext.Provider>,
    );
  }

  it("keeps its own tab when uncontrolled, starting from initialTab", async () => {
    const user = userEvent.setup();
    renderProject({ initialTab: "threads" });
    expect(onThreads()).toBe(true);
    await user.click(screen.getByRole("tab", { name: /^Radar/ }));
    expect(onThreads()).toBe(false);
  });

  it("follows the controlled tab and reports changes without switching on its own", async () => {
    const user = userEvent.setup();
    const changes: string[] = [];
    const { rerender } = renderProject({ tab: "radar", onTabChange: (tab) => changes.push(tab) });
    expect(onThreads()).toBe(false);
    await user.click(screen.getByRole("tab", { name: /^Threads/ }));
    expect(changes).toEqual(["threads"]);
    expect(onThreads()).toBe(false);

    const client = new FakeClient(makeSnapshot());
    rerender(
      <ClientContext.Provider value={client}>
        <Project
          {...projectProps(client.snapshot.state.projects.alpha!, client)}
          snapshot={client.snapshot}
          tab="threads"
          onTabChange={(tab) => changes.push(tab)}
        />
      </ClientContext.Provider>,
    );
    expect(onThreads()).toBe(true);
  });
});

describe("viewTransitionKey and the project tab", () => {
  it("is one page key for both tabs, so Radar ↔ Threads stays a tab transition", () => {
    const radar: Selection = { kind: "project", id: "alpha" };
    const explicitRadar: Selection = { kind: "project", id: "alpha", tab: "radar" };
    const threads: Selection = { kind: "project", id: "alpha", tab: "threads" };
    expect(viewTransitionKey(radar)).toBe("project:alpha");
    expect(viewTransitionKey(threads)).toBe("project:alpha");
    expect(viewTransitionKey(explicitRadar)).toBe(viewTransitionKey(threads));
    expect(viewTransitionKey({ kind: "project", id: "beta", tab: "threads" })).toBe("project:beta");
  });
});
