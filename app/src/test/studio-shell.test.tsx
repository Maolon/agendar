import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { App } from "../App";
import { ClientContext, SnapshotStore } from "../api/store";
import type { SetPreferencesRequest, Snapshot, ThemePack } from "../api/types";
import { needQuestion } from "../i18n/msg";
import { MESSAGES } from "../i18n/messages";
import { activeNeeds } from "../state/snooze";
import { DEFAULT_SALON_LAYOUT } from "../studio/defaultLayout";
import { deriveActors, deriveTrays } from "../studio/fsm";
import { Settings } from "../views/Settings";
import { dockProjects, trayLanding, unreadReplies } from "../views/StudioShell";
import { FakeClient, makeProject, makeSnapshot } from "./fixtures";
import { fakeContext, session, studioPackFixture } from "./studioFixtures";

const prefCalls = (client: FakeClient) =>
  client.calls.filter((call) => call.command === "set_preferences").map((call) => call.request as SetPreferencesRequest);
const packCalls = (client: FakeClient) => client.calls.filter((call) => call.command === "list_theme_packs").length;

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(fakeContext() as never);
  vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  try {
    window.localStorage.clear();
  } catch {
  }
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function projectsSnapshot(slugs: string[]): Snapshot {
  const base = makeSnapshot();
  const projects = Object.fromEntries(slugs.map((slug) => [slug, makeProject(slug, { sessions: {} })]));
  return { ...base, state: { ...base.state, projects }, needs: [], presence: [] };
}

describe("dockProjects", () => {
  it("lists every live project, attention first", () => {
    const snap = projectsSnapshot(["a-calm", "b-work", "c-mail", "d-needs", "e", "f", "g"]);
    snap.state.projects["b-work"]!.sessions = { s1: session("s1", { current_node: "core/one" }) };
    snap.state.projects["c-mail"]!.summary.mail_unread_replies = 2;
    snap.state.projects["g"]!.summary.archived = true;
    snap.needs = [{ ...makeSnapshot().needs[0]!, project: "d-needs" }];
    const dock = dockProjects(snap, deriveActors(snap));
    expect(dock.map((p) => p.tray.project)).toEqual(["d-needs", "c-mail", "b-work", "a-calm", "e", "f"]);
    expect(dock.map((p) => p.tone)).toEqual(["needs", "mail", "working", "calm", "calm", "calm"]);
  });
});

function installPacks(client: FakeClient, packs: ThemePack[]) {
  const original = client.listThemePacks.bind(client);
  (client as { listThemePacks: () => Promise<ThemePack[]> }).listThemePacks = async () => {
    await original();
    return packs;
  };
}

async function renderStudioApp(tweak?: (snapshot: Snapshot) => void, packs?: ThemePack[]) {
  const snapshot = makeSnapshot();
  snapshot.preferences.layout = "studio";
  tweak?.(snapshot);
  const client = new FakeClient(snapshot);
  installPacks(client, packs ?? [studioPackFixture()]);
  const store = new SnapshotStore(client);
  const view = render(<App client={client} store={store} surface="main" />);
  await screen.findByTestId("studio-shell");
  return { client, store, snapshot, view };
}

const drawerTitle = () => document.querySelector(".studio-drawer__title")?.textContent;

