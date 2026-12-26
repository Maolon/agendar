import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createRef, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { MailPostRequest, Snapshot } from "../api/types";
import { ActivityFeed } from "../components/ActivityFeed";
import { EvidenceCard } from "../components/EvidenceCard";
import { ReportCards } from "../components/Reports";
import { Shell } from "../components/Shell";
import { Sidebar } from "../components/Sidebar";
import { BACKDROP, MotionProvider, PRESETS, type CompositorKeyframe } from "../motion";
import type { InboxSelection, Selection } from "../state/ui";
import { MailboxView } from "../views/MailboxView";
import { FakeClient, imageBlob, makeDelivery, makeSnapshot, sha } from "./fixtures";

const ANCHOR = "2026-02-10T15:00:00.000Z";

interface Run {
  target: Element;
  keyframes: CompositorKeyframe[];
  options: KeyframeAnimationOptions;
  cancelled: boolean;
  finish: () => void;
}

function installWaapi() {
  const runs: Run[] = [];
  const animate = vi.fn(function (this: Element, keyframes: CompositorKeyframe[], options: KeyframeAnimationOptions) {
    const run = {
      target: this,
      keyframes,
      options,
      cancelled: false,
      onfinish: null as (() => void) | null,
      oncancel: null as (() => void) | null,
      currentTime: 0,
      cancel() {
        run.cancelled = true;
        run.oncancel?.();
      },
      finish() {
        run.onfinish?.();
      },
    };
    runs.push(run);
    return run as unknown as Animation;
  });
  Object.defineProperty(Element.prototype, "animate", { configurable: true, writable: true, value: animate });
  return { runs, animate, on: (el: Element | null) => runs.filter((run) => run.target === el) };
}

afterEach(() => {
  delete (Element.prototype as Partial<Element>).animate;
  vi.restoreAllMocks();
});

describe("overlays animate through a portaled presence", () => {
  it("a report opened from its card moves its panel and fades its backdrop in the body", async () => {
    const waapi = installWaapi();
    const user = userEvent.setup();
    const client = new FakeClient();
    const blob = { host: "h-01J00000000000000000000001", sha256: "d".repeat(64), bytes: 120, ext: "md" } as const;
    client.reports.set(blob.sha256, { mime: "text/markdown", sha256: blob.sha256, text: "# Findings" });
    const { container } = render(
      <ClientContext.Provider value={client}>
        <MotionProvider enabled>
          <ReportCards
            project="alpha"
            anchor={ANCHOR}
            reports={[
              {
                id: "01J00000000000000000000999",
                title: "Wake options compared",
                summary: "Hooks wake fastest.",
                report: blob,
                ts: "2026-02-10T14:00:00.000Z",
                session: "01J00000000000000000000101",
                harness: "claude_code",
              },
            ]}
          />
        </MotionProvider>
      </ClientContext.Provider>,
    );
    await user.click(screen.getByRole("button", { name: "Read the full report: Wake options compared" }));
    const backdrop = document.body.querySelector<HTMLElement>(".report-backdrop")!;
    const panel = backdrop.querySelector<HTMLElement>(".report")!;
    expect(container.contains(backdrop)).toBe(false);
    expect(backdrop.parentElement).toHaveClass("m-presence");
    expect(backdrop.parentElement!.parentElement).toBe(document.body);
    expect(waapi.on(panel)[0]!.keyframes).toEqual(PRESETS.panel.enter.keyframes);
    expect(waapi.on(backdrop)[0]!.keyframes).toEqual(BACKDROP.enter.keyframes);
    await act(async () => {
      for (const run of waapi.runs) run.finish();
    });

    await user.click(within(panel).getByRole("button", { name: /Close/ }));
    expect(backdrop.parentElement).toHaveAttribute("data-presence", "exiting");
    expect(waapi.on(panel).at(-1)!.keyframes).toEqual(PRESETS.panel.exit!.keyframes);
    await act(async () => {
      for (const run of [...waapi.on(panel), ...waapi.on(backdrop)]) run.finish();
      await Promise.resolve();
    });
    expect(document.body.querySelector(".report-backdrop")).toBeNull();
  });

  it("a screenshot opened from its evidence card scales its viewer in as a modal", async () => {
    const waapi = installWaapi();
    const user = userEvent.setup();
    const client = new FakeClient();
    const shot = sha(0xc1);
    client.reports.set(shot, { mime: "image/png", media_token: "token-c", sha256: shot });
    const delivery = makeDelivery({
      demos: [{ kind: "screenshot", body: { blob: imageBlob(shot), alt: "Search results" } }],
    });
    render(
      <ClientContext.Provider value={client}>
        <MotionProvider enabled>
          <EvidenceCard project="alpha" delivery={delivery} />
        </MotionProvider>
      </ClientContext.Provider>,
    );
    await user.click(await screen.findByRole("button", { name: "Open screenshot full size: Search results" }));
    const backdrop = document.body.querySelector<HTMLElement>(".mv-backdrop")!;
    const body = backdrop.querySelector<HTMLElement>(".mv-body")!;
    expect(backdrop.parentElement).toHaveClass("m-presence");
    expect(waapi.on(body)[0]!.keyframes).toEqual(PRESETS.modal.enter.keyframes);
    expect(waapi.on(backdrop)[0]!.keyframes).toEqual(BACKDROP.enter.keyframes);
  });

  it("without motion an overlay opens and closes at once, still in the body", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    const shot = sha(0xc2);
    client.reports.set(shot, { mime: "image/png", media_token: "token-d", sha256: shot });
    const delivery = makeDelivery({
      demos: [{ kind: "screenshot", body: { blob: imageBlob(shot), alt: "Empty state" } }],
    });
    render(
      <ClientContext.Provider value={client}>
        <MotionProvider enabled={false}>
          <EvidenceCard project="alpha" delivery={delivery} />
        </MotionProvider>
      </ClientContext.Provider>,
    );
    await user.click(await screen.findByRole("button", { name: "Open screenshot full size: Empty state" }));
    expect(document.body.querySelector(".mv-backdrop")?.parentElement?.parentElement).toBe(document.body);
    await user.keyboard("{Escape}");
    expect(document.body.querySelector(".mv-backdrop")).toBeNull();
  });
});

