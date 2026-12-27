import { act, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { useRef } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useGuardedStoreState, type SnapshotStore, type StoreState } from "../api/store";
import {
  assertCompositorKeyframes,
  BACKDROP,
  classifyTransition,
  composeKeyframes,
  createTransitionGuard,
  DisclosureMotion,
  indicatorBox,
  MOTION_DURATIONS,
  MOTION_EASING,
  MotionProvider,
  OverlayPortal,
  PresenceSurface,
  PRESETS,
  REST,
  REST_SCALED,
  runCompositorAnimation,
  slideKeyframes,
  TRANSITION_GUARD_MAX_MS,
  useSlidingIndicator,
  ViewStage,
  viewTransitionKey,
  type CompositorKeyframe,
  type TransitionGuard,
} from "../motion";
import { ClientContext } from "../api/store";
import { crossfade } from "../motion/crossfade";
import { Project } from "../views/Project";
import { ThreadViewport } from "../views/ThreadViewport";
import { FakeClient, makeSnapshot, projectProps } from "./fixtures";
import type { Selection } from "../state/ui";

class FakeAnimation {
  onfinish: (() => void) | null = null;
  oncancel: (() => void) | null = null;
  cancelled = false;
  finished = false;
  cancels = 0;
  connectedAtCancel: boolean | null = null;
  currentTime: number | null = 0;
  readonly ready: Promise<FakeAnimation>;
  becomeReady!: () => void;
  constructor(
    readonly target: Element,
    readonly keyframes: CompositorKeyframe[],
    readonly options: KeyframeAnimationOptions,
  ) {
    this.ready = new Promise((resolve) => {
      this.becomeReady = () => resolve(this);
    });
  }
  cancel(): void {
    this.cancels += 1;
    this.connectedAtCancel ??= this.target.isConnected;
    this.cancelled = true;
    this.oncancel?.();
  }
  finish(): void {
    this.finished = true;
    this.onfinish?.();
  }
  get effective(): boolean {
    if (this.cancelled) return false;
    return !this.finished || this.options.fill === "both" || this.options.fill === "forwards";
  }
}

function installWaapi() {
  const runs: FakeAnimation[] = [];
  const animate = vi.fn(function (this: Element, keyframes: CompositorKeyframe[], options: KeyframeAnimationOptions) {
    const run = new FakeAnimation(this, keyframes, options);
    runs.push(run);
    return run as unknown as Animation;
  });
  Object.defineProperty(Element.prototype, "animate", { configurable: true, writable: true, value: animate });
  return { runs, animate, last: () => runs[runs.length - 1]! };
}

function computedStyleFrom(runs: FakeAnimation[], frame: { opacity: string; transform: string }) {
  const real = window.getComputedStyle.bind(window);
  return vi.spyOn(window, "getComputedStyle").mockImplementation((el: Element, pseudo?: string | null) => {
    const style = real(el, pseudo);
    const held = runs.some((run) => run.target === el && run.effective);
    const values = held ? frame : { opacity: "1", transform: "none" };
    return new Proxy(style, {
      get: (target, key) => (key === "opacity" || key === "transform" ? values[key] : Reflect.get(target, key, target)),
    });
  });
}

