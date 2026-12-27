import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { useRef, useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import { settle as settleMail } from "../dev/fixtureMail";
import { MESSAGES } from "../i18n/messages";
import {
  FLIP_ARRIVAL_MS,
  FLIP_DURATION_MS,
  FLIP_LEAVE_KEYFRAMES,
  FLIP_LEAVE_MS,
  MOTION_EASING,
  MotionProvider,
  useFlipList,
  type CompositorKeyframe,
} from "../motion";
import type { InboxSelection } from "../state/ui";
import { MailboxView, MOVE_NOTICE_MS } from "../views/MailboxView";
import { FakeClient, makeSnapshot } from "./fixtures";

class FakeAnimation {
  onfinish: (() => void) | null = null;
  oncancel: (() => void) | null = null;
  cancelled = false;
  finished = false;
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
  get leaves(): boolean {
    return this.keyframes.some((frame) => frame.opacity !== undefined);
  }
  get from(): number {
    return Number(/translate3d\(0, (-?[\d.]+)px, 0\)/.exec(this.keyframes[0]?.transform ?? "")?.[1] ?? 0);
  }
}

const ITEM = "li[data-thread]";
const CONTAINER = '[data-testid="feed"], .all-feed, .chan-stream';
const ROW = 100;
const TOP = 40;

let runs: FakeAnimation[] = [];

function flips(): FakeAnimation[] {
  return runs.filter((run) => run.target.matches(ITEM) && !run.leaves);
}

function departures(): FakeAnimation[] {
  return runs.filter((run) => run.target.matches(ITEM) && run.leaves);
}

function runOf(id: string, among: FakeAnimation[]): FakeAnimation | undefined {
  return among.find((run) => run.target.getAttribute("data-thread") === id);
}

function item(id: string): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>(ITEM)].find((el) => el.dataset.thread === id);
  if (!found) throw new Error(`no item ${id}`);
  return found;
}

function shown(id: string): boolean {
  return [...document.querySelectorAll<HTMLElement>(ITEM)].some((el) => el.dataset.thread === id);
}

function domRect(top: number, height: number): DOMRect {
  return { x: 0, y: top, top, left: 0, right: 800, bottom: top + height, width: 800, height, toJSON: () => ({}) } as DOMRect;
}

beforeEach(() => {
  runs = [];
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
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (this.matches(CONTAINER)) return domRect(TOP, 400);
    if (!this.matches(ITEM)) return domRect(0, 0);
    const index = [...document.querySelectorAll(ITEM)].indexOf(this);
    const run = runs.find((candidate) => candidate.target === this && candidate.inFlight);
    return domRect(TOP + index * ROW + (run ? run.from : 0), ROW);
  });
});

afterEach(() => {
  delete (Element.prototype as Partial<Element>).animate;
  delete (Element.prototype as Partial<Element>).scrollIntoView;
  vi.useRealTimers();
  vi.restoreAllMocks();
});

async function settle(): Promise<void> {
  await act(async () => {
    for (let turn = 0; turn < 6; turn += 1) await Promise.resolve();
  });
}

async function finishDeparture(): Promise<void> {
  const live = departures().filter((run) => run.inFlight);
  expect(live).toHaveLength(1);
  act(() => live[0]!.finish());
  await settle();
}

interface ListProps {
  ids: string[];
  scope?: string;
  leaving?: string | null;
  landed?: string | null;
  onLeft?: (id: string) => void;
}

