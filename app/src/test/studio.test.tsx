import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { SetPreferencesRequest, Snapshot, StudioMode } from "../api/types";
import { AgentStudio, overlayBoxes } from "../components/AgentStudio";
import { MESSAGES } from "../i18n/messages";
import { InboxNavContext, type OpenInbox } from "../state/mailbox";
import { deriveActors, syncStudio } from "../studio/fsm";
import { resolveLayout } from "../studio/layout";
import { DEFAULT_SALON_LAYOUT } from "../studio/defaultLayout";
import { layoutMetrics, rankedProjects } from "../studio/scene";
import { Brief } from "../views/Brief";
import { FakeClient, makeProject } from "./fixtures";
import { fakeContext, session, studioSnapshot, thread } from "./studioFixtures";

function roomSnapshot(): Snapshot {
  const snap = studioSnapshot();
  snap.state.projects.alpha!.mail = {
    th1: thread("th1", { target_session: "s3", messages: [{ body: "Here is the plan", author: "agent" }] as never }),
  };
  const gamma = makeProject("gamma", { sessions: { s6: session("s6", { harness: "codex", current_node: "g/one" }) } });
  gamma.features = { "g/one": { claim: { waiting_on_handoff: { project: "alpha", thread_id: "th1" } } } } as never;
  snap.state.projects.gamma = gamma;
  return snap;
}

