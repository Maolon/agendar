import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { useRef, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import { settle as settleMail } from "../dev/fixtureMail";
import {
  FLIP_ARRIVAL_MS,
  FLIP_DURATION_MS,
  FLIP_MAX_DELTA_PX,
  flipDelta,
  flipKeyframes,
  MOTION_EASING,
  MotionProvider,
  REST,
  risenKeys,
  useFlipList,
  type CompositorKeyframe,
} from "../motion";
import type { InboxSelection } from "../state/ui";
import { ALL_THREADS_PAGE, MailboxView } from "../views/MailboxView";
import { FakeClient, makeSnapshot } from "./fixtures";

class FakeAnimation {
  onfinish: (() => void) | null = null;
  oncancel: (() => void) | null = null;
  cancelled = false;
  finished = false;
  progress = 0;
  currentTime: number | null = 0;
  readonly ready = Promise.resolve(this);
  constructor(
    readonly target: Element,
    readonly keyframes: CompositorKeyframe[],
    readonly options: KeyframeAnimationOptions,
  ) {}
  cancel(): void {
    this.cancelled = true;
    this.oncancel?.();
  }
  finish(): void {
    this.finished = true;
    this.onfinish?.();
  }
  get inFlight(): boolean {
    return !this.cancelled && !this.finished;
  }
  get from(): number {
    return Number(/translate3d\(0, (-?[\d.]+)px, 0\)/.exec(this.keyframes[0]?.transform ?? "")?.[1] ?? 0);
  }
}

const ITEM = "li[data-thread]";
const CONTAINER = '[data-testid="feed"], .all-feed, .chan-stream';

let runs: FakeAnimation[] = [];
const layout: { top: number; row: number; scrollTop: number; anchor: string | null; anchorTop: number } = {
  top: 40,
  row: 100,
  scrollTop: 0,
  anchor: null,
  anchorTop: 0,
};

function flips(): FakeAnimation[] {
  return runs.filter((run) => run.target.matches(ITEM));
}

function flipOf(id: string, among: FakeAnimation[] = flips()): FakeAnimation | undefined {
  return among.find((run) => run.target.getAttribute("data-thread") === id);
}

function item(id: string): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>(ITEM)].find((el) => el.dataset.thread === id);
  if (!found) throw new Error(`no item ${id}`);
  return found;
}

function domRect(top: number, height: number): DOMRect {
  return { x: 0, y: top, top, left: 0, right: 800, bottom: top + height, width: 800, height, toJSON: () => ({}) } as DOMRect;
}

beforeEach(() => {
  runs = [];
  Object.assign(layout, { top: 40, row: 100, scrollTop: 0, anchor: null, anchorTop: 0 });
  Object.defineProperty(Element.prototype, "animate", {
    configurable: true,
    writable: true,
    value: function (this: Element, keyframes: CompositorKeyframe[], options: KeyframeAnimationOptions) {
      const run = new FakeAnimation(this, keyframes, options);
      runs.push(run);
      return run as unknown as Animation;
    },
  });
  Object.defineProperty(Element.prototype, "scrollIntoView", { configurable: true, writable: true, value: vi.fn() });
  Object.defineProperty(Element.prototype, "scrollTop", {
    configurable: true,
    get(this: Element) {
      return this.matches(CONTAINER) ? layout.scrollTop : 0;
    },
    set() {
    },
  });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (this.matches(CONTAINER)) return domRect(layout.top, 400);
    if (!this.matches(ITEM)) return domRect(0, 0);
    const all = [...document.querySelectorAll(ITEM)];
    const index = all.indexOf(this);
    const run = runs.find((candidate) => candidate.target === this && candidate.inFlight);
    const offset = run ? run.from * (1 - run.progress) : 0;
    const held = layout.anchor === null ? -1 : all.findIndex((el) => el.getAttribute("data-thread") === layout.anchor);
    const origin = held < 0 ? layout.top - layout.scrollTop : layout.anchorTop - held * layout.row;
    return domRect(origin + index * layout.row + offset, layout.row);
  });
});