function List({ ids, scope = "list", leaving = null, landed = null, onLeft }: ListProps) {
  const feed = useRef<HTMLDivElement | null>(null);
  useFlipList(feed, ids, scope, { leavingId: leaving, landedId: landed, ...(onLeft ? { onLeft } : {}) });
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

function mountList(props: ListProps, motion = true) {
  let current = { props, motion };
  const tree = () => (
    <MotionProvider enabled={current.motion}>
      <List {...current.props} />
    </MotionProvider>
  );
  const view = render(tree());
  return {
    ...view,
    update: (next: Partial<ListProps>, nextMotion = current.motion) => {
      current = { props: { ...current.props, ...next }, motion: nextMotion };
      view.rerender(tree());
    },
  };
}

describe("useFlipList: a departure, then the gap closes", () => {
  it("fades the leaving item in place without moving it, and reports when it left", async () => {
    const onLeft = vi.fn();
    const list = mountList({ ids: ["a", "b", "c", "d"], onLeft });
    list.update({ leaving: "b" });

    expect(departures()).toHaveLength(1);
    const run = departures()[0]!;
    expect(run.target).toBe(item("b"));
    expect(run.keyframes).toEqual([
      { opacity: 1 },
      { opacity: 0 },
    ]);
    expect(run.keyframes).toEqual(FLIP_LEAVE_KEYFRAMES);
    expect([...new Set(run.keyframes.flatMap((frame) => Object.keys(frame)))].sort()).toEqual(["opacity"]);
    expect(run.options).toMatchObject({ duration: FLIP_LEAVE_MS, easing: MOTION_EASING.inOut, fill: "both" });
    expect(FLIP_LEAVE_MS).toBe(220);
    expect(item("b")).toHaveAttribute("data-flip-leaving", "true");
    for (const id of ["a", "c", "d"]) expect(item(id)).not.toHaveAttribute("data-flip-leaving");
    expect(flips()).toHaveLength(0);
    expect(onLeft).not.toHaveBeenCalled();

    act(() => run.finish());
    await settle();
    expect(onLeft).toHaveBeenCalledTimes(1);
    expect(onLeft).toHaveBeenCalledWith("b");
  });

  it("glides the items below up into the gap once the departed item is dropped, and no others", async () => {
    const list = mountList({ ids: ["a", "b", "c", "d"] });
    list.update({ leaving: "b" });
    act(() => departures()[0]!.finish());
    await settle();

    list.update({ ids: ["a", "c", "d"], leaving: null });
    expect(flips()).toHaveLength(2);
    for (const id of ["c", "d"]) {
      const glide = runOf(id, flips())!;
      expect(glide.keyframes).toEqual([{ transform: "translate3d(0, 100px, 0)" }, { transform: "translate3d(0, 0, 0)" }]);
      expect(glide.options).toMatchObject({ duration: FLIP_DURATION_MS, easing: MOTION_EASING.inOut, fill: "backwards" });
    }
    expect(runOf("a", flips())).toBeUndefined();
    for (const el of document.querySelectorAll(ITEM)) {
      expect(el).not.toHaveAttribute("data-flip-promoted");
      expect(el).not.toHaveAttribute("data-just-promoted");
      expect(el).not.toHaveAttribute("data-flip-leaving");
    }

    act(() => flips().forEach((run) => run.finish()));
    await settle();
    list.update({ ids: ["a", "d"] });
    expect(flips()).toHaveLength(2);
  });

  it("moves nothing for a removal that was not a departure", () => {
    const list = mountList({ ids: ["a", "b", "c", "d"] });
    list.update({ ids: ["a", "c", "d"] });
    expect(runs).toHaveLength(0);
  });

  it("with motion off reports at once and runs nothing", () => {
    const onLeft = vi.fn();
    const list = mountList({ ids: ["a", "b", "c"], onLeft }, false);
    list.update({ leaving: "b" });
    expect(onLeft).toHaveBeenCalledTimes(1);
    expect(onLeft).toHaveBeenCalledWith("b");
    expect(runs).toHaveLength(0);
    expect(item("b")).not.toHaveAttribute("data-flip-leaving");
    list.update({ ids: ["a", "c"], leaving: null });
    expect(runs).toHaveLength(0);
  });

  it("reports at once for an item that is not mounted, and where the Web Animations API is missing", () => {
    const onLeft = vi.fn();
    const list = mountList({ ids: ["a", "b"], onLeft });
    list.update({ leaving: "zz" });
    expect(onLeft).toHaveBeenLastCalledWith("zz");
    delete (Element.prototype as Partial<Element>).animate;
    list.update({ leaving: "a" });
    expect(onLeft).toHaveBeenLastCalledWith("a");
    expect(onLeft).toHaveBeenCalledTimes(2);
    expect(item("a")).not.toHaveAttribute("data-flip-leaving");
  });

  it("lets go when motion turns off mid-flight, and reports", async () => {
    const onLeft = vi.fn();
    const list = mountList({ ids: ["a", "b", "c"], onLeft });
    list.update({ leaving: "b" });
    const run = departures()[0]!;
    list.update({}, false);
    await settle();
    expect(run.cancelled).toBe(true);
    expect(item("b")).not.toHaveAttribute("data-flip-leaving");
    expect(item("b").style.willChange).toBe("");
    expect(onLeft).toHaveBeenCalledTimes(1);
  });

  it("another list drops the departure: no glide across a scope change", async () => {
    const onLeft = vi.fn();
    const list = mountList({ ids: ["a", "b", "c"], scope: "alpha|resolved|", onLeft });
    list.update({ leaving: "b" });
    const run = departures()[0]!;
    list.update({ ids: ["a", "c"], scope: "alpha|open|", leaving: null });
    await settle();
    expect(run.cancelled).toBe(true);
    expect(flips()).toHaveLength(0);
    expect(onLeft).not.toHaveBeenCalled();
  });

  it("never waits on a run that does not report back", () => {
    vi.useFakeTimers();
    const onLeft = vi.fn();
    const list = mountList({ ids: ["a", "b", "c"], onLeft });
    list.update({ leaving: "b" });
    act(() => {
      vi.advanceTimersByTime(FLIP_LEAVE_MS * 2 - 1);
    });
    expect(onLeft).not.toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(onLeft).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("leaves no run, mark or timer behind on unmount", () => {
    vi.useFakeTimers();
    const onLeft = vi.fn();
    const list = mountList({ ids: ["a", "b", "c"], onLeft });
    list.update({ leaving: "b" });
    const leaving = item("b");
    const run = departures()[0]!;
    expect(vi.getTimerCount()).toBe(1);

    list.unmount();
    expect(run.cancelled).toBe(true);
    expect(leaving).not.toHaveAttribute("data-flip-leaving");
    expect(leaving.style.willChange).toBe("");
    expect(vi.getTimerCount()).toBe(0);
    expect(onLeft).not.toHaveBeenCalled();
  });
});

describe("useFlipList: a landing", () => {
  it("marks the thread followed into another list and brings it into view, with no glide", () => {
    vi.useFakeTimers();
    const list = mountList({ ids: ["a", "b", "c"], scope: "alpha|resolved|" });
    const scroll = vi.mocked(Element.prototype.scrollIntoView);
    list.update({ ids: ["x", "b", "y"], scope: "alpha|open|", landed: "b" });

    expect(runs).toHaveLength(0);
    expect(item("b")).toHaveAttribute("data-just-promoted", "true");
    for (const id of ["x", "y"]) expect(item(id)).not.toHaveAttribute("data-just-promoted");
    expect(scroll).toHaveBeenCalledTimes(1);
    expect(scroll.mock.instances[0]).toBe(item("b"));
    expect(scroll).toHaveBeenCalledWith({ block: "nearest", behavior: "instant" });

    list.update({ ids: ["x", "b", "y", "z"] });
    expect(scroll).toHaveBeenCalledTimes(1);
    act(() => {
      vi.advanceTimersByTime(FLIP_ARRIVAL_MS - 1);
    });
    expect(item("b")).toHaveAttribute("data-just-promoted", "true");
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(item("b")).not.toHaveAttribute("data-just-promoted");
    expect(vi.getTimerCount()).toBe(0);
  });

  it("waits for the item to mount, works with motion off, and clears with the view", () => {
    vi.useFakeTimers();
    const list = mountList({ ids: ["a"], landed: "b" }, false);
    expect(document.querySelector("[data-just-promoted]")).toBeNull();
    list.update({ ids: ["a", "b"] });
    const landed = item("b");
    expect(landed).toHaveAttribute("data-just-promoted", "true");
    expect(runs).toHaveLength(0);
    list.unmount();
    expect(landed).not.toHaveAttribute("data-just-promoted");
    expect(vi.getTimerCount()).toBe(0);
  });
});

const DAY = Date.parse("2026-02-10T08:00:00.000Z");

function addThreads(client: FakeClient, project: string, n: number, status: "open" | "resolved" = "open"): string[] {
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
    thread.status = status;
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

function pill(name: string): HTMLElement {
  return within(screen.getByRole("group", { name: "Filter" })).getByRole("button", { name });
}

function arrivedPills(): string[] {
  return [...document.querySelectorAll('.mb-filter[data-filter-arrived="true"]')].map((el) => el.textContent ?? "");
}

function notice(): HTMLElement | null {
  return document.querySelector<HTMLElement>(".mb-moved");
}

function expectNoCue(): void {
  expect(notice()).toBeNull();
  expect(arrivedPills()).toEqual([]);
  expect(document.querySelector("[data-flip-leaving]")).toBeNull();
  expect(departures().filter((run) => run.inFlight)).toHaveLength(0);
}

async function replyInCard(user: ReturnType<typeof userEvent.setup>, id: string, placeholder: string): Promise<void> {
  const card = within(item(id));
  await user.click(card.getByRole("textbox", { name: placeholder }));
  await user.type(card.getByRole("textbox", { name: placeholder }), "One more thing");
  await user.click(card.getByRole("button", { name: /^Reply/ }));
}

describe("All Threads: a reply reopens a card read under Resolved", () => {
  it("lets the card depart in place, closes the gap, marks Open, and takes the reader there in one click", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b, c, d] = addThreads(client, "alpha", 4, "resolved") as [string, string, string, string];
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(pill("Resolved"));
    expect(cardIds()).toEqual([d, c, b, a]);
    expectNoCue();

    await replyInCard(user, c, "Reply to reopen…");
    await waitFor(() => expect(item(c)).toHaveAttribute("data-flip-leaving", "true"));
    expect(client.snapshot.state.projects.alpha!.mail![c]!.status).toBe("open");
    expect(cardIds()).toEqual([d, c, b, a]);
    expect(within(item(c)).getByRole("button", { name: "Reopen" })).toBeInTheDocument();
    expect(departures()).toHaveLength(1);
    expect(departures()[0]!.target).toBe(item(c));
    expect(departures()[0]!.keyframes).toEqual(FLIP_LEAVE_KEYFRAMES);
    expect(flips()).toHaveLength(0);
    expect(arrivedPills()).toEqual(["Open"]);
    expect(pill("Open")).toHaveAttribute("aria-pressed", "false");
    expect(pill("Resolved")).toHaveAttribute("aria-pressed", "true");
    const strip = notice()!;
    expect(strip).toHaveAttribute("role", "status");
    expect(strip).toHaveAttribute("aria-live", "polite");
    expect(strip).toHaveTextContent("Reopened and moved to Open");
    expect(strip.closest(".all-feed")).not.toBeNull();
    expect(strip.nextElementSibling).toHaveClass("all-cards");
    expect(within(strip).getByRole("button", { name: "Show in Open" })).toBeInTheDocument();
    expect(within(strip).getByRole("button", { name: "Dismiss" })).toBeInTheDocument();

    await finishDeparture();
    expect(cardIds()).toEqual([d, b, a]);
    expect(flips()).toHaveLength(2);
    for (const id of [b, a]) {
      expect(runOf(id, flips())!.keyframes).toEqual([
        { transform: "translate3d(0, 100px, 0)" },
        { transform: "translate3d(0, 0, 0)" },
      ]);
    }
    expect(runOf(d, flips())).toBeUndefined();
    expect(document.querySelector("[data-flip-leaving]")).toBeNull();
    expect(notice()).not.toBeNull();

    act(() => flips().forEach((run) => run.finish()));
    await settle();
    const before = runs.filter((run) => run.target.matches(ITEM)).length;
    await user.click(within(notice()!).getByRole("button", { name: "Show in Open" }));
    expect(pill("Open")).toHaveAttribute("aria-pressed", "true");
    expect(cardIds()).toEqual([c]);
    expect(item(c)).toHaveAttribute("data-just-promoted", "true");
    expect(Element.prototype.scrollIntoView).toHaveBeenCalledWith({ block: "nearest", behavior: "instant" });
    expect(runs.filter((run) => run.target.matches(ITEM))).toHaveLength(before);
    expect(item(c)).not.toHaveAttribute("data-flip-promoted");
    expect(notice()).toBeNull();
    expect(arrivedPills()).toEqual([]);
    await waitFor(() => expect(item(c)).not.toHaveAttribute("data-just-promoted"), { timeout: 3000 });
  });

  it("the Reopen button does the same", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b, c] = addThreads(client, "alpha", 3, "resolved") as [string, string, string];
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(pill("Resolved"));
    await user.click(within(item(b)).getByRole("button", { name: "Reopen" }));
    await waitFor(() => expect(item(b)).toHaveAttribute("data-flip-leaving", "true"));
    expect(cardIds()).toEqual([c, b, a]);
    expect(arrivedPills()).toEqual(["Open"]);
    expect(notice()).toHaveTextContent("Reopened and moved to Open");
    await finishDeparture();
    expect(cardIds()).toEqual([c, a]);
    expect(runOf(a, flips())!.from).toBe(ROW);
    expect(runOf(c, flips())).toBeUndefined();
  });

  it("the last card of the filter departs too, and the empty list still says where it went", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [only] = addThreads(client, "alpha", 1, "resolved") as [string];
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(pill("Resolved"));
    await user.click(within(item(only)).getByRole("button", { name: "Reopen" }));
    await waitFor(() => expect(item(only)).toHaveAttribute("data-flip-leaving", "true"));
    expect(screen.queryByText("No threads")).toBeNull();
    await finishDeparture();
    expect(cardIds()).toEqual([]);
    expect(screen.getByText("No threads")).toBeInTheDocument();
    expect(notice()).toHaveTextContent("Reopened and moved to Open");
    expect(notice()!.nextElementSibling).toHaveClass("all-empty");
  });
});