describe("App › Studio layout", () => {
  it("mounts the full-window studio between the cornice rail and the dock rail", async () => {
    const { snapshot } = await renderStudioApp();
    expect(document.querySelector(".side")).toBeNull();
    const shell = screen.getByTestId("studio-shell");
    expect(shell.querySelector(".studio-rail--top")).not.toBeNull();
    expect(shell.querySelector(".studio-rail--bottom")).not.toBeNull();
    expect(shell.querySelector(".studio-shell__room > [data-testid='agent-studio']")).not.toBeNull();
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-stage", "parallel");
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-layout-source", "builtin");
    expect(shell).toHaveAttribute("data-drawer", "closed");
    const needs = activeNeeds(snapshot).length;
    expect(within(screen.getByTestId("studio-needs")).getByText(String(needs))).toHaveClass("studio-rivet--need");
    expect(unreadReplies(snapshot)).toBeGreaterThanOrEqual(0);
    expect(screen.getByTestId("studio-summary")).toHaveClass("studio-plaque");
  });

  it("opens Threads, Needs you and Settings in the folio drawer and Escape returns to the room", async () => {
    const user = userEvent.setup();
    const { snapshot } = await renderStudioApp();
    await user.click(screen.getByTestId("studio-threads"));
    expect(screen.getByTestId("studio-drawer")).toBeInTheDocument();
    expect(document.querySelector(".studio-drawer__spine")).not.toBeNull();
    expect(drawerTitle()).toBe("Threads");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByTestId("studio-drawer")).toBeNull());

    await user.click(screen.getByTestId("studio-needs"));
    expect(drawerTitle()).toBe(needQuestion(activeNeeds(snapshot)[0]!));
    fireEvent.click(screen.getByTestId("studio-backdrop"));
    await waitFor(() => expect(screen.queryByTestId("studio-drawer")).toBeNull());

    await user.click(screen.getByTestId("studio-settings"));
    expect(drawerTitle()).toBe("Settings");
    await user.click(screen.getByTestId("studio-drawer-close"));
    await user.click(screen.getByTestId("studio-dock-all"));
    expect(drawerTitle()).toBe("Overview");
    expect(screen.getAllByTestId("agent-studio")).toHaveLength(1);
  });

  it("lists every project on the dock rail and lands a nameplate click smartly", async () => {
    const user = userEvent.setup();
    const { snapshot } = await renderStudioApp((snap) => {
      for (const slug of ["delta", "epsilon", "zeta", "eta"]) snap.state.projects[slug] = makeProject(slug);
      snap.state.projects.alpha!.summary.mail_unread_replies = 2;
    });
    const dock = screen.getByTestId("studio-project-dock");
    expect(dock).toHaveAccessibleName("Projects");
    const live = Object.values(snapshot.state.projects).filter((p) => !p.summary.archived);
    expect(within(dock).getAllByRole("button", { name: /·/ })).toHaveLength(live.length);
    const beta = deriveTrays(snapshot).find((t) => t.project === "beta")!;
    expect(trayLanding(snapshot, { ...beta, needs: 0, threads: 0, total: 0, target: { kind: "project", id: "beta" } })).toEqual({ kind: "project", id: "beta" });
    await user.click(screen.getByTestId("studio-dock-alpha"));
    const drawer = screen.getByTestId("studio-drawer");
    await waitFor(() => expect(within(drawer).getByRole("tab", { name: /^Threads/ })).toHaveAttribute("aria-selected", "true"));
    expect(screen.getByTestId("studio-dock-alpha")).toHaveAttribute("aria-pressed", "true");
  });

  it("spotlights a project's workstation while its nameplate is hovered or focused", async () => {
    await renderStudioApp((snap) => {
      snap.state.projects.alpha!.sessions = { s1: session("s1", { current_node: "core/one" }) };
    });
    const plate = screen.getByTestId("studio-dock-alpha");
    const studio = screen.getByTestId("agent-studio");
    expect(studio).not.toHaveAttribute("data-highlight-project");
    fireEvent.mouseEnter(plate);
    expect(studio).toHaveAttribute("data-highlight-project", "alpha");
    expect(screen.getByTestId("studio-pill-s1")).toHaveAttribute("data-highlighted", "true");
    fireEvent.mouseLeave(plate);
    expect(studio).not.toHaveAttribute("data-highlight-project");
    fireEvent.focus(plate);
    expect(studio).toHaveAttribute("data-highlight-project", "alpha");
  });

  it("pins the folio side by side and Escape closes it back to the room", async () => {
    const user = userEvent.setup();
    await renderStudioApp();
    await user.click(screen.getByTestId("studio-threads"));
    const shell = screen.getByTestId("studio-shell");
    await user.click(screen.getByTestId("studio-pin"));
    expect(shell).toHaveAttribute("data-split", "on");
    expect(screen.queryByTestId("studio-backdrop")).toBeNull();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByTestId("studio-drawer")).toBeNull());
  });

  it("switches back to the standard layout with the ⎋ Agendar key", async () => {
    const user = userEvent.setup();
    const { client } = await renderStudioApp();
    expect(screen.getByTestId("studio-standard")).toHaveTextContent("Agendar");
    await user.click(screen.getByTestId("studio-standard"));
    await waitFor(() => expect(screen.queryByTestId("studio-shell")).toBeNull());
    expect(prefCalls(client).at(-1)).toMatchObject({ layout: "standard" });
  });

  it("always offers the 3-detent Day / Auto / Night switch, which relights the room and the chrome", async () => {
    const user = userEvent.setup();
    await renderStudioApp((snap) => {
      snap.preferences.theme = "light";
    });
    const group = screen.getByRole("radiogroup", { name: "Room lighting: Auto" });
    expect(within(group).getAllByRole("radio")).toHaveLength(3);
    expect(screen.getByTestId("studio-lighting-auto")).toHaveAttribute("aria-checked", "true");
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-lighting", "day");
    await user.click(screen.getByTestId("studio-lighting-night"));
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-lighting", "night");
    expect(screen.getByTestId("studio-shell")).toHaveAttribute("data-lighting", "night");
    expect(screen.getByTestId("studio-lighting")).toHaveAttribute("data-value", "night");
    screen.getByTestId("studio-lighting-night").focus();
    await user.keyboard("{ArrowLeft}");
    expect(screen.getByTestId("studio-lighting")).toHaveAttribute("data-value", "auto");
    await user.click(screen.getByTestId("studio-lighting-day"));
    expect(screen.getByTestId("studio-shell")).toHaveAttribute("data-lighting", "day");
    expect(window.localStorage.getItem("agendar.studio.lighting")).toBe("day");
  });

  it("opens Room Info: grid overlay toggle, layout source, layout errors, and reload", async () => {
    const user = userEvent.setup();
    const broken = studioPackFixture({ layout_errors: ['placements[3] "tea": approach (13,10) is blocked by "sofa"'] });
    const { client } = await renderStudioApp(undefined, [broken]);
    await waitFor(() => expect(packCalls(client)).toBeGreaterThanOrEqual(1));
    await user.click(screen.getByTestId("studio-room"));
    const info = screen.getByTestId("studio-room-info");
    await waitFor(() => expect(within(info).getByTestId("studio-layout-source")).toHaveTextContent("AI-chan Studio · built-in Starlit Salon layout"));
    expect(within(info).getByTestId("studio-layout-errors")).toHaveTextContent('approach (13,10) is blocked by "sofa"');
    await user.click(within(info).getByTestId("studio-grid-toggle"));
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-grid", "on");
    const before = packCalls(client);
    await user.click(within(info).getByTestId("studio-room-reload"));
    await waitFor(() => expect(packCalls(client)).toBeGreaterThan(before));
    await user.keyboard("{Escape}");
    expect(screen.queryByTestId("studio-room-info")).toBeNull();
  });

  it("auto-loads a local Studio pack even when the Standard skin is calm, and scopes its --st-* tokens to the shell", async () => {
    const pack = studioPackFixture({ layout: DEFAULT_SALON_LAYOUT });
    const { client } = await renderStudioApp((snap) => {
      snap.preferences.skin = "calm";
    }, [pack]);
    await waitFor(() => expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-layout-source", "pack"));
    expect(packCalls(client)).toBeGreaterThanOrEqual(1);
    const shell = screen.getByTestId("studio-shell");
    expect(shell.style.getPropertyValue("--st-brass")).toBe("#d4af37");
    expect(shell.style.getPropertyValue("--page")).toBe("");
    expect(document.documentElement.style.getPropertyValue("--page")).toBe("");
    expect(document.documentElement.dataset.skin).toBeUndefined();
  });

  it("shows the standard layout when the chosen pack is gone, even with another pack installed", async () => {
    const snapshot = makeSnapshot();
    snapshot.preferences.layout = "studio";
    snapshot.preferences.studio_pack = "pack:gone";
    const client = new FakeClient(snapshot);
    installPacks(client, [studioPackFixture()]);
    render(<App client={client} store={new SnapshotStore(client)} surface="main" />);
    await waitFor(() => expect(document.querySelector(".side")).not.toBeNull());
    expect(packCalls(client)).toBeGreaterThanOrEqual(1);
    expect(screen.queryByTestId("studio-shell")).toBeNull();
  });
});