afterEach(() => {
  delete (Element.prototype as Partial<Element>).animate;
  delete (Element.prototype as Partial<Element>).scrollIntoView;
  delete (Element.prototype as { scrollTop?: number }).scrollTop;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

async function settle(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function List({ ids, scope = "list", promoted = null }: { ids: string[]; scope?: string; promoted?: string | null }) {
  const feed = useRef<HTMLDivElement | null>(null);
  useFlipList(feed, ids, scope, { promotedId: promoted });
  return (
    <div data-testid="feed" ref={feed}>
      <ol>
        {ids.map((id) => (
          <li key={id} data-thread={id}>
            {id}
          </li>
        ))}
      </ol>
    </div>
  );
}

function mountList(ids: string[], props: { scope?: string; promoted?: string | null; motion?: boolean } = {}) {
  const { motion = true, ...rest } = props;
  const view = render(
    <MotionProvider enabled={motion}>
      <List ids={ids} {...rest} />
    </MotionProvider>,
  );
  return {
    ...view,
    update: (next: string[], more: { scope?: string; promoted?: string | null; motion?: boolean } = {}) => {
      const { motion: nextMotion = motion, ...nextRest } = { ...rest, ...more };
      view.rerender(
        <MotionProvider enabled={nextMotion}>
          <List ids={next} {...nextRest} />
        </MotionProvider>,
      );
    },
  };
}

describe("FLIP helpers", () => {
  it("sees a reorder only when two kept keys swapped places, and which ones moved up", () => {
    expect([...risenKeys(["a", "b", "c"], ["b", "a", "c"])]).toEqual(["b"]);
    expect([...risenKeys(["a", "b", "c", "d"], ["d", "a", "b", "c"])]).toEqual(["d"]);
    expect([...risenKeys(["a", "b", "c", "d"], ["c", "d", "a", "b"])]).toEqual(["c", "d"]);
    expect([...risenKeys(["a", "b", "c"], ["n", "c", "a", "b"])]).toEqual(["c"]);
    expect(risenKeys(["a", "b"], ["a", "b", "c", "d"]).size).toBe(0);
    expect(risenKeys(["a", "b"], ["n", "a", "b"]).size).toBe(0);
    expect(risenKeys(["a", "b", "c"], ["a", "c"]).size).toBe(0);
    expect(risenKeys(["a", "b"], ["x", "y"]).size).toBe(0);
    expect(risenKeys(["a", "b"], ["a", "b"]).size).toBe(0);
    expect(risenKeys([], ["a"]).size).toBe(0);
  });

  it("ignores a move under 2px, clamps a long one, and animates transform alone", () => {
    expect(flipDelta(100, 100)).toBe(0);
    expect(flipDelta(101.5, 100)).toBe(0);
    expect(flipDelta(102, 100)).toBe(2);
    expect(flipDelta(0, 300)).toBe(-300);
    expect(flipDelta(5000, 0)).toBe(FLIP_MAX_DELTA_PX);
    expect(flipDelta(0, 5000)).toBe(-FLIP_MAX_DELTA_PX);
    expect(FLIP_MAX_DELTA_PX).toBe(1200);
    const frames = flipKeyframes(120);
    expect(frames).toEqual([{ transform: "translate3d(0, 120px, 0)" }, { transform: "translate3d(0, 0, 0)" }]);
    expect(frames[1]!.transform).toBe(REST);
    expect([...new Set(frames.flatMap((frame) => Object.keys(frame)))]).toEqual(["transform"]);
  });
});

describe("useFlipList", () => {
  it("glides the answered thread up over the one it displaces, with transform only", async () => {
    const list = mountList(["a", "b", "c", "d"]);
    expect(flips()).toHaveLength(0);

    list.update(["b", "a", "c", "d"]);
    expect(flips()).toHaveLength(2);
    const up = flipOf("b")!;
    const down = flipOf("a")!;
    expect(up.keyframes).toEqual([{ transform: "translate3d(0, 100px, 0)" }, { transform: "translate3d(0, 0, 0)" }]);
    expect(down.keyframes).toEqual([{ transform: "translate3d(0, -100px, 0)" }, { transform: "translate3d(0, 0, 0)" }]);
    for (const run of flips()) {
      expect(run.options).toMatchObject({ duration: FLIP_DURATION_MS, easing: MOTION_EASING.inOut, fill: "backwards" });
    }
    expect(FLIP_DURATION_MS).toBeGreaterThanOrEqual(280);
    expect(FLIP_DURATION_MS).toBeLessThanOrEqual(320);
    expect(item("b")).toHaveAttribute("data-flip-promoted", "true");
    expect(item("a")).not.toHaveAttribute("data-flip-promoted");
    expect(item("b").style.willChange).toBe("transform, opacity");
    expect(item("b")).not.toHaveAttribute("data-just-promoted");
    expect(Element.prototype.scrollIntoView).not.toHaveBeenCalled();

    act(() => {
      up.finish();
      down.finish();
    });
    await settle();
    expect(item("b")).not.toHaveAttribute("data-flip-promoted");
    expect(item("b").style.willChange).toBe("");
    expect(item("a").style.willChange).toBe("");
  });

  it("moves a thread from #4 to the top and everything it passes down by one", () => {
    const list = mountList(["a", "b", "c", "d"]);
    list.update(["d", "a", "b", "c"]);
    expect(flipOf("d")!.keyframes[0]).toEqual({ transform: "translate3d(0, 300px, 0)" });
    for (const id of ["a", "b", "c"]) {
      expect(flipOf(id)!.keyframes[0]).toEqual({ transform: "translate3d(0, -100px, 0)" });
      expect(item(id)).not.toHaveAttribute("data-flip-promoted");
    }
    expect(item("d")).toHaveAttribute("data-flip-promoted", "true");
  });

  it("never animates across a scope change, and animates again inside the new scope", () => {
    const list = mountList(["a", "b", "c"], { scope: "alpha|open|" });
    list.update(["c", "x", "a", "b"], { scope: "alpha|all|" });
    expect(flips()).toHaveLength(0);
    list.update(["b", "a"], { scope: "beta|all|" });
    expect(flips()).toHaveLength(0);
    list.update(["a", "b"], { scope: "beta|all|ui" });
    expect(flips()).toHaveLength(0);
    for (const el of document.querySelectorAll(ITEM)) expect(el).not.toHaveAttribute("data-flip-promoted");

    list.update(["b", "a"], { scope: "beta|all|ui" });
    expect(flips()).toHaveLength(2);
    expect(flipOf("b")!.from).toBe(100);
    expect(flipOf("a")!.from).toBe(-100);
  });

  it("does not animate an appended page, a new thread, a removed one, or a list that only grew", () => {
    const list = mountList(["a", "b"]);
    list.update(["a", "b", "c", "d"]);
    list.update(["n", "a", "b", "c", "d"]);
    list.update(["n", "a", "c", "d"]);
    layout.row = 160;
    list.update(["n", "a", "c", "d"]);
    expect(flips()).toHaveLength(0);
    expect(runs).toHaveLength(0);

    list.update(["a", "n", "c", "d"]);
    expect(flips()).toHaveLength(2);
    expect(flipOf("a")!.from).toBe(160);
    expect(flipOf("n")!.from).toBe(-160);
  });

  it("runs nothing with motion off, and still marks where the answered thread landed", () => {
    const list = mountList(["a", "b", "c"], { motion: false });
    layout.scrollTop = 150;
    list.update(["c", "a", "b"], { promoted: "c" });
    expect(runs).toHaveLength(0);
    for (const el of document.querySelectorAll<HTMLElement>(ITEM)) {
      expect(el).not.toHaveAttribute("data-flip-promoted");
      expect(el.style.willChange).toBe("");
    }
    expect(item("c")).toHaveAttribute("data-just-promoted", "true");
    expect(Element.prototype.scrollIntoView).toHaveBeenCalledTimes(1);
    expect(Element.prototype.scrollIntoView).toHaveBeenCalledWith({ block: "nearest", behavior: "instant" });
  });

  it("stops the runs in flight when motion is turned off", async () => {
    const list = mountList(["a", "b"]);
    list.update(["b", "a"]);
    expect(flips().every((run) => run.inFlight)).toBe(true);
    list.update(["b", "a"], { motion: false });
    await settle();
    expect(flips().every((run) => run.cancelled)).toBe(true);
    expect(item("b")).not.toHaveAttribute("data-flip-promoted");
    expect(item("b").style.willChange).toBe("");
  });

  it("never takes the reader's scrolling for a move", () => {
    const list = mountList(["a", "b", "c", "d"]);
    layout.scrollTop = 250;
    list.update(["a", "b", "c", "d"]);
    layout.top = 90;
    layout.scrollTop = 30;
    expect(flips()).toHaveLength(0);
    list.update(["b", "a", "c", "d"]);
    expect(flips()).toHaveLength(2);
    expect(flipOf("b")!.from).toBe(100);
    expect(flipOf("a")!.from).toBe(-100);
  });

  it("follows the engine when it holds the answered thread still and shifts the scroll instead", async () => {
    vi.useFakeTimers();
    const list = mountList(["a", "b", "c", "d"]);
    Object.assign(layout, { anchor: "c", anchorTop: 300 });
    list.update(["c", "a", "b", "d"], { promoted: "c" });

    expect(flipOf("c")).toBeUndefined();
    expect(flipOf("a")!.from).toBe(-300);
    expect(flipOf("b")!.from).toBe(-300);
    expect(flipOf("d")!.from).toBe(-200);
    expect(item("c")).toHaveAttribute("data-flip-promoted", "true");
    expect(item("c")).toHaveAttribute("data-just-promoted", "true");
    expect(Element.prototype.scrollIntoView).not.toHaveBeenCalled();
    for (const id of ["a", "b", "d"]) expect(item(id)).not.toHaveAttribute("data-flip-promoted");

    const [one, ...rest] = flips();
    await act(async () => {
      one!.finish();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(item("c")).toHaveAttribute("data-flip-promoted", "true");
    await act(async () => {
      rest.forEach((run) => run.finish());
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(item("c")).not.toHaveAttribute("data-flip-promoted");
  });

  it("clamps a thread coming from far down", () => {
    const ids = Array.from({ length: 30 }, (_, at) => `t${at}`);
    const list = mountList(ids);
    list.update([ids[29]!, ...ids.slice(0, 29)]);
    expect(flipOf("t29")!.from).toBe(FLIP_MAX_DELTA_PX);
    expect(flipOf("t0")!.from).toBe(-100);
  });

  it("cancels the runs in flight before measuring again, and continues from where each item was", async () => {
    const list = mountList(["a", "b", "c"]);
    list.update(["b", "a", "c"]);
    const first = flips();
    expect(first).toHaveLength(2);
    for (const run of first) run.progress = 0.5;

    list.update(["a", "b", "c"]);
    expect(first.every((run) => run.cancelled)).toBe(true);
    const second = flips().filter((run) => !first.includes(run));
    expect(second).toHaveLength(2);
    expect(flipOf("a", second)!.from).toBe(50);
    expect(flipOf("b", second)!.from).toBe(-50);
    expect(item("a")).toHaveAttribute("data-flip-promoted", "true");
    expect(item("b")).not.toHaveAttribute("data-flip-promoted");

    await settle();
    expect(item("a")).toHaveAttribute("data-flip-promoted", "true");
    act(() => second.forEach((run) => run.finish()));
    await settle();
    expect(item("a")).not.toHaveAttribute("data-flip-promoted");
  });

  it("brings the answered thread into view when it landed above the visible part, and marks it for a moment", () => {
    vi.useFakeTimers();
    const list = mountList(["a", "b", "c", "d"]);
    layout.scrollTop = 220;
    const scroll = vi.mocked(Element.prototype.scrollIntoView);
    scroll.mockImplementation(() => {
      layout.scrollTop = 0;
    });
    list.update(["d", "a", "b", "c"], { promoted: "d" });

    expect(scroll).toHaveBeenCalledTimes(1);
    expect(scroll.mock.instances[0]).toBe(item("d"));
    expect(scroll).toHaveBeenCalledWith({ block: "nearest", behavior: "instant" });
    expect(item("d")).toHaveAttribute("data-just-promoted", "true");
    for (const id of ["a", "b", "c"]) expect(item(id)).not.toHaveAttribute("data-just-promoted");
    expect(flipOf("d")!.from).toBe(80);
    for (const id of ["a", "b", "c"]) expect(flipOf(id)!.from).toBe(-320);

    act(() => {
      vi.advanceTimersByTime(FLIP_ARRIVAL_MS - 1);
    });
    expect(item("d")).toHaveAttribute("data-just-promoted", "true");
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(item("d")).not.toHaveAttribute("data-just-promoted");
    expect(FLIP_ARRIVAL_MS).toBe(900);
  });

  it("does not scroll when the answered thread landed in view, nor mark one that did not move up", () => {
    vi.useFakeTimers();
    const list = mountList(["a", "b", "c"]);
    list.update(["b", "a", "c"], { promoted: "b" });
    expect(item("b")).toHaveAttribute("data-just-promoted", "true");
    expect(Element.prototype.scrollIntoView).not.toHaveBeenCalled();

    act(() => {
      flips().forEach((run) => run.finish());
      vi.advanceTimersByTime(FLIP_ARRIVAL_MS);
    });
    expect(item("b")).not.toHaveAttribute("data-just-promoted");
    list.update(["b", "c", "a"], { promoted: "b" });
    expect(item("b")).not.toHaveAttribute("data-just-promoted");
    list.update(["c", "b", "a"], { promoted: "b" });
    expect(item("b")).not.toHaveAttribute("data-just-promoted");
    expect(Element.prototype.scrollIntoView).not.toHaveBeenCalled();
  });

  it("leaves no run, mark or timer behind on unmount", async () => {
    vi.useFakeTimers();
    const list = mountList(["a", "b", "c"]);
    list.update(["c", "a", "b"], { promoted: "c" });
    const moved = item("c");
    const live = flips();
    expect(moved).toHaveAttribute("data-just-promoted", "true");
    expect(moved).toHaveAttribute("data-flip-promoted", "true");
    expect(vi.getTimerCount()).toBe(1);

    list.unmount();
    expect(live.every((run) => run.cancelled)).toBe(true);
    expect(moved).not.toHaveAttribute("data-just-promoted");
    expect(moved).not.toHaveAttribute("data-flip-promoted");
    expect(moved.style.willChange).toBe("");
    expect(vi.getTimerCount()).toBe(0);
  });
});

const DAY = Date.parse("2026-02-10T08:00:00.000Z");

function addThreads(client: FakeClient, project: string, n: number): string[] {
  const state = client.snapshot.state.projects[project]!;
  const ids: string[] = [];
  for (let at = 0; at < n; at += 1) {
    const result = client.mailbox.post(state, { project, subject: `${project} ${at}`, body: `Body ${at}` });
    if ("refused" in result) throw new Error(result.refused.message);
    const thread = state.mail![result.thread_id]!;
    const when = new Date(DAY + at * 60_000).toISOString();
    thread.created_at = when;
    thread.updated_at = when;
    thread.messages[0]!.created_at = when;
    ids.push(result.thread_id);
  }
  settleMail(state);
  return ids;
}

function Harness({
  client,
  initial,
  embedded,
  motion = true,
}: {
  client: FakeClient;
  initial: InboxSelection;
  embedded: boolean;
  motion?: boolean;
}) {
  const [selection, setSelection] = useState<InboxSelection>(initial);
  const [, setTick] = useState(0);
  return (
    <MotionProvider enabled={motion}>
      <ClientContext.Provider value={client}>
        <MailboxView
          snapshot={structuredClone(client.snapshot)}
          selection={selection}
          canMutate
          embedded={embedded}
          onNavigate={setSelection}
          onOpenProject={vi.fn()}
          onOpenStep={vi.fn()}
          onRefresh={() => setTick((tick) => tick + 1)}
        />
      </ClientContext.Provider>
    </MotionProvider>
  );
}

function cardIds(): string[] {
  return [...document.querySelectorAll<HTMLElement>(".all-cards > li")].map((card) => card.dataset.thread!);
}

function rowIds(): string[] {
  return [...document.querySelectorAll<HTMLElement>(".chan-msgs > li")].map((row) => row.dataset.thread!);
}

describe("All Threads reorders with motion", () => {
  it("glides the card just answered to the top, marks where it landed, and lets go of the mark", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 4);
    const [fourth, third, second, first] = ids as [string, string, string, string];
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    expect(cardIds()).toEqual([first, second, third, fourth]);
    expect(item(first).closest(".all-feed")).not.toBeNull();
    expect(flips()).toHaveLength(0);

    const card = within(item(second));
    await user.click(card.getByRole("textbox", { name: "Reply…" }));
    await user.type(card.getByRole("textbox", { name: "Reply…" }), "On it");
    expect(flips()).toHaveLength(0);
    await user.click(card.getByRole("button", { name: /^Reply/ }));

    await waitFor(() => expect(cardIds()).toEqual([second, first, third, fourth]));
    expect(flips()).toHaveLength(2);
    expect(flipOf(second)!.keyframes).toEqual([
      { transform: "translate3d(0, 100px, 0)" },
      { transform: "translate3d(0, 0, 0)" },
    ]);
    expect(flipOf(first)!.keyframes).toEqual([
      { transform: "translate3d(0, -100px, 0)" },
      { transform: "translate3d(0, 0, 0)" },
    ]);
    expect(item(second)).toHaveAttribute("data-flip-promoted", "true");
    expect(item(first)).not.toHaveAttribute("data-flip-promoted");
    expect(item(second)).toHaveAttribute("data-just-promoted", "true");
    expect(item(first)).not.toHaveAttribute("data-just-promoted");

    act(() => flips().forEach((run) => run.finish()));
    await settle();
    expect(item(second)).not.toHaveAttribute("data-flip-promoted");
    await waitFor(() => expect(item(second)).not.toHaveAttribute("data-just-promoted"), { timeout: 3000 });
    expect(flips()).toHaveLength(2);
    expect(cardIds()).toEqual([second, first, third, fourth]);
  });

  it("clears the mark with the view when it unmounts first", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 3);
    const second = ids[1]!;
    const view = render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const card = within(item(second));
    await user.click(card.getByRole("textbox", { name: "Reply…" }));
    await user.type(card.getByRole("textbox", { name: "Reply…" }), "On it");
    await user.click(card.getByRole("button", { name: /^Reply/ }));
    await waitFor(() => expect(cardIds()[0]).toBe(second));
    const moved = item(second);
    const live = flips();
    expect(moved).toHaveAttribute("data-just-promoted", "true");

    view.unmount();
    expect(moved).not.toHaveAttribute("data-just-promoted");
    expect(moved).not.toHaveAttribute("data-flip-promoted");
    expect(live.length).toBeGreaterThan(0);
    expect(live.every((run) => run.cancelled)).toBe(true);
  });

  it("a reply from an agent moves the thread up without the human's mark or a scroll", async () => {
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 4);
    const oldest = ids[0]!;
    const view = render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    layout.scrollTop = 220;

    const state = client.snapshot.state.projects.alpha!;
    const thread = state.mail![oldest]!;
    const when = new Date(DAY + 3_600_000).toISOString();
    thread.messages.push({
      id: "01J00000000000000000000R01",
      author: { role: "agent", agent: { session: "01J00000000000000000000AGY", harness: "agy" } },
      body: "Done",
      created_at: when,
    });
    thread.updated_at = when;
    settleMail(state);
    view.rerender(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);

    expect(cardIds()[0]).toBe(oldest);
    expect(flips()).toHaveLength(4);
    expect(flipOf(oldest)!.from).toBe(300);
    expect(item(oldest)).toHaveAttribute("data-flip-promoted", "true");
    expect(item(oldest)).not.toHaveAttribute("data-just-promoted");
    expect(Element.prototype.scrollIntoView).not.toHaveBeenCalled();
  });

  it("switching the filter, the channel or the tag never slides a card", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const alpha = addThreads(client, "alpha", 4);
    const beta = addThreads(client, "beta", 2);
    const state = client.snapshot.state.projects.alpha!;
    state.mail![alpha[1]!]!.status = "resolved";
    state.mail![alpha[3]!]!.status = "resolved";
    state.mail![alpha[2]!]!.tags = ["ui"];
    settleMail(state);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const open = cardIds();
    expect(open).toHaveLength(4);

    const filters = screen.getByRole("group", { name: "Filter" });
    await user.click(within(filters).getByRole("button", { name: "All" }));
    expect(cardIds()).toHaveLength(6);
    expect(cardIds()).not.toEqual(open);
    await user.click(within(filters).getByRole("button", { name: "Resolved" }));
    expect(cardIds()).toHaveLength(2);
    await user.click(within(filters).getByRole("button", { name: "Open" }));
    expect(cardIds()).toEqual(open);
    const channels = screen.getByRole("group", { name: "Channels" });
    await user.click(within(channels).getByRole("button", { name: "# beta" }));
    expect(cardIds()).toEqual([...beta].reverse());
    await user.click(within(channels).getByRole("button", { name: "All" }));
    expect(cardIds()).toEqual(open);

    expect(flips()).toHaveLength(0);
    for (const el of document.querySelectorAll(ITEM)) {
      expect(el).not.toHaveAttribute("data-flip-promoted");
      expect(el).not.toHaveAttribute("data-just-promoted");
    }
  });

  it("loading an older page below never slides a card", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    addThreads(client, "alpha", 25);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    expect(cardIds()).toHaveLength(ALL_THREADS_PAGE);
    await user.click(screen.getByRole("button", { name: /^Show 10 more/ }));
    expect(cardIds()).toHaveLength(2 * ALL_THREADS_PAGE);
    await user.click(screen.getByRole("button", { name: /^Show 5 more/ }));
    expect(cardIds()).toHaveLength(25);
    expect(flips()).toHaveLength(0);
  });

  it("with motion off the answered card just lands on top, marked, with no run", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 3);
    const second = ids[1]!;
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} motion={false} />);
    const card = within(item(second));
    await user.click(card.getByRole("textbox", { name: "Reply…" }));
    await user.type(card.getByRole("textbox", { name: "Reply…" }), "On it");
    await user.click(card.getByRole("button", { name: /^Reply/ }));
    await waitFor(() => expect(cardIds()[0]).toBe(second));
    expect(runs).toHaveLength(0);
    expect(item(second)).not.toHaveAttribute("data-flip-promoted");
    expect(item(second)).toHaveAttribute("data-just-promoted", "true");
  });
});