describe("AgentStudio", () => {
  let raf: ReturnType<typeof vi.fn>;
  let ctx: CanvasRenderingContext2D;
  let hidden = false;

  beforeEach(() => {
    ctx = fakeContext();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(ctx as never);
    raf = vi.fn(() => 1);
    vi.stubGlobal("requestAnimationFrame", raf);
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    hidden = false;
    Object.defineProperty(document, "hidden", { configurable: true, get: () => hidden });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("renders the strip with enamel badges (no pack), state badges, tray counts and mode buttons", () => {
    const onSelect = vi.fn();
    const onModeChange = vi.fn();
    const fillText = vi.fn();
    (ctx as unknown as Record<string, unknown>).fillText = fillText;
    render(<AgentStudio mode="strip" snapshot={studioSnapshot()} motion onSelect={onSelect} onModeChange={onModeChange} />);
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-mode", "strip");
    expect(screen.getByTestId("studio-chip-s1")).toHaveTextContent("Working");
    expect(screen.getByTestId("studio-chip-s2")).toHaveTextContent("Needs you");
    expect(screen.getByTestId("studio-tray-alpha")).toHaveTextContent("2");
    expect(fillText).toHaveBeenCalledWith("C", expect.any(Number), expect.any(Number));
    fireEvent.click(screen.getByText("Expand studio"));
    expect(onModeChange).toHaveBeenCalledWith("room");
    fireEvent.click(screen.getByText("Hide studio"));
    expect(onModeChange).toHaveBeenCalledWith("off");
    fireEvent.click(screen.getByTestId("studio-chip-s2"));
    expect(onSelect).toHaveBeenCalledWith({ kind: "need", id: "need-1" });
  });

  it("renders the parallel-stage room with the built-in Starlit Salon and navigates from characters and trays", () => {
    const onSelect = vi.fn();
    const onOpenInbox = vi.fn();
    render(<AgentStudio mode="room" snapshot={studioSnapshot()} motion onSelect={onSelect} onOpenInbox={onOpenInbox} labels={{ title: "Studio" }} />);
    const studio = screen.getByLabelText("Studio");
    expect(studio).toHaveAttribute("data-mode", "room");
    expect(studio).toHaveAttribute("data-stage", "parallel");
    expect(studio).toHaveAttribute("data-layout-source", "builtin");
    expect(studio).toHaveAttribute("data-workstations", "4");
    expect(raf).toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("studio-actor-s1"));
    expect(onSelect).toHaveBeenLastCalledWith({ kind: "project", id: "alpha" });
    fireEvent.click(screen.getByTestId("studio-actor-s2"));
    expect(onSelect).toHaveBeenLastCalledWith({ kind: "need", id: "need-1" });
    fireEvent.click(screen.getByTestId("studio-actor-s3"));
    expect(onOpenInbox).toHaveBeenCalledWith("alpha", "th1");
    fireEvent.click(screen.getByTestId("studio-tray-alpha"));
    expect(onSelect).toHaveBeenLastCalledWith({ kind: "need", id: "need-1" });
    expect(screen.queryByTestId("studio-actor-s4")).toBeNull();
  });

  it("draws nameplates, unread bubbles and handoff arcs, and pokes idle characters", () => {
    const onSelect = vi.fn();
    const onOpenInbox = vi.fn();
    render(<AgentStudio mode="room" fullStage snapshot={roomSnapshot()} motion onSelect={onSelect} onOpenInbox={onOpenInbox} />);
    expect(screen.getByTestId("studio-pill-s1")).toHaveTextContent("alpha · Working…");
    expect(screen.getByTestId("studio-pill-s6")).toHaveTextContent("gamma · Waiting on #alpha");
    expect(screen.getByTestId("studio-pill-s5")).toHaveTextContent(/^beta$/);
    expect(screen.getByTestId("studio-handoff-s6")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("studio-bubble-s3"));
    expect(onOpenInbox).toHaveBeenCalledWith("alpha", "th1");
    onSelect.mockClear();
    fireEvent.click(screen.getByTestId("studio-actor-s5"));
    expect(onSelect).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("studio-pill-s5"));
    expect(onSelect).toHaveBeenLastCalledWith({ kind: "project", id: "beta" });
    expect(screen.queryByTestId(/^studio-tray-/)).toBeNull();
  });

  it("sets the pointer cursor on real mouse moves only, never from overlays moving under a still pointer", () => {
    render(<AgentStudio mode="room" fullStage snapshot={studioSnapshot()} motion={false} onSelect={vi.fn()} />);
    const hit = screen.getByTestId("studio-actor-s1");
    const stage = hit.closest(".agent-studio__stage") as HTMLElement;
    expect(stage).not.toBeNull();
    fireEvent.pointerMove(hit);
    expect(stage.dataset.pointer).toBe("on");
    fireEvent.pointerMove(stage.querySelector("canvas") as HTMLCanvasElement);
    expect(stage.dataset.pointer).toBe("off");
    fireEvent.pointerMove(hit);
    fireEvent.pointerLeave(stage);
    expect(stage.dataset.pointer).toBe("off");
  });

  it("places overlays from the projected feet: a seated actor's box sits on its S seat", () => {
    const snap = studioSnapshot();
    const actors = deriveActors(snap);
    const layout = resolveLayout(DEFAULT_SALON_LAYOUT, layoutMetrics(snap, actors), rankedProjects(snap).map((p) => p.slug));
    const sim = syncStudio(layout, actors);
    const s1 = sim.actors.find((a) => a.id === "s1")!;
    const boxes = overlayBoxes(s1);
    expect(boxes.pill.left).toBeCloseTo(2.5 / 16);
    expect(boxes.hit.top + boxes.hit.height).toBeCloseTo((384 + 4.5 * 32 + 0.08 * 204.8) / 1024);
  });

  it("spotlights a project's workstation and lights its characters' pills", () => {
    const snap = studioSnapshot();
    const { rerender } = render(<AgentStudio mode="room" fullStage snapshot={snap} motion={false} onSelect={vi.fn()} />);
    expect(screen.getByTestId("studio-pill-s1")).not.toHaveAttribute("data-highlighted");
    rerender(<AgentStudio mode="room" fullStage snapshot={snap} motion={false} onSelect={vi.fn()} highlightProject="alpha" showGrid />);
    expect(screen.getByTestId("studio-pill-s1")).toHaveAttribute("data-highlighted", "true");
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-highlight-project", "alpha");
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-grid", "on");
  });

  it("puts trays beyond eight behind an overflow button in the embedded room, and hides them on request", () => {
    const snap = studioSnapshot();
    for (const slug of ["c", "d", "e", "f", "g", "h", "i", "j"]) snap.state.projects[slug] = makeProject(slug);
    const { rerender } = render(<AgentStudio mode="room" snapshot={snap} motion={false} onSelect={vi.fn()} />);
    expect(screen.getAllByTestId(/^studio-tray-(?!more$)[a-z]+$/)).toHaveLength(8);
    fireEvent.click(screen.getByTestId("studio-tray-more"));
    expect(screen.getAllByTestId(/^studio-tray-(?!more$)[a-z]+$/)).toHaveLength(10);
    rerender(<AgentStudio mode="room" snapshot={snap} motion={false} onSelect={vi.fn()} hideTrays />);
    expect(screen.queryByTestId("studio-tray-alpha")).toBeNull();
  });

  it("does not start the rAF loop with motion off and paints one still frame", () => {
    const fill = vi.fn();
    (ctx as unknown as Record<string, unknown>).fillRect = fill;
    render(<AgentStudio mode="room" snapshot={studioSnapshot()} motion={false} onSelect={vi.fn()} />);
    expect(raf).not.toHaveBeenCalled();
    expect(fill).toHaveBeenCalled();
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-still", "true");
  });

  it("draws a still frame under prefers-reduced-motion even with motion on", () => {
    vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("reduce"), addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    render(<AgentStudio mode="room" snapshot={studioSnapshot()} motion onSelect={vi.fn()} />);
    expect(raf).not.toHaveBeenCalled();
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-still", "true");
  });

  it("pauses while the document is hidden and resumes when visible", () => {
    hidden = true;
    const cancel = vi.fn();
    vi.stubGlobal("cancelAnimationFrame", cancel);
    render(<AgentStudio mode="room" snapshot={studioSnapshot()} motion onSelect={vi.fn()} />);
    expect(raf).not.toHaveBeenCalled();
    hidden = false;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(raf).toHaveBeenCalledTimes(1);
    hidden = true;
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(cancel).toHaveBeenCalled();
    expect(raf).toHaveBeenCalledTimes(1);
  });

  it("walks a newcomer in on the fixed 60 Hz loop, moving its overlay without a React render", () => {
    const callbacks: FrameRequestCallback[] = [];
    raf.mockImplementation((cb: FrameRequestCallback) => {
      callbacks.push(cb);
      return callbacks.length;
    });
    const snap = studioSnapshot();
    const without = structuredClone(snap);
    delete without.state.projects.beta!.sessions.s5;
    const { rerender } = render(<AgentStudio mode="room" fullStage snapshot={without} motion onSelect={vi.fn()} />);
    rerender(<AgentStudio mode="room" fullStage snapshot={snap} motion onSelect={vi.fn()} />);
    const hit = screen.getByTestId("studio-actor-s5");
    const before = `${hit.style.left}|${hit.style.top}`;
    act(() => {
      let t = 0;
      for (let i = 0; i < 90; i += 1) {
        const cb = callbacks.shift();
        cb?.(t);
        t += 16.667;
      }
    });
    expect(`${hit.style.left}|${hit.style.top}`).not.toBe(before);
    expect(callbacks.length).toBe(1);
  });

  it("paints at most 30 fps while the window is unfocused", () => {
    const count = (focused: boolean) => {
      const callbacks: FrameRequestCallback[] = [];
      raf.mockImplementation((cb: FrameRequestCallback) => {
        callbacks.push(cb);
        return callbacks.length;
      });
      vi.spyOn(document, "hasFocus").mockReturnValue(focused);
      const clear = vi.fn();
      (ctx as unknown as Record<string, unknown>).clearRect = clear;
      const view = render(<AgentStudio mode="room" snapshot={studioSnapshot()} motion onSelect={vi.fn()} />);
      const base = clear.mock.calls.length;
      act(() => {
        for (let i = 0; i < 60; i += 1) callbacks.shift()?.(i * 16.667);
      });
      const painted = clear.mock.calls.length - base;
      view.unmount();
      return painted;
    };
    const focused = count(true);
    const unfocused = count(false);
    expect(focused).toBeGreaterThanOrEqual(58);
    expect(unfocused).toBeLessThanOrEqual(32);
    expect(unfocused).toBeGreaterThanOrEqual(25);
  });
});