describe("without a Studio pack", () => {
  it("shows the standard layout even when the Studio layout was saved before", async () => {
    const snapshot = makeSnapshot();
    snapshot.preferences.layout = "studio";
    const client = new FakeClient(snapshot);
    const seen: boolean[] = [];
    const watch = new MutationObserver(() => seen.push(screen.queryByTestId("studio-shell") !== null));
    watch.observe(document.body, { childList: true, subtree: true });
    render(<App client={client} store={new SnapshotStore(client)} surface="main" />);
    await waitFor(() => expect(document.querySelector(".side")).not.toBeNull());
    watch.disconnect();
    expect(packCalls(client)).toBeGreaterThanOrEqual(1);
    expect(seen).not.toContain(true);
    expect(screen.queryByTestId("studio-shell")).toBeNull();
    expect(screen.queryByTestId("agent-studio")).toBeNull();
  });

  it("offers no layout, Studio or plugin setting", async () => {
    const snapshot = makeSnapshot();
    snapshot.preferences.layout = "studio";
    const client = new FakeClient(snapshot);
    render(
      <ClientContext.Provider value={client}>
        <Settings snapshot={snapshot} onPreferences={vi.fn()} onRefresh={vi.fn()} />
      </ClientContext.Provider>,
    );
    expect(await screen.findByText("No local Theme Packs found.")).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "Skin" })).toBeInTheDocument();
    expect(screen.queryByRole("radiogroup", { name: "Layout" })).toBeNull();
    expect(screen.queryByRole("radiogroup", { name: "Agent Studio" })).toBeNull();
    expect(screen.queryByText(/plugin/i)).toBeNull();
  });
});