afterEach(() => {
  delete (Element.prototype as Partial<Element>).animate;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const COMPOSITOR_KEYS = new Set(["transform", "opacity", "offset"]);

function keysOf(frames: readonly CompositorKeyframe[]): string[] {
  return [...new Set(frames.flatMap((frame) => Object.keys(frame)))];
}

async function settle(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("navigation transition grammar", () => {
  const overview = null;
  const projectA: Selection = { kind: "project", id: "alpha" };
  const projectB: Selection = { kind: "project", id: "beta" };
  const inbox: Selection = { kind: "inbox" };
  const inboxThread: Selection = { kind: "inbox", project: "alpha", threadId: "t-1" };
  const inboxTag: Selection = { kind: "inbox", tag: "ui" };
  const settings: Selection = { kind: "settings", id: "local" };
  const about: Selection = { kind: "settings", id: "about" };
  const needA: Selection = { kind: "need", id: "n-1" };
  const needB: Selection = { kind: "need", id: "n-2" };

  it("keys one mounted view per top-level page", () => {
    expect(viewTransitionKey(overview)).toBe("brief");
    expect(viewTransitionKey(projectA)).toBe("project:alpha");
    expect(viewTransitionKey(needA)).toBe("need:n-1");
    expect(viewTransitionKey(settings)).toBe("settings");
    expect(viewTransitionKey(about)).toBe("settings");
    expect(viewTransitionKey(inbox)).toBe("inbox");
    expect(viewTransitionKey(inboxThread)).toBe("inbox");
    expect(viewTransitionKey(inboxTag)).toBe("inbox");
  });

  it("never animates the first render or a move inside one view", () => {
    expect(classifyTransition(undefined, overview)).toBe("none");
    expect(classifyTransition(undefined, needA)).toBe("none");
    expect(classifyTransition(overview, overview)).toBe("none");
    expect(classifyTransition(inbox, inboxThread)).toBe("none");
    expect(classifyTransition(inboxThread, inbox)).toBe("none");
    expect(classifyTransition(inbox, inboxTag)).toBe("none");
    expect(classifyTransition(settings, about)).toBe("none");
    expect(classifyTransition(projectA, projectA)).toBe("none");
    expect(classifyTransition(needA, needA)).toBe("none");
  });

  it("drills into an ask and back out of it", () => {
    for (const from of [overview, projectA, inbox, inboxThread, settings]) {
      expect(classifyTransition(from, needA)).toBe("drill-in");
      expect(classifyTransition(needA, from)).toBe("drill-out");
    }
  });

  it("treats every other change of page as a peer move", () => {
    expect(classifyTransition(needA, needB)).toBe("peer");
    const pages = [overview, projectA, projectB, inbox, settings];
    for (const from of pages) {
      for (const to of pages) {
        if (viewTransitionKey(from) === viewTransitionKey(to)) continue;
        expect(classifyTransition(from, to)).toBe("peer");
      }
    }
  });
});

describe("runCompositorAnimation", () => {
  const frames = PRESETS.peer.enter.keyframes;

  it("animates transform and opacity only, with will-change only while running", async () => {
    const waapi = installWaapi();
    const el = document.createElement("div");
    const handle = runCompositorAnimation(el, frames, { duration: 175, easing: "ease-out" });
    expect(waapi.animate).toHaveBeenCalledTimes(1);
    const run = waapi.last();
    expect(run.target).toBe(el);
    expect(keysOf(run.keyframes).every((key) => COMPOSITOR_KEYS.has(key))).toBe(true);
    expect(run.options).toMatchObject({ duration: 175, easing: "ease-out", fill: "backwards" });
    expect(el.style.willChange).toBe("transform, opacity");
    run.finish();
    expect(el.style.willChange).toBe("");
    await expect(handle.finished).resolves.toBe(true);
  });

  it("clears will-change when cancelled and when interrupted mid-flight", async () => {
    const waapi = installWaapi();
    const el = document.createElement("div");
    const first = runCompositorAnimation(el, frames, { duration: 175 });
    const firstRun = waapi.last();
    const second = runCompositorAnimation(el, frames, { duration: 175 });
    expect(firstRun.cancelled).toBe(true);
    await expect(first.finished).resolves.toBe(false);
    expect(el.style.willChange).toBe("transform, opacity");
    firstRun.oncancel?.();
    expect(el.style.willChange).toBe("transform, opacity");
    second.cancel();
    expect(waapi.last().cancelled).toBe(true);
    expect(el.style.willChange).toBe("");
    await expect(second.finished).resolves.toBe(false);
    second.cancel();
  });

  it("holds the last frame of a fill-both run after it finishes, until the handle lets go of it once", async () => {
    const waapi = installWaapi();
    const el = document.createElement("div");
    const handle = runCompositorAnimation(el, PRESETS.panel.exit!.keyframes, { duration: 175, fill: "both" });
    const run = waapi.last();
    expect(run.options.fill).toBe("both");
    run.finish();
    await expect(handle.finished).resolves.toBe(true);
    expect(el.style.willChange).toBe("");
    expect(run.cancelled).toBe(false);
    handle.cancel();
    expect(run.cancels).toBe(1);
    handle.cancel();
    expect(run.cancels).toBe(1);
    await expect(handle.finished).resolves.toBe(true);
    expect(el.style.willChange).toBe("");
  });

  it("lets go of a finished held frame when the next run starts on the element", () => {
    const waapi = installWaapi();
    const el = document.createElement("div");
    runCompositorAnimation(el, PRESETS.panel.exit!.keyframes, { duration: 175, fill: "both" });
    const exit = waapi.last();
    exit.finish();
    expect(exit.cancelled).toBe(false);
    runCompositorAnimation(el, PRESETS.panel.enter.keyframes, { duration: 175 });
    expect(exit.cancels).toBe(1);
    expect(waapi.last().options.fill).toBe("backwards");
    expect(waapi.last().cancelled).toBe(false);
  });

  it("keeps the default backwards fill releasing on finish, and a late cancel harmless", async () => {
    const waapi = installWaapi();
    const el = document.createElement("div");
    const handle = runCompositorAnimation(el, frames, { duration: 175 });
    const run = waapi.last();
    expect(run.options.fill).toBe("backwards");
    run.finish();
    await expect(handle.finished).resolves.toBe(true);
    runCompositorAnimation(el, frames, { duration: 175 });
    expect(run.cancels).toBe(0);
    handle.cancel();
    await expect(handle.finished).resolves.toBe(true);
    expect(el.style.willChange).toBe("transform, opacity");
  });

  it("does nothing with motion off, a zero duration or no Web Animations API", async () => {
    const el = document.createElement("div");
    const absent = runCompositorAnimation(el, frames, { duration: 175 });
    await expect(absent.finished).resolves.toBe(false);
    expect(el.style.willChange).toBe("");
    const waapi = installWaapi();
    const off = runCompositorAnimation(el, frames, { duration: 175, enabled: false });
    const zero = runCompositorAnimation(el, frames, { duration: 0 });
    expect(waapi.animate).not.toHaveBeenCalled();
    await expect(off.finished).resolves.toBe(false);
    await expect(zero.finished).resolves.toBe(false);
    expect(el.style.willChange).toBe("");
  });

  it("refuses any keyframe property that would leave the compositor", () => {
    for (const key of ["height", "width", "top", "left", "padding", "margin", "boxShadow", "backdropFilter"]) {
      expect(() => assertCompositorKeyframes([{ [key]: "1px" } as CompositorKeyframe])).toThrow(TypeError);
    }
    const el = document.createElement("div");
    expect(() => runCompositorAnimation(el, [{ height: "0px" } as CompositorKeyframe], { duration: 100 })).toThrow();
  });

  it("keeps every preset on the compositor, and pages enter only", () => {
    const pages = ["peer", "drill-in", "drill-out", "tab"] as const;
    for (const [name, preset] of Object.entries(PRESETS)) {
      const phases = [preset.enter, ...(preset.exit ? [preset.exit] : [])];
      for (const phase of phases) {
        expect(keysOf(phase.keyframes).every((key) => COMPOSITOR_KEYS.has(key)), name).toBe(true);
        expect(JSON.stringify(phase.keyframes), name).not.toContain('"none"');
      }
    }
    for (const page of pages) {
      expect(PRESETS[page].exit).toBeUndefined();
      expect(JSON.stringify(PRESETS[page].enter.keyframes), page).not.toMatch(/scale/);
    }
    expect(keysOf(BACKDROP.enter.keyframes)).toEqual(["opacity"]);
  });

  it("uses the calibrated travel, timing and matched resting transforms", () => {
    expect(MOTION_DURATIONS).toEqual({ micro: 130, control: 200, nav: 240, surface: 260 });
    expect(MOTION_EASING).toEqual({
      out: "cubic-bezier(0.2, 0.85, 0.25, 1)",
      in: "cubic-bezier(0.4, 0, 1, 1)",
      inOut: "cubic-bezier(0.32, 0.72, 0, 1)",
    });
    expect(REST).toBe("translate3d(0, 0, 0)");
    expect(REST_SCALED).toBe("translate3d(0, 0, 0) scale(1)");
    const enter = (from: string, to: string = REST) => [
      { opacity: 0, transform: from },
      { opacity: 1, transform: to },
    ];
    const leave = (to: string, from: string = REST) => [
      { opacity: 1, transform: from },
      { opacity: 0, transform: to },
    ];
    const expected = {
      peer: { enter: [enter("translate3d(0, 10px, 0)"), "nav", "out"] },
      "drill-in": { enter: [enter("translate3d(0, 8px, 0)"), "nav", "out"] },
      "drill-out": { enter: [enter("translate3d(0, -8px, 0)"), "nav", "out"] },
      tab: { enter: [enter("translate3d(0, 8px, 0)"), "control", "out"] },
      drawer: {
        enter: [enter("translate3d(28px, 0, 0)"), "surface", "out"],
        exit: [leave("translate3d(24px, 0, 0)"), "control", "in"],
      },
      panel: {
        enter: [enter("translate3d(0, 14px, 0) scale(0.985)", REST_SCALED), "surface", "out"],
        exit: [leave("translate3d(0, 10px, 0) scale(0.985)", REST_SCALED), "control", "in"],
      },
      modal: {
        enter: [enter("translate3d(0, 10px, 0) scale(0.975)", REST_SCALED), "nav", "out"],
        exit: [leave("translate3d(0, 8px, 0) scale(0.98)", REST_SCALED), "micro", "in"],
      },
      popover: {
        enter: [enter("translate3d(0, -6px, 0) scale(0.98)", REST_SCALED), "control", "out"],
        exit: [leave("translate3d(0, -4px, 0) scale(0.98)", REST_SCALED), "micro", "in"],
      },
      toast: {
        enter: [enter("translate3d(0, 12px, 0)"), "nav", "out"],
        exit: [leave("translate3d(0, 10px, 0)"), "control", "in"],
      },
      disclosure: { enter: [enter("translate3d(0, -8px, 0)"), "control", "out"] },
    } as const;
    for (const [name, phases] of Object.entries(expected)) {
      const preset = PRESETS[name as keyof typeof PRESETS];
      for (const [which, [keyframes, duration, easing]] of Object.entries(phases)) {
        const phase = preset[which as "enter" | "exit"]!;
        expect(phase.keyframes, `${name}.${which}`).toEqual(keyframes);
        expect(phase.duration, `${name}.${which}`).toBe(duration);
        expect(phase.easing, `${name}.${which}`).toBe(easing);
      }
      if (!("exit" in phases)) expect(preset.exit, name).toBeUndefined();
    }
  });

  it("never rewinds a running animation when WebKit reports readiness late", async () => {
    const waapi = installWaapi();
    const el = document.createElement("div");
    runCompositorAnimation(el, frames, { duration: 240 });
    const run = waapi.last();
    run.currentTime = 60;
    await act(async () => run.becomeReady());
    expect(run.currentTime).toBe(60);

    runCompositorAnimation(el, frames, { duration: 240 });
    const quick = waapi.last();
    quick.currentTime = 16;
    await act(async () => quick.becomeReady());
    expect(quick.currentTime).toBe(16);

    const handle = runCompositorAnimation(el, frames, { duration: 240 });
    const gone = waapi.last();
    gone.currentTime = 80;
    handle.cancel();
    await act(async () => gone.becomeReady());
    expect(gone.currentTime).toBe(80);
  });

  it("composes an element's own transform with matched function lists", () => {
    const base = "translateX(-50%)";
    const composed = composeKeyframes(PRESETS.toast.enter.keyframes, base);
    expect(composed[0]!.transform).toBe("translateX(-50%) translate3d(0, 12px, 0)");
    expect(composed[1]!.transform).toBe("translateX(-50%) translate3d(0, 0, 0)");
    expect(composeKeyframes([{ transform: "none", opacity: 1 }], base)[0]!.transform).toBe(base);
    expect(composeKeyframes(PRESETS.toast.enter.keyframes, "")).toBe(PRESETS.toast.enter.keyframes);
    expect(composeKeyframes(PRESETS.toast.enter.keyframes, "none")).toBe(PRESETS.toast.enter.keyframes);
  });
});

describe("MotionProvider", () => {
  it("marks its subtree data-motion on or off", () => {
    const { container, rerender } = render(
      <MotionProvider enabled>
        <p>page</p>
      </MotionProvider>,
    );
    const root = container.querySelector(".m-root");
    expect(root).toHaveAttribute("data-motion", "on");
    rerender(
      <MotionProvider enabled={false}>
        <p>page</p>
      </MotionProvider>,
    );
    expect(root).toHaveAttribute("data-motion", "off");
  });

  it("marks the document root too, so overlays portaled to the body follow the switch", () => {
    const tree = (enabled: boolean) => (
      <MotionProvider enabled={enabled}>
        <p>page</p>
      </MotionProvider>
    );
    const { rerender, unmount } = render(tree(true));
    expect(document.documentElement.dataset.motion).toBe("on");
    rerender(tree(false));
    expect(document.documentElement.dataset.motion).toBe("off");
    rerender(tree(true));
    expect(document.documentElement.dataset.motion).toBe("on");
    unmount();
    expect(document.documentElement.dataset.motion).toBeUndefined();
  });

  it("counts transitions in flight and never holds one past its safety timeout", () => {
    vi.useFakeTimers();
    const guard = createTransitionGuard();
    expect(guard.isTransitioning()).toBe(false);
    const endA = guard.begin();
    const endB = guard.begin();
    expect(guard.active()).toBe(2);
    endA();
    endA();
    expect(guard.active()).toBe(1);
    expect(guard.isTransitioning()).toBe(true);
    vi.advanceTimersByTime(TRANSITION_GUARD_MAX_MS);
    expect(guard.isTransitioning()).toBe(false);
    endB();
    expect(guard.active()).toBe(0);
  });

  it("holds the guard for the length of a page entry", async () => {
    const waapi = installWaapi();
    const guard = createTransitionGuard();
    const stage = (key: string) => (
      <MotionProvider enabled guard={guard}>
        <ViewStage transitionKey={key} kind="peer" className="view-stage">
          <div className="view">{key}</div>
        </ViewStage>
      </MotionProvider>
    );
    const { container, rerender } = render(stage("brief"));
    expect(waapi.animate).not.toHaveBeenCalled();
    rerender(stage("project:alpha"));
    expect(waapi.animate).toHaveBeenCalledTimes(1);
    expect(waapi.last().target).toBe(container.querySelector(".m-stage"));
    expect(waapi.last().keyframes).toEqual(PRESETS.peer.enter.keyframes);
    expect(guard.isTransitioning()).toBe(true);
    await act(async () => waapi.last().finish());
    await settle();
    expect(guard.isTransitioning()).toBe(false);
  });

  it("crossfades the composer and skeleton together and cancels interrupted handoffs", async () => {
    const waapi = installWaapi();
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(500);
    vi.useFakeTimers();
    const pane = { current: null };
    const view = (scope: string) => (
      <MotionProvider enabled>
        <ThreadViewport className="all-feed" pane={pane} scope={scope} hasComposer hasRows={false}>
          <div className="cc" />
        </ThreadViewport>
      </MotionProvider>
    );
    const { container, rerender } = render(view("alpha"));
    act(() => vi.advanceTimersByTime(50));
    const [enter, exit] = waapi.runs;
    expect(enter!.target).toBe(pane.current);
    expect(exit!.target).toBe(container.querySelector(".thread-skeleton"));
    expect(enter!.keyframes).toEqual([{ opacity: 0 }, { opacity: 1 }]);
    expect(exit!.keyframes).toEqual([{ opacity: 1 }, { opacity: 0 }]);
    expect(enter!.options.duration).toBe(exit!.options.duration);
    expect(enter!.options.easing).toBe(exit!.options.easing);
    rerender(view("beta"));
    expect(enter!.cancelled && exit!.cancelled).toBe(true);
    act(() => vi.advanceTimersByTime(50));
    await act(async () => waapi.runs[3]!.finish());
    expect(container.querySelector(".thread-skeleton")).not.toBeNull();
    expect(waapi.runs[3]!.effective).toBe(true);
    await act(async () => waapi.runs[2]!.finish());
    expect(container.querySelector(".thread-skeleton")).toBeNull();
    expect(waapi.runs[3]!.effective).toBe(false);
  });

  it("holds the outgoing project body at zero opacity until the tab swap", async () => {
    const waapi = installWaapi();
    const snapshot = makeSnapshot();
    const client = new FakeClient(snapshot);
    const props = projectProps(snapshot.state.projects.alpha!, client, { snapshot, motion: true });
    const { container } = render(
      <ClientContext.Provider value={client}>
        <MotionProvider enabled><Project {...props} /></MotionProvider>
      </ClientContext.Provider>,
    );
    const previous = container.querySelector(".pradar")!;
    act(() => container.querySelector<HTMLButtonElement>('[data-project-tab="threads"]')!.click());
    const exits = waapi.runs.filter((run) => previous.contains(run.target) && run.options.fill === "both");
    expect(exits.length).toBeGreaterThan(0);
    expect(previous.isConnected).toBe(true);
    expect(exits.every((run) => run.keyframes.at(-1)?.opacity === 0)).toBe(true);
    await act(async () => exits.forEach((run) => run.finish()));
    expect(container.querySelector(".pradar")).toBeNull();
    expect(container.querySelector(".chan-body")).not.toBeNull();
    expect(exits.every((run) => !run.effective)).toBe(true);
  });

  it("moves the actual project header across components without fading the whole page", () => {
    const waapi = installWaapi();
    const snapshot = makeSnapshot();
    const client = new FakeClient(snapshot);
    const props = projectProps(snapshot.state.projects.alpha!, client, { snapshot, motion: true });
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.closest(".pradar") ? new DOMRect(60, 120, 46, 46) : new DOMRect(20, 10, 32, 32);
    });
    const page = (tab: "radar" | "threads" | "agents", enabled = true) => (
      <ClientContext.Provider value={client}>
        <MotionProvider enabled={enabled}><Project {...props} tab={tab} /></MotionProvider>
      </ClientContext.Provider>
    );
    const { container, rerender } = render(page("radar"));
    rerender(page("threads"));
    expect(container.querySelector(".pradar")).toBeNull();
    const animation = (selector: string) => waapi.runs.find((run) => run.target === container.querySelector(selector));
    const tile = animation(".chan-lead > .av");
    expect(tile?.keyframes[0]?.transform).toBe("translate3d(40px, 110px, 0) scale(1.4375)");
    expect(animation(".chan-title")).toBeDefined();
    expect(animation(".ptab")?.keyframes[0]?.transform).toBe("translate3d(40px, 117px, 0) scale(1)");
    expect(animation(".chan-body")?.keyframes).toEqual(PRESETS.tab.enter.keyframes);
    expect(animation(".tab-stage")).toBeUndefined();
    const count = waapi.runs.length;
    rerender(page("threads"));
    expect(waapi.runs).toHaveLength(count);
    rerender(page("radar"));
    expect(tile?.cancelled).toBe(true);
    expect(animation(".phead > .av")).toBeDefined();
    rerender(page("agents", false));
    expect(animation(".at-bar-lead > .av")).toBeUndefined();
    expect(animation(".at-body")).toBeUndefined();
  });

  it("cancels a page entry when the next page arrives mid-flight", async () => {
    const waapi = installWaapi();
    const stage = (key: string, kind: "drill-in" | "drill-out") => (
      <MotionProvider enabled>
        <ViewStage transitionKey={key} kind={kind}>
          <div className="view">{key}</div>
        </ViewStage>
      </MotionProvider>
    );
    const { container, rerender, unmount } = render(stage("brief", "drill-in"));
    rerender(stage("need:n-1", "drill-in"));
    const first = waapi.last();
    rerender(stage("brief", "drill-out"));
    expect(first.cancelled).toBe(true);
    expect(waapi.last().keyframes).toEqual(PRESETS["drill-out"].enter.keyframes);
    expect(container.querySelectorAll(".view")).toHaveLength(1);
    const el = container.querySelector<HTMLElement>(".m-stage")!;
    expect(el.style.willChange).toBe("transform, opacity");
    unmount();
    expect(waapi.last().cancelled).toBe(true);
    expect(el.style.willChange).toBe("");
  });

  it("commits store changes that arrive mid-transition without dropping them", async () => {
    let state = { phase: "loading" } as StoreState;
    const listeners = new Set<() => void>();
    const store = {
      subscribe: (listener: () => void) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      getState: () => state,
    } as unknown as SnapshotStore;
    const guard: TransitionGuard = createTransitionGuard();
    function Probe() {
      const current = useGuardedStoreState(store, guard.isTransitioning);
      return <output>{current.phase}</output>;
    }
    render(<Probe />);
    expect(screen.getByRole("status")).toHaveTextContent("loading");
    const end = guard.begin();
    await act(async () => {
      state = { ...state, phase: "ready" };
      for (const listener of listeners) listener();
    });
    expect(screen.getByRole("status")).toHaveTextContent("ready");
    end();
    act(() => {
      state = { ...state, phase: "stale" };
      for (const listener of listeners) listener();
    });
    expect(screen.getByRole("status")).toHaveTextContent("stale");
  });
});

function Surface({ open, enabled = true }: { open: boolean; enabled?: boolean }) {
  return (
    <MotionProvider enabled={enabled}>
      <PresenceSurface open={open} preset="popover">
        {open ? <div data-testid="pop">menu</div> : null}
      </PresenceSurface>
    </MotionProvider>
  );
}

describe("PresenceSurface", () => {
  it("unmounts in the same render without a Web Animations API", () => {
    const { rerender } = render(<Surface open />);
    expect(screen.getByTestId("pop")).toBeInTheDocument();
    rerender(<Surface open={false} />);
    expect(screen.queryByTestId("pop")).toBeNull();
  });

  it("unmounts in the same render with motion off", () => {
    const waapi = installWaapi();
    const { rerender } = render(<Surface open={false} enabled={false} />);
    rerender(<Surface open enabled={false} />);
    expect(screen.getByTestId("pop")).toBeInTheDocument();
    rerender(<Surface open={false} enabled={false} />);
    expect(screen.queryByTestId("pop")).toBeNull();
    expect(waapi.animate).not.toHaveBeenCalled();
  });

  it("enters, keeps the last content inert while it exits, then unmounts", async () => {
    const waapi = installWaapi();
    const { rerender } = render(<Surface open={false} />);
    expect(screen.queryByTestId("pop")).toBeNull();
    rerender(<Surface open />);
    const pop = screen.getByTestId("pop");
    expect(waapi.last().target).toBe(pop);
    expect(waapi.last().keyframes).toEqual(PRESETS.popover.enter.keyframes);
    expect(waapi.last().options.duration).toBe(MOTION_DURATIONS.control);
    await act(async () => waapi.last().finish());
    expect(pop.style.willChange).toBe("");

    rerender(<Surface open={false} />);
    expect(screen.getByTestId("pop")).toBe(pop);
    const wrapper = pop.parentElement!;
    expect(wrapper).toHaveAttribute("data-presence", "exiting");
    expect(wrapper).toHaveAttribute("inert");
    expect(waapi.last().keyframes).toEqual(PRESETS.popover.exit!.keyframes);
    expect(waapi.last().options.duration).toBe(MOTION_DURATIONS.micro);
    await act(async () => waapi.last().finish());
    await settle();
    expect(screen.queryByTestId("pop")).toBeNull();
    expect(pop.style.willChange).toBe("");
  });

  it("holds the exit's last frame until the unmount, and lets go of it only once the node is gone", async () => {
    const waapi = installWaapi();
    const { rerender } = render(<Surface open={false} />);
    rerender(<Surface open />);
    const pop = screen.getByTestId("pop");
    const enter = waapi.last();
    expect(enter.options.fill).toBe("backwards");
    rerender(<Surface open={false} />);
    const exit = waapi.last();
    expect(exit.options.fill).toBe("both");
    exit.finish();
    expect(pop.isConnected).toBe(true);
    expect(exit.cancelled).toBe(false);
    await settle();
    expect(screen.queryByTestId("pop")).toBeNull();
    expect(exit.cancels).toBe(1);
    expect(exit.connectedAtCancel).toBe(false);
  });

  it("samples a running exit before stopping it, and re-enters from there", () => {
    const waapi = installWaapi();
    computedStyleFrom(waapi.runs, { opacity: "0.4", transform: "matrix(0.99, 0, 0, 0.99, 0, -2)" });
    const { rerender } = render(<Surface open={false} />);
    rerender(<Surface open />);
    rerender(<Surface open={false} />);
    const exit = waapi.last();
    rerender(<Surface open />);
    expect(exit.cancels).toBe(1);
    const enter = waapi.last();
    expect(enter).not.toBe(exit);
    expect(enter.keyframes).toEqual([
      { opacity: 0.4, transform: "matrix(0.99, 0, 0, 0.99, 0, -2)" },
      PRESETS.popover.enter.keyframes.at(-1),
    ]);
    expect(enter.options.fill).toBe("backwards");
  });

  it("lets go of a finished exit's held frame when reopened before the unmount", async () => {
    const waapi = installWaapi();
    computedStyleFrom(waapi.runs, { opacity: "0", transform: "matrix(0.98, 0, 0, 0.98, 0, -4)" });
    const { rerender } = render(<Surface open={false} />);
    rerender(<Surface open />);
    const pop = screen.getByTestId("pop");
    rerender(<Surface open={false} />);
    const exit = waapi.last();
    exit.finish();
    rerender(<Surface open />);
    expect(exit.cancels).toBe(1);
    expect(exit.connectedAtCancel).toBe(true);
    const enter = waapi.last();
    expect(enter.keyframes).toEqual(PRESETS.popover.enter.keyframes);
    expect(enter.options.fill).toBe("backwards");
    await settle();
    expect(screen.getByTestId("pop")).toBe(pop);
    expect(pop.parentElement).toHaveAttribute("data-presence", "open");
    expect(enter.cancelled).toBe(false);
  });

  it("re-enters smoothly when reopened mid-exit", async () => {
    const waapi = installWaapi();
    const { rerender } = render(<Surface open={false} />);
    rerender(<Surface open />);
    const pop = screen.getByTestId("pop");
    rerender(<Surface open={false} />);
    const exit = waapi.last();
    rerender(<Surface open />);
    expect(exit.cancelled).toBe(true);
    expect(screen.getByTestId("pop")).toBe(pop);
    expect(pop.parentElement).toHaveAttribute("data-presence", "open");
    expect(pop.parentElement).not.toHaveAttribute("inert");
    expect(waapi.last().keyframes.at(-1)).toEqual(PRESETS.popover.enter.keyframes.at(-1));
    await settle();
    expect(screen.getByTestId("pop")).toBe(pop);
  });

  it("fades a backdrop in lockstep with a panel", async () => {
    const waapi = installWaapi();
    const panel = (open: boolean) => (
      <MotionProvider enabled>
        <PresenceSurface open={open} preset="panel" backdropClassName="test-backdrop">
          {open ? <div data-testid="panel">report</div> : null}
        </PresenceSurface>
      </MotionProvider>
    );
    const { container, rerender } = render(panel(false));
    rerender(panel(true));
    const targets = waapi.runs.map((run) => run.target);
    expect(targets).toContain(screen.getByTestId("panel"));
    expect(targets).toContain(container.querySelector(".test-backdrop"));
    for (const run of waapi.runs) expect(run.options.fill).toBe("backwards");
    const panelEl = screen.getByTestId("panel");
    const backdropEl = container.querySelector(".test-backdrop");
    rerender(panel(false));
    const exit = waapi.runs.slice(-2);
    expect(exit.map((run) => run.target)).toEqual([panelEl, backdropEl]);
    for (const run of exit) expect(run.options.fill).toBe("both");
    for (const run of exit) run.finish();
    expect(exit.some((run) => run.cancelled)).toBe(false);
    await settle();
    expect(screen.queryByTestId("panel")).toBeNull();
    expect(container.querySelector(".test-backdrop")).toBeNull();
    for (const run of exit) {
      expect(run.cancels).toBe(1);
      expect(run.connectedAtCancel).toBe(false);
    }
  });
});

function Overlay({ children }: { children?: ReactNode }) {
  return (
    <OverlayPortal>
      <div className="test-overlay-backdrop" data-testid="backdrop">
        <section className="test-overlay" role="dialog" aria-label="Overlay">
          overlay
          {children}
        </section>
      </div>
    </OverlayPortal>
  );
}

describe("PresenceSurface portal", () => {
  function Page({ open, enabled = true, children }: { open: boolean; enabled?: boolean; children?: ReactNode }) {
    return (
      <MotionProvider enabled={enabled}>
        <div className="page">
          <PresenceSurface open={open} preset="panel" panelSelector=".test-overlay" portal>
            {open ? <Overlay>{children}</Overlay> : null}
          </PresenceSurface>
        </div>
      </MotionProvider>
    );
  }

  it("a standalone overlay still portals itself to the body", () => {
    const { container } = render(<Overlay />);
    const backdrop = screen.getByTestId("backdrop");
    expect(backdrop.parentElement).toBe(document.body);
    expect(container.contains(backdrop)).toBe(false);
  });

  it("moves a portaled overlay's panel and fades its backdrop, in and out, then unmounts", async () => {
    const waapi = installWaapi();
    const { container, rerender } = render(<Page open={false} />);
    rerender(<Page open />);
    const backdrop = screen.getByTestId("backdrop");
    const panel = screen.getByRole("dialog");
    const wrapper = backdrop.parentElement!;
    expect(wrapper).toHaveClass("m-presence");
    expect(wrapper.parentElement).toBe(document.body);
    expect(container.contains(backdrop)).toBe(false);
    expect(document.querySelectorAll('[data-testid="backdrop"]')).toHaveLength(1);

    const enter = waapi.runs.slice(-2);
    const move = enter.find((run) => run.target === panel)!;
    const fade = enter.find((run) => run.target === backdrop)!;
    expect(move.keyframes).toEqual(PRESETS.panel.enter.keyframes);
    expect(move.options).toMatchObject({ duration: MOTION_DURATIONS.surface, fill: "backwards" });
    expect(fade.keyframes).toEqual(BACKDROP.enter.keyframes);
    expect(fade.options.duration).toBe(move.options.duration);
    for (const run of enter) await act(async () => run.finish());
    expect(panel.style.willChange).toBe("");
    expect(backdrop.style.willChange).toBe("");

    rerender(<Page open={false} />);
    expect(screen.getByTestId("backdrop")).toBe(backdrop);
    expect(wrapper).toHaveAttribute("data-presence", "exiting");
    expect(wrapper).toHaveAttribute("inert");
    const exit = waapi.runs.slice(-2);
    expect(exit.find((run) => run.target === panel)!.keyframes).toEqual(PRESETS.panel.exit!.keyframes);
    expect(exit.find((run) => run.target === backdrop)!.keyframes).toEqual(BACKDROP.exit!.keyframes);
    for (const run of exit) expect(run.options.fill).toBe("both");
    expect(fade.options.fill).toBe("backwards");
    for (const run of exit) run.finish();
    expect(exit.some((run) => run.cancelled)).toBe(false);
    expect(backdrop.isConnected).toBe(true);
    await settle();
    for (const run of exit) expect(run.connectedAtCancel).toBe(false);
    expect(screen.queryByTestId("backdrop")).toBeNull();
    expect(document.body.querySelector(".m-presence")).toBeNull();
    expect(panel.style.willChange).toBe("");
  });

  it("closes in the same render with motion off", () => {
    const waapi = installWaapi();
    const { rerender } = render(<Page open={false} enabled={false} />);
    rerender(<Page open enabled={false} />);
    expect(screen.getByTestId("backdrop").parentElement?.parentElement).toBe(document.body);
    rerender(<Page open={false} enabled={false} />);
    expect(screen.queryByTestId("backdrop")).toBeNull();
    expect(waapi.animate).not.toHaveBeenCalled();
  });

  it("lets an overlay opened inside a portaled one portal itself again", () => {
    render(
      <Page open>
        <Overlay />
      </Page>,
    );
    const backdrops = screen.getAllByTestId("backdrop");
    expect(backdrops).toHaveLength(2);
    const outer = backdrops.find((el) => el.parentElement?.classList.contains("m-presence"))!;
    const inner = backdrops.find((el) => el !== outer)!;
    expect(outer.parentElement!.parentElement).toBe(document.body);
    expect(inner.parentElement).toBe(document.body);
    expect(outer.contains(inner)).toBe(false);
  });

  it("cancels its runs when unmounted mid-entry", () => {
    const waapi = installWaapi();
    const { rerender, unmount } = render(<Page open={false} />);
    rerender(<Page open />);
    const panel = screen.getByRole("dialog");
    expect(panel.style.willChange).toBe("transform, opacity");
    unmount();
    expect(waapi.runs.every((run) => run.cancelled)).toBe(true);
    expect(panel.style.willChange).toBe("");
    expect(document.body.querySelector(".m-presence")).toBeNull();
  });
});

describe("ViewStage appear", () => {
  it("enters on mount only when asked to", () => {
    const waapi = installWaapi();
    const stage = (appear: boolean) => (
      <MotionProvider enabled>
        <ViewStage transitionKey="t-2" kind="tab" appear={appear} className="td-stage">
          <p>thread</p>
        </ViewStage>
      </MotionProvider>
    );
    const quiet = render(stage(false));
    expect(waapi.animate).not.toHaveBeenCalled();
    quiet.unmount();
    const { container } = render(stage(true));
    expect(waapi.animate).toHaveBeenCalledTimes(1);
    expect(waapi.last().target).toBe(container.querySelector(".td-stage"));
    expect(waapi.last().keyframes).toEqual(PRESETS.tab.enter.keyframes);
    expect(waapi.last().options.duration).toBe(MOTION_DURATIONS.control);
  });
});

describe("DisclosureMotion", () => {
  it("keeps hidden semantics and reveals on open only", async () => {
    const waapi = installWaapi();
    const fold = (open: boolean) => (
      <MotionProvider enabled>
        <DisclosureMotion open={open} id="panel" className="fold-panel">
          <p>inside</p>
        </DisclosureMotion>
      </MotionProvider>
    );
    const { container, rerender } = render(fold(false));
    const panel = container.querySelector<HTMLElement>("#panel")!;
    expect(panel).toHaveAttribute("hidden");
    expect(waapi.animate).not.toHaveBeenCalled();
    rerender(fold(true));
    expect(panel).not.toHaveAttribute("hidden");
    expect(waapi.last().target).toBe(panel);
    expect(waapi.last().keyframes).toEqual(PRESETS.disclosure.enter.keyframes);
    rerender(fold(false));
    expect(panel).toHaveAttribute("hidden");
    expect(waapi.last().cancelled).toBe(true);
    expect(panel.style.willChange).toBe("");
  });
});

const SLOTS: Record<string, { left: number; width: number }> = {
  a: { left: 4, width: 40 },
  b: { left: 48, width: 60 },
};

function mockOffsets() {
  const slot = (el: HTMLElement) => SLOTS[el.dataset.k ?? ""];
  vi.spyOn(HTMLElement.prototype, "offsetLeft", "get").mockImplementation(function (this: HTMLElement) {
    return slot(this)?.left ?? 0;
  });
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(function (this: HTMLElement) {
    return slot(this)?.width ?? 0;
  });
  vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockReturnValue(0);
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
    return slot(this) ? 24 : 0;
  });
}