describe("All Threads: Resolve takes a card out of Open or Waiting", () => {
  it("keeps the old row when a snapshot arrives before the status command returns", async () => {
    const client = new FakeClient(makeSnapshot());
    const [a, b] = addThreads(client, "alpha", 2) as [string, string];
    let release!: () => void;
    const pending = new Promise<void>((resolve) => { release = resolve; });
    const send = client.mailSetStatus.bind(client);
    vi.spyOn(client, "mailSetStatus").mockImplementation(async (request) => {
      const result = await send(request);
      await pending;
      return result;
    });
    const page = () => <Harness client={client} initial={{ kind: "inbox" }} embedded={false} />;
    const view = render(page());
    fireEvent.click(within(item(b)).getByRole("button", { name: "Resolve" }));
    await settle();
    view.rerender(page());
    expect(item(b)).toHaveAttribute("data-flip-leaving", "true");
    await finishDeparture();
    expect(cardIds()).toEqual([a]);
    expect(runOf(a, flips())!.from).toBe(ROW);
    release();
    await settle();
    expect(departures()).toHaveLength(1);
  });

  it("marks a confirmed reply even if the thread was already first", async () => {
    const client = new FakeClient(makeSnapshot());
    const [a] = addThreads(client, "alpha", 1) as [string];
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await replyInCard(userEvent.setup(), a, "Reply…");
    expect(item(a)).toHaveAttribute("data-just-promoted", "true");
    expect(flips()).toHaveLength(0);
  });

  it.each(["Open", "Waiting"])("from %s: departure, the Resolved pill, and the way there", async (filter) => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b, c, d] = addThreads(client, "alpha", 4) as [string, string, string, string];
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(pill(filter));
    expect(cardIds()).toEqual([d, c, b, a]);

    await user.click(within(item(b)).getByRole("button", { name: "Resolve" }));
    await waitFor(() => expect(item(b)).toHaveAttribute("data-flip-leaving", "true"));
    expect(cardIds()).toEqual([d, c, b, a]);
    expect(departures()).toHaveLength(1);
    expect(arrivedPills()).toEqual(["Resolved"]);
    const strip = notice()!;
    expect(strip).toHaveTextContent("Moved to Resolved");
    expect(strip).not.toHaveTextContent("Reopened");

    await finishDeparture();
    expect(cardIds()).toEqual([d, c, a]);
    expect(flips()).toHaveLength(1);
    expect(runOf(a, flips())!.from).toBe(ROW);

    await user.click(within(strip).getByRole("button", { name: "Show in Resolved" }));
    expect(pill("Resolved")).toHaveAttribute("aria-pressed", "true");
    expect(cardIds()).toEqual([b]);
    expect(item(b)).toHaveAttribute("data-just-promoted", "true");
    expect(flips()).toHaveLength(1);
    expect(notice()).toBeNull();
    expect(arrivedPills()).toEqual([]);
  });

  it("under All nothing leaves, so nothing is said", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [, b] = addThreads(client, "alpha", 3) as [string, string, string];
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(pill("All"));
    await user.click(within(item(b)).getByRole("button", { name: "Resolve" }));
    await waitFor(() => expect(within(item(b)).getByRole("button", { name: "Reopen" })).toBeInTheDocument());
    expectNoCue();
  });
});