describe("the thread pane", () => {
  function post(client: FakeClient, request: MailPostRequest): string {
    const result = client.mailbox.post(client.snapshot.state.projects[request.project], request);
    if ("refused" in result) throw new Error(result.refused.message);
    return result.thread_id;
  }

  it("glides the next thread's messages in on a switch, never on the first open", () => {
    const waapi = installWaapi();
    const client = new FakeClient(makeSnapshot());
    const first = post(client, { project: "alpha", subject: "Header overlap", body: "The header overlaps" });
    const second = post(client, { project: "alpha", subject: "Logo size", body: "Make the logo bigger" });
    let navigate!: (selection: InboxSelection) => void;
    function Harness() {
      const [selection, setSelection] = useState<InboxSelection>({ kind: "inbox", project: "alpha" });
      navigate = setSelection;
      return (
        <ClientContext.Provider value={client}>
          <MotionProvider enabled>
            <MailboxView
              snapshot={structuredClone(client.snapshot)}
              selection={selection}
              canMutate={false}
              embedded
              onNavigate={setSelection}
              onOpenProject={vi.fn()}
              onOpenStep={vi.fn()}
              onRefresh={vi.fn()}
            />
          </MotionProvider>
        </ClientContext.Provider>
      );
    }
    const { container } = render(<Harness />);
    const stageRuns = () => waapi.runs.filter((run) => (run.target as HTMLElement).classList.contains("td-stage"));

    act(() => navigate({ kind: "inbox", project: "alpha", threadId: first }));
    const drawer = container.querySelector<HTMLElement>(".td")!;
    expect(waapi.on(drawer)[0]!.keyframes).toEqual(PRESETS.drawer.enter.keyframes);
    expect(stageRuns()).toHaveLength(0);

    act(() => navigate({ kind: "inbox", project: "alpha", threadId: second }));
    const runs = stageRuns();
    expect(runs).toHaveLength(1);
    expect(runs[0]!.target).toBe(container.querySelector(".td .td-body > .td-stage"));
    expect(runs[0]!.keyframes).toEqual(PRESETS.tab.enter.keyframes);
    expect(waapi.on(container.querySelector(".td")).filter((run) => !run.cancelled)).toHaveLength(0);
  });
});

describe("the activity chips", () => {
  it("slide the chosen chip's pill to the next one", async () => {
    const waapi = installWaapi();
    const user = userEvent.setup();
    vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(60);
    vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(24);
    const project = makeSnapshot().state.projects.alpha!;
    const items = Array.from({ length: 3 }, (_, i) => ({
      ts: `2026-02-10T14:0${i}:00.000Z`,
      actor: "Claude Code",
      actor_kind: "agent" as const,
      icon: "check",
      text: `Claude Code finished step ${i}`,
      detail: null,
      node: null,
      count: 1,
    }));
    render(
      <MotionProvider enabled>
        <ActivityFeed items={items} state={project} anchor={ANCHOR} />
      </MotionProvider>,
    );
    const bar = screen.getByRole("group", { name: "Filter activity" });
    expect(bar).toHaveClass("m-slider-track");
    const thumb = bar.querySelector<HTMLElement>(":scope > .m-slider-thumb")!;
    expect(thumb).toHaveAttribute("aria-hidden", "true");
    const chips = within(bar).getAllByRole("button");
    await user.click(chips[1]!);
    expect(waapi.on(thumb)).toHaveLength(1);
    expect(bar).toHaveAttribute("data-sliding", "true");
  });
});