function Tabs({ active, variant }: { active: string; variant?: "pill" | "underline" }) {
  const bar = useRef<HTMLDivElement | null>(null);
  const thumb = useSlidingIndicator({ containerRef: bar, activeKey: active, enabled: true, ...(variant ? { variant } : {}) });
  return (
    <div ref={bar} role="tablist" className="m-slider-track">
      {Object.keys(SLOTS).map((key) => (
        <button key={key} type="button" role="tab" data-k={key} aria-selected={key === active}>
          {key}
        </button>
      ))}
      <span ref={thumb} className="m-slider-thumb" data-testid="thumb" aria-hidden="true" />
    </div>
  );
}

describe("useSlidingIndicator", () => {
  it("computes transform-only keyframes between two slots", () => {
    const from = { left: 4, top: 0, width: 40, height: 24 };
    const to = { left: 48, top: 0, width: 60, height: 24 };
    const frames = slideKeyframes(from, to);
    expect(keysOf(frames).sort()).toEqual(["opacity", "transform"]);
    expect(frames[0]!.transform).toBe(`translate3d(4px, 0px, 0) scaleX(${40 / 60})`);
    expect(frames[1]!.transform).toBe("translate3d(48px, 0px, 0) scaleX(1)");
    expect(indicatorBox(to, "underline")).toEqual({ left: 48, top: 22, width: 60, height: 2 });
  });

  it("slides with transform only and lets go of will-change when it lands", async () => {
    mockOffsets();
    const waapi = installWaapi();
    const { rerender } = render(<Tabs active="a" />);
    expect(waapi.animate).not.toHaveBeenCalled();
    rerender(<Tabs active="b" />);
    const thumb = screen.getByTestId("thumb");
    const bar = screen.getByRole("tablist");
    expect(waapi.animate).toHaveBeenCalledTimes(1);
    const run = waapi.last();
    expect(run.target).toBe(thumb);
    expect(keysOf(run.keyframes).sort()).toEqual(["opacity", "transform"]);
    expect(run.keyframes[0]!.transform).toContain("translate3d(4px");
    expect(run.keyframes[1]!.transform).toBe("translate3d(48px, 0px, 0) scaleX(1)");
    expect(thumb.style.width).toBe("60px");
    expect(thumb.style.left).toBe("");
    expect(thumb).toHaveAttribute("aria-hidden", "true");
    expect(bar).toHaveAttribute("data-sliding", "true");
    expect(thumb.style.willChange).toBe("transform, opacity");
    expect(run.options).toMatchObject({ duration: MOTION_DURATIONS.control, easing: MOTION_EASING.inOut });
    await act(async () => run.finish());
    await settle();
    expect(thumb.style.willChange).toBe("");
    expect(bar).not.toHaveAttribute("data-sliding");
  });

  it("reverses from the visible pill instead of jumping to the previous destination", () => {
    mockOffsets();
    const waapi = installWaapi();
    const { rerender } = render(<Tabs active="a" />);
    rerender(<Tabs active="b" />);
    const first = waapi.last();
    vi.spyOn(screen.getByTestId("thumb"), "getBoundingClientRect").mockReturnValue(new DOMRect(29, 0, 50, 24));
    rerender(<Tabs active="a" />);
    expect(first.cancelled).toBe(true);
    expect(waapi.last().keyframes[0]?.transform).toBe("translate3d(29px, 0px, 0) scaleX(1.25)");
  });

  it("slides between rows of a wrapping bar", () => {
    const frames = slideKeyframes({ left: 120, top: 0, width: 40, height: 24 }, { left: 4, top: 30, width: 60, height: 24 });
    expect(frames[0]!.transform).toBe(`translate3d(120px, 0px, 0) scaleX(${40 / 60})`);
    expect(frames[1]!.transform).toBe("translate3d(4px, 30px, 0) scaleX(1)");
  });

  it("draws the underline variant on the item's bottom edge", () => {
    mockOffsets();
    const waapi = installWaapi();
    const { rerender } = render(<Tabs active="b" variant="underline" />);
    rerender(<Tabs active="a" variant="underline" />);
    const thumb = screen.getByTestId("thumb");
    expect(thumb.style.height).toBe("2px");
    expect(waapi.last().keyframes[1]!.transform).toBe("translate3d(4px, 22px, 0) scaleX(1)");
  });

  it("stands still without the Web Animations API", () => {
    mockOffsets();
    const { rerender } = render(<Tabs active="a" />);
    rerender(<Tabs active="b" />);
    expect(screen.getByRole("tablist")).not.toHaveAttribute("data-sliding");
    expect(screen.getByTestId("thumb").style.willChange).toBe("");
  });
});