describe("a project's channel reorders with motion", () => {
  it("glides the row answered in the thread pane to the top and marks it", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 4);
    const [fourth, third, second, first] = ids as [string, string, string, string];
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    expect(rowIds()).toEqual([first, second, third, fourth]);
    expect(item(first).closest(".chan-stream")).not.toBeNull();

    await user.click(within(item(third)).getByRole("button", { name: "Reply in thread" }));
    const pane = screen.getByRole("complementary", { name: "Thread" });
    expect(flips()).toHaveLength(0);
    await user.type(within(pane).getByRole("textbox", { name: "Reply in thread…" }), "Looking");
    await user.click(within(pane).getByRole("button", { name: /^Reply/ }));

    await waitFor(() => expect(rowIds()).toEqual([third, first, second, fourth]));
    expect(flips()).toHaveLength(3);
    expect(flipOf(third)!.from).toBe(200);
    expect(flipOf(first)!.from).toBe(-100);
    expect(flipOf(second)!.from).toBe(-100);
    expect(flipOf(fourth)).toBeUndefined();
    expect(item(third)).toHaveAttribute("data-flip-promoted", "true");
    expect(item(third)).toHaveAttribute("data-just-promoted", "true");
    for (const id of [first, second, fourth]) {
      expect(item(id)).not.toHaveAttribute("data-flip-promoted");
      expect(item(id)).not.toHaveAttribute("data-just-promoted");
    }
  });

  it("another filter is another list: no row slides", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 4);
    const state = client.snapshot.state.projects.alpha!;
    state.mail![ids[1]!]!.status = "resolved";
    settleMail(state);
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    expect(rowIds()).toHaveLength(4);
    const filters = screen.getByRole("group", { name: "Filter" });
    await user.click(within(filters).getByRole("button", { name: "Open" }));
    expect(rowIds()).toHaveLength(3);
    await user.click(within(filters).getByRole("button", { name: "All" }));
    expect(rowIds()).toHaveLength(4);
    expect(flips()).toHaveLength(0);
  });
});