describe("Brief › Agent Studio", () => {
  beforeEach(() => {
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(fakeContext() as never);
    vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  function withMode(mode: StudioMode | undefined): Snapshot {
    const snapshot = studioSnapshot();
    const preferences = { ...snapshot.preferences };
    if (mode) preferences.studio_mode = mode;
    else delete preferences.studio_mode;
    return { ...snapshot, preferences };
  }

  function renderBrief(snapshot: Snapshot, options: { client?: FakeClient; canMutate?: boolean; openInbox?: OpenInbox } = {}) {
    const client = options.client ?? new FakeClient(snapshot);
    const onSelect = vi.fn();
    const onPreferences = vi.fn();
    const view = render(
      <ClientContext.Provider value={client}>
        <InboxNavContext.Provider value={options.openInbox ?? null}>
          <Brief snapshot={snapshot} onSelect={onSelect} motion={false} canMutate={options.canMutate ?? true} onPreferences={onPreferences} />
        </InboxNavContext.Provider>
      </ClientContext.Provider>,
    );
    return { client, onSelect, onPreferences, view };
  }

  const prefRequests = (client: FakeClient) =>
    client.calls.filter((call) => call.command === "set_preferences").map((call) => call.request as SetPreferencesRequest);

  it("is not mounted when the studio is off or unset, leaving Brief as it was", () => {
    for (const mode of [undefined, "off"] as const) {
      const { view } = renderBrief(withMode(mode));
      expect(screen.queryByTestId("agent-studio")).toBeNull();
      expect(view.container.querySelector("canvas")).toBeNull();
      expect(screen.getByTestId("dash-summary")).toBeInTheDocument();
      view.unmount();
    }
  });

  it("mounts the strip at the top of Brief with localized labels", () => {
    const { view } = renderBrief(withMode("strip"));
    const studio = screen.getByTestId("agent-studio");
    expect(studio).toHaveAttribute("data-mode", "strip");
    expect(studio).toHaveAccessibleName("Agent Studio");
    expect(view.container.querySelector(".view.dash")?.firstElementChild).toBe(studio);
    expect(screen.getByTestId("studio-chip-s2")).toHaveTextContent("Waiting for you");
    expect(screen.getByRole("button", { name: "Expand studio" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Hide studio" })).toBeInTheDocument();
  });

  it("mounts the room (the v4 engine) and opens a waiting thread through the Inbox navigation", () => {
    const openInbox = vi.fn();
    const { onSelect } = renderBrief(withMode("room"), { openInbox });
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-stage", "parallel");
    expect(screen.getByRole("button", { name: "Collapse to strip" })).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("studio-actor-s3"));
    expect(openInbox).toHaveBeenCalledWith({ project: "alpha", threadId: "th1" });
    fireEvent.click(screen.getByTestId("studio-actor-s2"));
    expect(onSelect).toHaveBeenLastCalledWith({ kind: "need", id: "need-1" });
  });

  it("persists the strip → room → off toggles and hands the preferences up", async () => {
    const snapshot = withMode("strip");
    const { client, onPreferences, view } = renderBrief(snapshot);
    fireEvent.click(screen.getByRole("button", { name: "Expand studio" }));
    await waitFor(() => expect(onPreferences).toHaveBeenCalledTimes(1));
    expect(prefRequests(client)[0]).toMatchObject({ studio_mode: "room", expected_revision: snapshot.preferences.revision });
    const room = { ...snapshot, preferences: onPreferences.mock.calls[0]![0] };
    view.rerender(
      <ClientContext.Provider value={client}>
        <Brief snapshot={room} onSelect={vi.fn()} canMutate onPreferences={onPreferences} />
      </ClientContext.Provider>,
    );
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-mode", "room");
    fireEvent.click(screen.getByRole("button", { name: "Hide studio" }));
    await waitFor(() => expect(onPreferences).toHaveBeenCalledTimes(2));
    expect(prefRequests(client)[1]).toMatchObject({ studio_mode: "off" });
  });

  it("offers no toggle while writes are not allowed", () => {
    const { client } = renderBrief(withMode("strip"), { canMutate: false });
    expect(screen.getByTestId("agent-studio")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Expand studio" })).toBeNull();
    expect(prefRequests(client)).toHaveLength(0);
  });

  it("keeps the studio as it was when saving the mode fails", async () => {
    const snapshot = withMode("strip");
    const client = new FakeClient(snapshot);
    client.setPreferencesError = new Error("nope");
    const { onPreferences } = renderBrief(snapshot, { client });
    fireEvent.click(screen.getByRole("button", { name: "Hide studio" }));
    await waitFor(() => expect(prefRequests(client)).toHaveLength(1));
    expect(onPreferences).not.toHaveBeenCalled();
    expect(screen.getByTestId("agent-studio")).toHaveAttribute("data-mode", "strip");
  });

  it("translates the studio labels in Chinese", () => {
    for (const language of ["zh-Hans", "zh-Hant"] as const) {
      for (const key of ["studio.expand", "studio.collapse", "studio.hide", "studio.tray"] as const) {
        expect(MESSAGES[language][key]).toBeTruthy();
        expect(MESSAGES[language][key]).not.toBe(MESSAGES.en[key]);
      }
    }
  });
});