describe("All Threads: with motion off", () => {
  it("the card is gone at once, and the pill and the notice still say where, with the jump working", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b, c] = addThreads(client, "alpha", 3, "resolved") as [string, string, string];
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} motion={false} />);
    await user.click(pill("Resolved"));
    await replyInCard(user, b, "Reply to reopen…");

    await waitFor(() => expect(notice()).not.toBeNull());
    expect(cardIds()).toEqual([c, a]);
    expect(runs.filter((run) => run.target.matches(ITEM))).toHaveLength(0);
    expect(document.querySelector("[data-flip-leaving]")).toBeNull();
    expect(arrivedPills()).toEqual(["Open"]);
    expect(notice()).toHaveTextContent("Reopened and moved to Open");

    await user.click(within(notice()!).getByRole("button", { name: "Show in Open" }));
    expect(pill("Open")).toHaveAttribute("aria-pressed", "true");
    expect(cardIds()).toEqual([b]);
    expect(item(b)).toHaveAttribute("data-just-promoted", "true");
    expect(notice()).toBeNull();
    expect(runs.filter((run) => run.target.matches(ITEM))).toHaveLength(0);
  });

  it("turning motion off mid-departure drops the card at once and keeps the notice", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b] = addThreads(client, "alpha", 2, "resolved") as [string, string];
    const view = render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(pill("Resolved"));
    await user.click(within(item(a)).getByRole("button", { name: "Reopen" }));
    await waitFor(() => expect(item(a)).toHaveAttribute("data-flip-leaving", "true"));
    view.rerender(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} motion={false} />);
    await settle();
    expect(cardIds()).toEqual([b]);
    expect(departures()[0]!.cancelled).toBe(true);
    expect(flips()).toHaveLength(0);
    expect(notice()).toHaveTextContent("Reopened and moved to Open");
  });
});