const SRC = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (file: string) => readFile(path.join(SRC, file), "utf8");

describe("motion stylesheet invariants", () => {
  it("keeps the main gutter when a tab or review takes over scrolling", async () => {
    const layout = await read("styles/layout.css");
    expect(layout).toMatch(/\.main \{[^}]*scrollbar-gutter: stable;/);
    for (const file of ["styles/motion.css", "styles/mailbox.css"]) {
      expect(await read(file)).not.toMatch(/\.main:has[^{}]*\{[^}]*scrollbar-gutter: auto/);
    }
  });

  it("defines the semantic durations, curves and the one kill-switch", async () => {
    const css = await read("styles/motion.css");
    for (const [name, ms] of Object.entries(MOTION_DURATIONS)) {
      expect(css).toMatch(new RegExp(`--dur-${name}:\\s*${ms}ms`));
    }
    expect(css).toContain(`--ease-out: ${MOTION_EASING.out}`);
    expect(css).toContain(`--ease-in: ${MOTION_EASING.in}`);
    expect(css).toContain(`--ease-in-out: ${MOTION_EASING.inOut}`);
    const off = css.match(/\[data-motion="off"\]\s*\{([^}]*)\}/)?.[1] ?? "";
    for (const name of Object.keys(MOTION_DURATIONS)) expect(off).toMatch(new RegExp(`--dur-${name}:\\s*0ms`));
    expect(css).toMatch(/@media \(prefers-reduced-motion: reduce\)/);
  });

  it("never transitions a layout or paint-heavy property, nor contains layout on the stage", async () => {
    const css = await read("styles/motion.css");
    const transitions = [...css.matchAll(/transition:([^;]*);/g)].map((match) => match[1] ?? "");
    for (const value of transitions) {
      expect(value).not.toMatch(/\b(height|width|top|left|padding|margin|box-shadow|backdrop-filter|all)\b/);
    }
    const stage = css.match(/\.m-stage\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(stage).toMatch(/contain:\s*style/);
    expect(stage).not.toMatch(/layout/);
    expect(css).not.toMatch(/(^|\s|,)\.(win|side|toolbar)\s*\{/m);
  });

  it("never fades the fill of an item under a sliding thumb", async () => {
    const css = await read("styles/motion.css");
    const slider = css.match(/\.m-slider-track > :is\(([^)]*)\)\s*\{([^}]*)\}/);
    expect(slider?.[1]).toMatch(/\.stab/);
    expect(slider?.[1]).toMatch(/\.mb-filter/);
    expect(slider?.[1]).toMatch(/\.tl-chip/);
    expect(slider?.[2]).toMatch(/color/);
    expect(slider?.[2]).not.toMatch(/background/);
    expect(css).not.toMatch(/\.ptabs > \.m-slider-thumb/);
    expect(css).toMatch(/\.tl-chips > \.m-slider-thumb\s*\{/);
  });

  it("presses with a compositor scale only with motion on and the system allowing it", async () => {
    const css = await read("styles/motion.css");
    const allowed = css.match(/@media \(prefers-reduced-motion: no-preference\)\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
    expect(allowed).toMatch(/\[data-motion="on"\] :is\(\.btn, \.icon-btn, \.stab, \.mb-filter, \.tl-chip\):active:not\(:disabled\)\s*\{\s*transform: scale\(0\.975\);/);
    expect(allowed).toMatch(/\[data-motion="on"\] :is\(\.row, \.opt\):active:not\(:disabled\)\s*\{\s*transform: scale\(0\.99\);/);
    const outside = css.replace(allowed, "");
    expect(outside).not.toMatch(/:active[^{]*\{[^}]*transform:\s*scale/);
  });

  it("bounds the All Threads observer root through the page stage", async () => {
    const css = await read("styles/motion.css");
    expect(css).toMatch(/\.main:has\(> \.m-stage > \.mb\.all\)[^{]*\{[^}]*overflow: hidden/);
    expect(css).toMatch(/\.m-stage:has\(> \.mb\.all\)[^{]*\{[^}]*min-height: 0/);
  });

  it("is loaded right after tokens.css and leaves the lists' content-visibility alone", async () => {
    const main = await read("main.tsx");
    expect(main).toMatch(/import "\.\/styles\/tokens\.css";\nimport "\.\/styles\/motion\.css";/);
    const mailbox = await read("styles/mailbox.css");
    expect(mailbox).toMatch(/\.tc\s*\{\s*content-visibility:\s*auto;/);
  });
});

describe("toolbar layout invariants", () => {
  it("centres the search between two equal columns that no breadcrumb can widen", async () => {
    const css = await read("styles/layout.css");
    const toolbar = css.match(/\n\.toolbar\s*\{([^}]*)\}/)?.[1] ?? "";
    const columns = toolbar.match(/grid-template-columns:\s*([^;]*);/)?.[1] ?? "";
    expect(columns).toBe("minmax(34px, 1fr) minmax(0, 420px) minmax(0, 1fr)");
    expect(columns).not.toMatch(/\b(auto|max-content|min-content|fit-content)\b/);
    const tracks = columns.split(/\s+(?=minmax)/);
    expect(tracks[0]).toMatch(/1fr\)$/);
    expect(tracks[2]).toMatch(/1fr\)$/);
    const wrap = css.match(/\n\.search-wrap\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(wrap).toMatch(/width:\s*100%/);
    expect(wrap).toMatch(/max-width:\s*420px/);
    const status = await read("styles/ux-status.css");
    const crumbs = status.match(/\n\.crumbs\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(crumbs).toMatch(/min-width:\s*0/);
    expect(crumbs).toMatch(/max-width:\s*100%/);
    expect(crumbs).toMatch(/overflow:\s*hidden/);
  });

  it("clips a project tile from the start, so an arriving icon never changes its box", async () => {
    const base = await read("styles/base.css");
    expect(base.match(/\n\.av\s*\{([^}]*)\}/)?.[1]).toMatch(/overflow:\s*hidden/);
  });
});


describe("pane crossfades", () => {
  it("commits only the latest navigation and releases its snapshot", async () => {
    const root = document.documentElement;
    const motion = root.dataset.motion;
    const original = document.startViewTransition;
    const { container } = render(<main className="main" />);
    const pane = container.querySelector("main")!;
    const changes: string[] = [];
    const skip = vi.fn();
    const start = vi.fn((update: () => void) => ({
      ready: Promise.resolve(),
      finished: Promise.resolve().then(update),
      skipTransition: skip,
    }));
    try {
      document.startViewTransition = start as unknown as typeof original;
      root.dataset.motion = "on";
      crossfade("page", () => changes.push("first"));
      crossfade("page", () => changes.push("second"));
      expect(skip).toHaveBeenCalledOnce();
      expect(root.dataset.paneFade).toBe("page");
      await Promise.all(start.mock.results.map((result) => result.value.finished));
      expect(changes).toEqual(["second"]);
      expect(root.dataset.paneFade).toBeUndefined();
      expect(pane.style.getPropertyValue("view-transition-name")).toBe("");
      root.dataset.motion = "off";
      crossfade("page", () => changes.push("instant"));
      expect(changes).toEqual(["second", "instant"]);
      expect(start).toHaveBeenCalledTimes(2);
    } finally {
      document.startViewTransition = original;
      if (motion === undefined) delete root.dataset.motion;
      else root.dataset.motion = motion;
    }
  });
});