describe("with a Studio pack already read", () => {
  it("follows packs the app reads after Settings opened, even when Settings cannot read them", async () => {
    const snapshot = makeSnapshot();
    const client = new FakeClient(snapshot);
    (client as { listThemePacks: () => Promise<ThemePack[]> }).listThemePacks = () => Promise.reject(new Error("unreadable"));
    const page = (packs: ThemePack[] | null) => (
      <ClientContext.Provider value={client}>
        <Settings snapshot={snapshot} themePacks={packs} onPreferences={vi.fn()} onRefresh={vi.fn()} />
      </ClientContext.Provider>
    );
    const view = render(page(null));
    expect(await screen.findByText("Could not read the local Theme Packs.")).toBeInTheDocument();
    expect(screen.queryByRole("radiogroup", { name: "Layout" })).toBeNull();
    view.rerender(page([studioPackFixture()]));
    expect(screen.getByRole("radiogroup", { name: "Layout" })).toBeInTheDocument();
    act(() => {
      window.dispatchEvent(new CustomEvent("agendar:themes-reloaded", { detail: [studioPackFixture()] }));
    });
    view.rerender(page([]));
    expect(screen.queryByRole("radiogroup", { name: "Layout" })).toBeNull();
  });

  it("opens Settings on the Studio rows at once", () => {
    const snapshot = makeSnapshot();
    snapshot.preferences.layout = "studio";
    render(
      <ClientContext.Provider value={new FakeClient(snapshot)}>
        <Settings snapshot={snapshot} themePacks={[studioPackFixture()]} onPreferences={vi.fn()} onRefresh={vi.fn()} />
      </ClientContext.Provider>,
    );
    expect(screen.getByRole("radiogroup", { name: "Layout" })).toBeInTheDocument();
    expect(screen.queryByRole("combobox", { name: "Skin" })).toBeNull();
  });
});