describe("All Threads: only the human's own move is announced", () => {
  it("an agent resolving or reopening a thread in the background shows no departure, pill or notice", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b, c] = addThreads(client, "alpha", 3) as [string, string, string];
    const view = render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const state = client.snapshot.state.projects.alpha!;

    state.mail![b]!.status = "resolved";
    settleMail(state);
    view.rerender(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    expect(cardIds()).toEqual([c, a]);
    expectNoCue();
    expect(runs.filter((run) => run.target.matches(ITEM))).toHaveLength(0);

    await user.click(pill("Resolved"));
    expect(cardIds()).toEqual([b]);
    state.mail![b]!.status = "open";
    settleMail(state);
    view.rerender(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    expect(cardIds()).toEqual([]);
    expectNoCue();
    expect(runs.filter((run) => run.target.matches(ITEM))).toHaveLength(0);
  });

  it("a thread the human acted on a while ago is not theirs any more", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b] = addThreads(client, "alpha", 2) as [string, string];
    const view = render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await replyInCard(user, a, "Reply…");
    await waitFor(() => expect(cardIds()).toEqual([a, b]));
    expectNoCue();
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 1100));
    });
    const state = client.snapshot.state.projects.alpha!;
    state.mail![a]!.status = "resolved";
    settleMail(state);
    view.rerender(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    expect(cardIds()).toEqual([b]);
    expectNoCue();
  });

  it("switching the filter, the channel or the tag shows none, and drops the cue of the list left behind", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const alpha = addThreads(client, "alpha", 3);
    addThreads(client, "beta", 2);
    const state = client.snapshot.state.projects.alpha!;
    state.mail![alpha[0]!]!.status = "resolved";
    settleMail(state);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    for (const name of ["All", "Resolved", "Waiting", "Open"]) {
      await user.click(pill(name));
      expectNoCue();
    }
    const channels = screen.getByRole("group", { name: "Channels" });
    await user.click(within(channels).getByRole("button", { name: "# beta" }));
    expectNoCue();
    await user.click(within(channels).getByRole("button", { name: "All" }));
    expectNoCue();

    await user.click(within(item(alpha[1]!)).getByRole("button", { name: "Resolve" }));
    await waitFor(() => expect(notice()).not.toBeNull());
    const leaving = departures()[0]!;
    expect(leaving.inFlight).toBe(true);
    await user.click(pill("All"));
    expect(notice()).toBeNull();
    expect(arrivedPills()).toEqual([]);
    expect(document.querySelector("[data-flip-leaving]")).toBeNull();
    expect(leaving.cancelled).toBe(true);
    expect(flips()).toHaveLength(0);
    await user.click(pill("Open"));
    expect(shown(alpha[1]!)).toBe(false);
    expectNoCue();
    await user.click(within(channels).getByRole("button", { name: "# beta" }));
    expectNoCue();
  });
});