describe("reorder styles", () => {
  const SRC = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const css = () => readFile(path.join(SRC, "styles/mailbox.css"), "utf8");

  it("lifts the thread moving up over the ones it passes, under the sticky day divider", async () => {
    const sheet = await css();
    const lifted = sheet.match(/\nli\[data-thread\]\[data-flip-promoted="true"\]\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(lifted).toMatch(/position:\s*relative/);
    expect(lifted).toMatch(/z-index:\s*2/);
    const divider = sheet.match(/\n\.chan-divider\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(divider).toMatch(/z-index:\s*3/);
    expect(sheet).toMatch(/\.chan-msgs > li\[data-flip-promoted="true"\]\s*\{\s*background:\s*var\(--win\);/);
  });

  it("marks the arrival in the theme's own gray, opacity only, still when motion is off", async () => {
    const sheet = await css();
    const rules = [...sheet.matchAll(/([^{}]*\[data-just-promoted="true"\][^{}]*)\{([^}]*)\}/g)];
    expect(rules.length).toBeGreaterThan(0);
    const bodies = rules.map((rule) => rule[2] ?? "").join("\n");
    expect(bodies).toContain("color-mix(in srgb, var(--fg) 6%, transparent)");
    expect(bodies).not.toMatch(/--(amber|purple|green|red|blue|accent)/);
    expect(bodies).not.toMatch(/#[0-9a-f]{3,8}\b|rgba?\(/i);
    expect(bodies).not.toMatch(/transition/);
    expect(bodies).toMatch(/pointer-events:\s*none/);
    expect(bodies).toContain(`animation: mb-arrival ${FLIP_ARRIVAL_MS}ms`);
    const frames = sheet.match(/@keyframes mb-arrival\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
    const animated = [...frames.matchAll(/([a-z-]+)\s*:/g)].map((match) => match[1]);
    expect(animated.length).toBeGreaterThan(0);
    expect(new Set(animated)).toEqual(new Set(["opacity"]));
    expect(sheet).toMatch(/\[data-motion="off"\] li\[data-thread\]\[data-just-promoted="true"\]::after\s*\{\s*animation:\s*none;/);
    expect(sheet).toMatch(
      /@media \(prefers-reduced-motion: reduce\)\s*\{\s*li\[data-thread\]\[data-just-promoted="true"\]::after\s*\{\s*animation:\s*none;/,
    );
  });
});