describe("Settings › Layout and Studio pack", () => {
  function renderSettings(snapshot: Snapshot, packs: ThemePack[] = [studioPackFixture()]) {
    const client = new FakeClient(snapshot);
    installPacks(client, packs);
    const onPreferences = vi.fn();
    const view = render(
      <ClientContext.Provider value={client}>
        <Settings snapshot={snapshot} onPreferences={onPreferences} onRefresh={vi.fn()} />
      </ClientContext.Provider>,
    );
    return { client, onPreferences, view };
  }

  it("offers each installed pack as a layout, with the name, words and picture the pack brings", async () => {
    const snapshot = makeSnapshot();
    const cabin = studioPackFixture({ id: "pack:cabin", slug: "cabin", name: "Night Cabin", description: "A cabin in the snow." });
    const words: ThemePack = { id: "pack:ink", slug: "ink", name: "Ink", tokens: { "--page": "#101820" }, plugins: [], plugin_errors: [] };
    const { client, onPreferences, view } = renderSettings(snapshot, [studioPackFixture(), cabin, words]);
    const group = await screen.findByRole("radiogroup", { name: "Layout" });
    expect(within(group).getAllByRole("radio").map((radio) => radio.getAttribute("aria-label"))).toEqual(["Agendar", "AI-chan Studio", "Night Cabin"]);
    expect(within(group).getByRole("radio", { name: "Agendar" })).toBeChecked();
    expect(within(group).getByText("A cabin in the snow.")).toBeInTheDocument();
    expect(Array.from(group.querySelectorAll("img"), (img) => img.getAttribute("src"))).toEqual([cabin.room!.background_light, cabin.room!.background_light]);
    fireEvent.click(within(group).getByRole("radio", { name: "Night Cabin" }));
    await waitFor(() => expect(onPreferences).toHaveBeenCalledTimes(1));
    expect(prefCalls(client)[0]).toMatchObject({ layout: "studio", studio_pack: "pack:cabin" });
    view.rerender(
      <ClientContext.Provider value={client}>
        <Settings snapshot={{ ...snapshot, preferences: onPreferences.mock.calls[0]![0] }} onPreferences={onPreferences} onRefresh={vi.fn()} />
      </ClientContext.Provider>,
    );
    expect(screen.getByRole("radio", { name: "Night Cabin" })).toBeChecked();
    expect(screen.queryByRole("radiogroup", { name: "Agent Studio" })).toBeNull();
    expect(screen.queryByRole("combobox", { name: "Skin" })).toBeNull();
    const before = packCalls(client);
    fireEvent.click(screen.getByRole("button", { name: "Reload packs" }));
    await waitFor(() => expect(packCalls(client)).toBeGreaterThan(before));
  });

  it("goes back to Agendar when the chosen pack is gone, and shows what is wrong with a pack's layout", async () => {
    const snapshot = makeSnapshot();
    snapshot.preferences.layout = "studio";
    snapshot.preferences.studio_pack = "pack:gone";
    const broken: ThemePack = { id: "pack:paper", slug: "paper", name: "Paper", tokens: {}, layout_errors: ["grid.spawn (8,18) is blocked by \"sofa\"."], plugins: [], plugin_errors: [] };
    renderSettings(snapshot, [broken]);
    expect(await screen.findByRole("radio", { name: "Agendar" })).toBeChecked();
    expect(screen.getByRole("radio", { name: "Paper" })).not.toBeChecked();
    expect(screen.getByRole("combobox", { name: "Skin" })).toBeInTheDocument();
    expect(screen.getByTestId("layout-errors")).toHaveTextContent('grid.spawn (8,18) is blocked by "sofa".');
  });

  it("translates every Studio key in all three languages", () => {
    const keys = Object.keys(MESSAGES.en).filter(
      (k) => k.startsWith("layout.") || k.startsWith("sshell.") || k.startsWith("studio_pack.") || k.startsWith("studio.pill."),
    );
    expect(keys.length).toBeGreaterThan(40);
    for (const language of ["zh-Hans", "zh-Hant"] as const) {
      for (const key of keys) expect(MESSAGES[language][key as keyof typeof MESSAGES.en], `${language} ${key}`).toBeTruthy();
    }
  });
});