describe("All Threads: the notice and the pill mark go on their own", () => {
  async function resolveHeld(client: FakeClient, motion = true): Promise<{ ids: string[]; view: ReturnType<typeof render> }> {
    const ids = addThreads(client, "alpha", 3);
    vi.useFakeTimers();
    const view = render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} motion={motion} />);
    fireEvent.click(within(item(ids[1]!)).getByRole("button", { name: "Resolve" }));
    await settle();
    expect(notice()).toHaveTextContent("Moved to Resolved");
    return { ids, view };
  }

  it("the pill mark lasts as long as the arrival cue, the notice six seconds", async () => {
    const client = new FakeClient(makeSnapshot());
    const { ids } = await resolveHeld(client);
    await finishDeparture();
    expect(shown(ids[1]!)).toBe(false);
    expect(arrivedPills()).toEqual(["Resolved"]);

    act(() => {
      vi.advanceTimersByTime(FLIP_ARRIVAL_MS - 1);
    });
    expect(arrivedPills()).toEqual(["Resolved"]);
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(arrivedPills()).toEqual([]);
    expect(notice()).not.toBeNull();

    act(() => {
      vi.advanceTimersByTime(MOVE_NOTICE_MS - FLIP_ARRIVAL_MS - 1);
    });
    expect(notice()).not.toBeNull();
    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(notice()).toBeNull();
    expect(MOVE_NOTICE_MS).toBe(6000);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("Dismiss closes the notice at once and stops its timer", async () => {
    const client = new FakeClient(makeSnapshot());
    await resolveHeld(client, false);
    fireEvent.click(within(notice()!).getByRole("button", { name: "Dismiss" }));
    expect(notice()).toBeNull();
    expect(arrivedPills()).toEqual(["Resolved"]);
    act(() => {
      vi.advanceTimersByTime(FLIP_ARRIVAL_MS);
    });
    expect(arrivedPills()).toEqual([]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("unmounting mid-departure leaves no timer, run or attribute behind", async () => {
    const client = new FakeClient(makeSnapshot());
    const { ids, view } = await resolveHeld(client);
    const leaving = item(ids[1]!);
    const marked = pill("Resolved");
    const run = departures()[0]!;
    expect(leaving).toHaveAttribute("data-flip-leaving", "true");
    expect(run.inFlight).toBe(true);
    expect(vi.getTimerCount()).toBeGreaterThan(0);

    view.unmount();
    expect(vi.getTimerCount()).toBe(0);
    expect(run.cancelled).toBe(true);
    expect(leaving).not.toHaveAttribute("data-flip-leaving");
    expect(leaving.style.willChange).toBe("");
    expect(marked.isConnected).toBe(false);
    expect(document.querySelector("[data-filter-arrived], .mb-moved, [data-just-promoted]")).toBeNull();
  });

  it("the thread coming back into the list (resolved again elsewhere) takes the notice with it", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b] = addThreads(client, "alpha", 2, "resolved") as [string, string];
    const view = render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(pill("Resolved"));
    await user.click(within(item(a)).getByRole("button", { name: "Reopen" }));
    await waitFor(() => expect(notice()).not.toBeNull());
    const state = client.snapshot.state.projects.alpha!;
    state.mail![a]!.status = "resolved";
    settleMail(state);
    view.rerender(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await settle();
    expect(cardIds()).toEqual(expect.arrayContaining([a, b]));
    expect(item(a)).not.toHaveAttribute("data-flip-leaving");
    expect(departures()[0]!.cancelled).toBe(true);
    expect(notice()).toBeNull();
    expect(arrivedPills()).toEqual([]);
  });
});

describe("a project's channel: the thread pane stays, the row leaves", () => {
  it("a reply in the pane to a thread read under Resolved: row departs, Open catches it, the notice offers the way", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b, c, d] = addThreads(client, "alpha", 4, "resolved") as [string, string, string, string];
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    await user.click(pill("Resolved"));
    expect(rowIds()).toEqual([d, c, b, a]);

    await user.click(within(item(c)).getByRole("button", { name: "Reply in thread" }));
    const pane = screen.getByRole("complementary", { name: "Thread" });
    expectNoCue();
    await user.type(within(pane).getByRole("textbox", { name: "Reply to reopen…" }), "Still broken");
    await user.click(within(pane).getByRole("button", { name: /^Reply/ }));

    await waitFor(() => expect(item(c)).toHaveAttribute("data-flip-leaving", "true"));
    const open = screen.getByRole("complementary", { name: "Thread" });
    expect(open).toBe(pane);
    expect(open).toHaveAttribute("data-status", "open");
    expect(within(open).getByText("Still broken")).toBeInTheDocument();
    expect(within(open).getByRole("button", { name: "Resolve" })).toBeInTheDocument();
    expect(rowIds()).toEqual([d, c, b, a]);
    expect(item(c)).toHaveAttribute("data-status", "resolved");
    expect(item(c).closest(".chan-stream")).not.toBeNull();
    expect(departures()).toHaveLength(1);
    expect(departures()[0]!.target).toBe(item(c));
    expect(flips()).toHaveLength(0);
    expect(arrivedPills()).toEqual(["Open"]);
    const strip = notice()!;
    expect(strip).toHaveTextContent("Reopened and moved to Open");
    expect(strip.parentElement).toHaveClass("chan-stream");
    expect(strip).toBe(strip.parentElement!.firstElementChild);

    await finishDeparture();
    expect(rowIds()).toEqual([d, b, a]);
    expect(flips()).toHaveLength(2);
    expect(runOf(b, flips())!.from).toBe(ROW);
    expect(runOf(a, flips())!.from).toBe(ROW);
    expect(screen.getByRole("complementary", { name: "Thread" })).toBe(pane);

    await user.click(within(strip).getByRole("button", { name: "Show in Open" }));
    expect(pill("Open")).toHaveAttribute("aria-pressed", "true");
    expect(rowIds()).toEqual([c]);
    expect(item(c)).toHaveAttribute("data-just-promoted", "true");
    expect(item(c)).toHaveAttribute("data-current", "true");
    expect(flips()).toHaveLength(2);
    expect(notice()).toBeNull();
    expect(screen.getByRole("complementary", { name: "Thread" })).toBeInTheDocument();
  });

  it.each(["Open", "Waiting"])("Resolve in the pane under %s: the row departs to Resolved", async (filter) => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b, c] = addThreads(client, "alpha", 3) as [string, string, string];
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    await user.click(pill(filter));
    await user.click(within(item(b)).getByRole("button", { name: "Reply in thread" }));
    const pane = screen.getByRole("complementary", { name: "Thread" });
    await user.click(within(pane).getByRole("button", { name: "Resolve" }));

    await waitFor(() => expect(item(b)).toHaveAttribute("data-flip-leaving", "true"));
    expect(rowIds()).toEqual([c, b, a]);
    expect(screen.getByRole("complementary", { name: "Thread" })).toHaveAttribute("data-status", "resolved");
    expect(arrivedPills()).toEqual(["Resolved"]);
    expect(notice()).toHaveTextContent("Moved to Resolved");
    await finishDeparture();
    expect(rowIds()).toEqual([c, a]);
    expect(runOf(a, flips())!.from).toBe(ROW);

    await user.click(within(notice()!).getByRole("button", { name: "Show in Resolved" }));
    expect(pill("Resolved")).toHaveAttribute("aria-pressed", "true");
    expect(rowIds()).toEqual([b]);
    expect(item(b)).toHaveAttribute("data-just-promoted", "true");
  });

  it("the row's own Resolve tool leaves the same way", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b] = addThreads(client, "alpha", 2) as [string, string];
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    await user.click(pill("Open"));
    await user.click(within(item(a)).getByRole("button", { name: "Resolve" }));
    await waitFor(() => expect(item(a)).toHaveAttribute("data-flip-leaving", "true"));
    expect(rowIds()).toEqual([b, a]);
    expect(arrivedPills()).toEqual(["Resolved"]);
    expect(notice()).toHaveTextContent("Moved to Resolved");
  });

  it("a thread open in the pane but not in the filtered list has nowhere to leave from", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b] = addThreads(client, "alpha", 2) as [string, string];
    const state = client.snapshot.state.projects.alpha!;
    state.mail![a]!.status = "resolved";
    settleMail(state);
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    await user.click(within(item(b)).getByRole("button", { name: "Reply in thread" }));
    await user.click(pill("Resolved"));
    expect(rowIds()).toEqual([a]);
    const pane = screen.getByRole("complementary", { name: "Thread" });
    await user.click(within(pane).getByRole("button", { name: "Resolve" }));
    await waitFor(() => expect(rowIds()).toEqual([b, a]));
    expectNoCue();
  });

  it("an agent's change behind an open pane, and another filter, show nothing", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [a, b] = addThreads(client, "alpha", 2, "resolved") as [string, string];
    const view = render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    for (const name of ["Open", "Waiting", "Resolved"]) {
      await user.click(pill(name));
      expectNoCue();
    }
    const state = client.snapshot.state.projects.alpha!;
    state.mail![a]!.status = "open";
    settleMail(state);
    view.rerender(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    expect(rowIds()).toEqual([b]);
    expectNoCue();
    expect(runs.filter((run) => run.target.matches(ITEM))).toHaveLength(0);
  });
});