describe("the sidebar's snoozed and closed lists", () => {
  it("reveal with the disclosure motion", async () => {
    const waapi = installWaapi();
    const user = userEvent.setup();
    const snapshot: Snapshot = makeSnapshot();
    snapshot.needs[1]!.snoozed_until = "2099-01-01T00:00:00.000Z";
    const { container } = render(
      <MotionProvider enabled>
        <Sidebar snapshot={snapshot} selection={null} quietOpen={false} onSelect={vi.fn()} onToggleQuiet={vi.fn()} />
      </MotionProvider>,
    );
    expect(container.querySelector(".side-reveal [data-row]")).toBeNull();
    await user.click(screen.getByRole("button", { name: "1 snoozed" }));
    const reveal = container.querySelector<HTMLElement>(".side-reveal.m-disclosure")!;
    expect(reveal.querySelector(`[data-row="need:${snapshot.needs[1]!.id}"]`)).not.toBeNull();
    expect(waapi.on(reveal)[0]!.keyframes).toEqual(PRESETS.disclosure.enter.keyframes);
    await user.click(screen.getByRole("button", { name: /Hide snoozed/i }));
    expect(container.querySelector(".side-reveal")).toBeNull();
  });
});

describe("the page scroll", () => {
  function shell(selection: Selection | null) {
    return (
      <Shell
        snapshot={makeSnapshot()}
        phase="ready"
        error={null}
        filter=""
        selection={selection}
        quietOpen={false}
        devFixture={false}
        motion={false}
        pulses={new Set()}
        searchRef={createRef<HTMLInputElement>()}
        onFilter={vi.fn()}
        onSelect={vi.fn()}
        onToggleQuiet={vi.fn()}
        onRefresh={vi.fn()}
      >
        <p>content</p>
      </Shell>
    );
  }

  it("starts a new page at its top and keeps it for a move inside a page", () => {
    const { container, rerender } = render(shell({ kind: "inbox" }));
    const main = container.querySelector<HTMLElement>("main.main")!;
    main.scrollTop = 420;
    rerender(shell({ kind: "inbox", project: "alpha", threadId: "t-1" }));
    expect(main.scrollTop).toBe(420);
    rerender(shell({ kind: "project", id: "alpha" }));
    expect(main.scrollTop).toBe(0);
    main.scrollTop = 300;
    rerender(shell({ kind: "project", id: "beta" }));
    expect(main.scrollTop).toBe(0);
  });
});

describe("the media viewer's stage size", () => {
  it("follows the layout box, not a client rect scaled by the viewer's entry", async () => {
    const { renderHook } = await import("@testing-library/react");
    const { useViewport } = await import("../components/ImageViewport");
    let notify: ResizeObserverCallback | null = null;
    class FakeResizeObserver {
      constructor(callback: ResizeObserverCallback) {
        notify = callback;
      }
      observe(): void {}
      unobserve(): void {}
      disconnect(): void {}
    }
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);
    try {
      const { result } = renderHook(() => useViewport());
      const node = document.createElement("div");
      vi.spyOn(node, "getBoundingClientRect").mockReturnValue({ width: 780, height: 487.5 } as DOMRect);
      act(() => result.current.stageRef(node));
      const image = { naturalWidth: 3200, naturalHeight: 2000 } as HTMLImageElement;
      act(() => result.current.onImageLoad(image));
      const scaled = result.current.view!.scale;
      act(() =>
        notify!(
          [{ borderBoxSize: [{ inlineSize: 800, blockSize: 500 }] } as unknown as ResizeObserverEntry],
          {} as ResizeObserver,
        ),
      );
      expect(result.current.view!.scale).toBeGreaterThan(scaled);
      const { result: plain } = renderHook(() => useViewport());
      const unscaled = document.createElement("div");
      vi.spyOn(unscaled, "getBoundingClientRect").mockReturnValue({ width: 800, height: 500 } as DOMRect);
      act(() => plain.current.stageRef(unscaled));
      act(() => plain.current.onImageLoad(image));
      expect(result.current.view).toEqual(plain.current.view);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