describe("move notice words", () => {
  it("says where the thread went in every language, with the same way there", () => {
    expect(MESSAGES.en["mb.moved_open"]).toBe("Reopened and moved to Open");
    expect(MESSAGES.en["mb.moved_show_open"]).toBe("Show in Open");
    expect(MESSAGES.en["mb.moved_resolved"]).toBe("Moved to Resolved");
    expect(MESSAGES.en["mb.moved_show_resolved"]).toBe("Show in Resolved");
    expect(MESSAGES["zh-Hans"]["mb.moved_open"]).toBe("已重新打开，移至进行中");
    expect(MESSAGES["zh-Hans"]["mb.moved_resolved"]).toBe("已解决，移至已解决");
    expect(MESSAGES["zh-Hant"]["mb.moved_open"]).toBe("已重新開啟，移至進行中");
    expect(MESSAGES["zh-Hant"]["mb.moved_resolved"]).toBe("已解決，移至已解決");
    for (const locale of ["zh-Hans", "zh-Hant"] as const) {
      expect(MESSAGES[locale]["mb.moved_show_open"]).toBe("前往查看");
      expect(MESSAGES[locale]["mb.moved_show_resolved"]).toBe("前往查看");
    }
  });
});

describe("filter exit styles", () => {
  const SRC = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
  const css = () => readFile(path.join(SRC, "styles/mailbox.css"), "utf8");
  const rulesFor = (sheet: string, needle: string): [string, string][] =>
    [...sheet.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^{}]*)\}/g)]
      .filter((rule) => (rule[1] ?? "").includes(needle))
      .map((rule) => [(rule[1] ?? "").trim(), rule[2] ?? ""]);

  it("styles the departure, the pill mark and the notice in the theme's own grays", async () => {
    const sheet = await css();
    const rules = [
      ...rulesFor(sheet, "data-flip-leaving"),
      ...rulesFor(sheet, "data-filter-arrived"),
      ...rulesFor(sheet, ".mb-moved"),
    ];
    expect(rules.length).toBeGreaterThanOrEqual(8);
    const bodies = rules.map(([, body]) => body).join("\n");
    expect(bodies).not.toMatch(/--(amber|purple|green|red|blue|accent|orange|yellow|pink|violet)/);
    expect(bodies).not.toMatch(/#[0-9a-f]{3,8}\b|rgba?\(|hsla?\(|oklch\(/i);
    expect(bodies).not.toMatch(/\b(amber|purple|orange|gold|violet|magenta)\b/);
    for (const color of bodies.match(/var\(--[a-z0-9-]+\)/g) ?? []) {
      expect(["var(--fg)", "var(--fg2)", "var(--win)", "var(--dur-control)", "var(--ease-out)"]).toContain(color);
    }
    expect(bodies).toContain("color-mix(in srgb, var(--fg)");
    expect(bodies).not.toMatch(/transition/);
  });

  it("the leaving item cannot be clicked, and its motion is the hook's alone", async () => {
    const sheet = await css();
    const rules = rulesFor(sheet, "data-flip-leaving");
    expect(rules).toHaveLength(1);
    expect(rules[0]![0]).toBe('li[data-thread][data-flip-leaving="true"]');
    expect(rules[0]![1]).toMatch(/pointer-events:\s*none/);
    expect(rules[0]![1]).not.toMatch(/animation|opacity|transform|display|height/);
  });

  it("marks the destination pill with the arrival's opacity curve, still when motion is off", async () => {
    const sheet = await css();
    const mark = sheet.match(/\n\.mb-filter\[data-filter-arrived="true"\]::after\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(mark).toContain("color-mix(in srgb, var(--fg) 6%, transparent)");
    expect(mark).toMatch(/box-shadow:\s*inset 0 0 0 1px color-mix\(in srgb, var\(--fg\) 20%, transparent\)/);
    expect(mark).toMatch(/pointer-events:\s*none/);
    expect(mark).toMatch(/border-radius:\s*inherit/);
    expect(mark).toContain(`animation: mb-arrival ${FLIP_ARRIVAL_MS}ms`);
    expect(sheet).toMatch(/\[data-motion="off"\] \.mb-filter\[data-filter-arrived="true"\]::after\s*\{\s*animation:\s*none;/);
    expect(sheet).toMatch(
      /@media \(prefers-reduced-motion: reduce\)\s*\{\s*\.mb-filter\[data-filter-arrived="true"\]::after\s*\{\s*animation:\s*none;/,
    );
  });

  it("floats the notice over the top of the list without taking room, above the day divider", async () => {
    const sheet = await css();
    const anchor = sheet.match(/\n\.mb-moved\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(anchor).toMatch(/position:\s*sticky/);
    expect(anchor).toMatch(/height:\s*0/);
    expect(anchor).toMatch(/z-index:\s*4/);
    expect(anchor).toMatch(/pointer-events:\s*none/);
    const strip = sheet.match(/\n\.mb-moved-strip\s*\{([^}]*)\}/)?.[1] ?? "";
    expect(strip).toMatch(/pointer-events:\s*auto/);
    expect(strip).toMatch(/background:\s*var\(--win\)/);
    expect(strip).toContain("animation: mb-moved-in var(--dur-control) var(--ease-out) both");
    const frames = sheet.match(/@keyframes mb-moved-in\s*\{([\s\S]*?)\n\}/)?.[1] ?? "";
    const animated = [...frames.matchAll(/([a-z-]+)\s*:/g)].map((match) => match[1]);
    expect(new Set(animated)).toEqual(new Set(["opacity", "transform"]));
  });
});
