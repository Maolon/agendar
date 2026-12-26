import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { ActivityItem, BlobRef, ReportState } from "../api/types";
import { ActivityFeed } from "../components/ActivityFeed";
import { BlobImage } from "../components/OptionImages";
import { PulseEvidenceList } from "../components/PulseEvidenceView";
import { ReportCards } from "../components/Reports";
import { settle } from "../dev/fixtureMail";
import {
  headWindow,
  limitToInclude,
  nextLimit,
  nextStep,
  remaining,
} from "../state/pagination";
import type { InboxSelection } from "../state/ui";
import { ALL_THREADS_PAGE, CHANNEL_THREADS_PAGE, MailboxView } from "../views/MailboxView";
import { EVALUATED_AT, FakeClient, makeSnapshot, sha } from "./fixtures";

class FakeObserver {
  static all = new Set<FakeObserver>();
  static inView = new Set<Element>();
  static collapsed = false;
  readonly targets = new Set<Element>();
  readonly root: Element | null;
  readonly rootMargin: string;
  readonly thresholds = [0];
  constructor(
    private readonly callback: IntersectionObserverCallback,
    options?: IntersectionObserverInit,
  ) {
    this.root = (options?.root as Element | null | undefined) ?? null;
    this.rootMargin = options?.rootMargin ?? "0px";
    FakeObserver.all.add(this);
  }
  observe(target: Element) {
    this.targets.add(target);
    if (FakeObserver.collapsed) this.report(target, true, rect(0));
    else this.report(target, FakeObserver.inView.has(target));
  }
  unobserve(target: Element) {
    this.targets.delete(target);
  }
  disconnect() {
    this.targets.clear();
    FakeObserver.all.delete(this);
  }
  takeRecords(): IntersectionObserverEntry[] {
    return [];
  }
  report(target: Element, isIntersecting: boolean, rootBounds?: DOMRectReadOnly | null) {
    const entry = { target, isIntersecting, intersectionRatio: isIntersecting ? 1 : 0, rootBounds } as IntersectionObserverEntry;
    this.callback([entry], this as unknown as IntersectionObserver);
  }
}

function rect(height: number): DOMRectReadOnly {
  return { x: 0, y: 0, top: 0, left: 0, right: 800, bottom: height, width: 800, height, toJSON: () => ({}) };
}

function scrollTo(target: Element, inView = true) {
  if (inView) FakeObserver.inView.add(target);
  else FakeObserver.inView.delete(target);
  act(() => {
    for (const observer of [...FakeObserver.all]) if (observer.targets.has(target)) observer.report(target, inView);
  });
}

function passBy(target: Element, rootBounds?: DOMRectReadOnly | null) {
  act(() => {
    for (const observer of [...FakeObserver.all]) if (observer.targets.has(target)) observer.report(target, true, rootBounds);
  });
}

function watched(target: Element): FakeObserver | undefined {
  return [...FakeObserver.all].find((observer) => observer.targets.has(target));
}

beforeEach(() => {
  FakeObserver.all.clear();
  FakeObserver.inView.clear();
  FakeObserver.collapsed = false;
  vi.stubGlobal("IntersectionObserver", FakeObserver);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const DAY = Date.parse("2026-02-10T08:00:00.000Z");

function addThreads(client: FakeClient, project: string, n: number, tags?: string[]): string[] {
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
    if (tags) thread.tags = tags;
    ids.push(result.thread_id);
  }
  settle(state);
  return ids;
}

function Harness({ client, initial, embedded }: { client: FakeClient; initial: InboxSelection; embedded: boolean }) {
  const [selection, setSelection] = useState<InboxSelection>(initial);
  const [, setTick] = useState(0);
  return (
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
  );
}

function cardIds(): string[] {
  return [...document.querySelectorAll<HTMLElement>(".tc")].map((card) => card.dataset.thread!);
}

function rowIds(): string[] {
  return [...document.querySelectorAll<HTMLElement>(".chan-msgs > li")].map((row) => row.dataset.thread!);
}

function sentinel(): HTMLElement {
  const node = document.querySelector<HTMLElement>(".mb-sentinel");
  if (!node) throw new Error("no sentinel");
  return node;
}

describe("pagination helpers", () => {
  it("grows by a page, never past the list, and windows from either end", () => {
    expect(nextLimit(10, 10, 25)).toBe(20);
    expect(nextLimit(20, 10, 25)).toBe(25);
    expect(nextLimit(30, 10, 25)).toBe(30);
    expect(remaining(25, 20)).toBe(5);
    expect(remaining(25, 30)).toBe(0);
    expect(nextStep(25, 10, 10)).toBe(10);
    expect(nextStep(25, 20, 10)).toBe(5);
    const items = [0, 1, 2, 3, 4];
    expect(headWindow(items, 2)).toEqual([0, 1]);
    expect(limitToInclude(3, 5, "head")).toBe(4);
    expect(limitToInclude(1, 5, "tail")).toBe(4);
    expect(limitToInclude(-1, 5, "tail")).toBe(0);
  });
});

describe("All Threads loads a page at a time", () => {
  it.each([false, true])("keeps one skeleton until visible rows are ready (embedded=%s)", async (embedded) => {
    const client = new FakeClient(makeSnapshot());
    addThreads(client, "alpha", 12);
    const height = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(500);
    const bounds = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const visible = this.matches(".chan-stream, .all-feed") || this.closest("li") === document.querySelector("li[data-thread]:nth-child(3)") && !!this.closest("li");
      return new DOMRect(0, visible ? 0 : 800, 400, 500);
    });
    try {
      render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded={embedded} />);
      const pane = document.querySelector(embedded ? ".chan-stream" : ".all-feed")!;
      const row = pane.querySelector("li:nth-child(3)")!;
      expect(pane).toHaveAttribute("inert");
      expect(document.querySelector(".thread-skeleton")).not.toBeNull();
      scrollTo(row);
      await waitFor(() => expect(pane).toHaveAttribute("aria-busy", "false"));
      expect(pane).not.toHaveAttribute("inert");
      expect(document.querySelector(".thread-skeleton")).toBeNull();
      expect(row.querySelector(".thread-preview")).toBeNull();
      expect(pane.querySelector(".thread-preview")).not.toBeNull();
    } finally {
      height.mockRestore();
      bounds.mockRestore();
    }
  });

  it("covers the composer again when switching to an empty project without replacing the scroller", async () => {
    const client = new FakeClient(makeSnapshot());
    const height = vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(500);
    try {
      render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
      const feed = document.querySelector(".all-feed")!;
      const skeleton = () => document.querySelector('.thread-skeleton [data-shape="composer"]');
      expect(skeleton()).not.toBeNull();
      await waitFor(() => expect(feed).toHaveAttribute("aria-busy", "false"));
      const channels = screen.getByRole("group", { name: "Channels" });
      act(() => within(channels).getByRole("button", { name: "# alpha" }).click());
      expect(document.querySelector(".all-feed")).toBe(feed);
      expect(feed.querySelector(".mc")).not.toBeNull();
      expect(feed.querySelector(".all-empty")).not.toBeNull();
      expect(feed).toHaveAttribute("inert");
      expect(skeleton()).not.toBeNull();
      await waitFor(() => expect(skeleton()).toBeNull());
      expect(feed).not.toHaveAttribute("inert");
    } finally {
      height.mockRestore();
    }
  });

  it("defers offscreen message trees, keeps loaded cards mounted and leaves the list row in place", async () => {
    const client = new FakeClient(makeSnapshot());
    addThreads(client, "alpha", 12);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const row = document.querySelectorAll<HTMLElement>(".all-cards > li")[6]!;
    expect(row.querySelector(".thread-preview")).not.toBeNull();
    expect(document.querySelectorAll(".tc-reply-stub")).toHaveLength(2);
    expect(watched(row)?.rootMargin).toBe("300px");
    scrollTo(row);
    expect(await within(row).findByText("Body 5")).toBeInTheDocument();
    scrollTo(row, false);
    expect(row.querySelector(".tc-reply-stub")).not.toBeNull();
    expect(document.querySelectorAll(".tc-reply-stub")).toHaveLength(3);
  });

  it("mounts 10 cards, adds 10 as the sentinel nears or on Show more, and starts over on a new filter, channel or tag", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 25, ["ui"]);
    const newest = [...ids].reverse();
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);

    expect(ALL_THREADS_PAGE).toBe(10);
    expect(cardIds()).toEqual(newest.slice(0, 10));
    expect(watched(sentinel())?.rootMargin).toBe("400px");

    passBy(sentinel());
    expect(cardIds()).toEqual(newest.slice(0, 20));
    await user.click(screen.getByRole("button", { name: "Show 5 more (5 remaining)" }));
    expect(cardIds()).toEqual(newest);
    expect(document.querySelector(".mb-more-row")).toBeNull();

    await user.click(within(screen.getByRole("group", { name: "Filter" })).getByRole("button", { name: "All" }));
    expect(cardIds()).toHaveLength(10);
    await user.click(screen.getByRole("button", { name: "Show 10 more (15 remaining)" }));
    expect(cardIds()).toHaveLength(20);

    const channels = screen.getByRole("group", { name: "Channels" });
    await user.click(within(channels).getByRole("button", { name: "# alpha" }));
    expect(cardIds()).toHaveLength(10);
    await user.click(screen.getByRole("button", { name: "Show 10 more (15 remaining)" }));
    expect(cardIds()).toHaveLength(20);

    const first = document.querySelector<HTMLElement>(".tc")!;
    await user.click(within(first).getByRole("button", { name: "ui" }));
    expect(cardIds()).toHaveLength(10);
  });

  it("mounts a deep-linked thread further down, and scrolls it into view", () => {
    const scrolled: Element[] = [];
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this);
    };
    try {
      const client = new FakeClient(makeSnapshot());
      const ids = addThreads(client, "alpha", 25);
      const newest = [...ids].reverse();
      const linked = newest[22]!;
      render(<Harness client={client} initial={{ kind: "inbox", threadId: linked }} embedded={false} />);
      expect(cardIds()).toEqual(newest.slice(0, 23));
      const card = document.querySelector<HTMLElement>(`.tc[data-thread="${linked}"]`)!;
      expect(card).toHaveAttribute("data-current", "true");
      expect(scrolled).toContain(card);
      expect(screen.getByRole("button", { name: "Show 2 more (2 remaining)" })).toBeInTheDocument();
    } finally {
      Element.prototype.scrollIntoView = original;
    }
  });
});

describe("a channel reads newest first and loads older threads below", () => {
  function measuredStream() {
    const stream = document.querySelector<HTMLElement>(".chan-stream")!;
    const position = { top: 0 };
    Object.defineProperty(stream, "scrollTop", {
      configurable: true,
      get: () => position.top,
      set: (value: number) => {
        position.top = value;
      },
    });
    Object.defineProperty(stream, "scrollHeight", {
      configurable: true,
      get: () => stream.querySelectorAll(".chan-msgs > li").length * 100,
    });
    return position;
  }

  function stream(): HTMLElement {
    return document.querySelector<HTMLElement>(".chan-stream")!;
  }

  it("mounts the newest 15 at the top and appends older pages below without moving the reader", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 60);
    const newest = [...ids].reverse();
    const view = render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);

    expect(CHANNEL_THREADS_PAGE).toBe(15);
    expect(rowIds()).toEqual(newest.slice(0, 15));
    expect(rowIds()[0]).toBe(ids[59]);
    expect(stream().lastElementChild).toHaveClass("mb-more-row");
    expect(stream().firstElementChild).not.toHaveClass("mb-more-row");
    expect(stream().lastElementChild).toContainElement(sentinel());
    expect(watched(sentinel())?.rootMargin).toBe("400px");

    const position = measuredStream();
    position.top = 400;
    await user.click(screen.getByRole("button", { name: "Show 15 more (45 remaining)" }));
    expect(rowIds()).toEqual(newest.slice(0, 30));
    expect(position.top).toBe(400);

    position.top = 1800;
    passBy(sentinel());
    expect(rowIds()).toEqual(newest.slice(0, 45));
    expect(position.top).toBe(1800);
    passBy(sentinel());
    expect(rowIds()).toEqual(newest);
    expect(document.querySelector(".mb-more-row")).toBeNull();

    const [added] = addThreads(client, "alpha", 1);
    client.snapshot.state.projects.alpha!.mail![added!]!.updated_at = new Date(DAY + 3_600_000).toISOString();
    view.rerender(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    expect(rowIds()[0]).toBe(added);
    expect(position.top).toBe(1800);
  });

  it("starts over at the newest 15, scrolled to the top, on another filter", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 60);
    const newest = [...ids].reverse();
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    const position = measuredStream();
    await user.click(screen.getByRole("button", { name: "Show 15 more (45 remaining)" }));
    expect(rowIds()).toHaveLength(30);
    position.top = 2200;

    await user.click(screen.getByRole("button", { name: "Open" }));
    expect(rowIds()).toEqual(newest.slice(0, 15));
    expect(position.top).toBe(0);
    expect(screen.getByRole("button", { name: "Show 15 more (45 remaining)" })).toBeInTheDocument();
  });

  it("mounts a deep-linked older thread with everything newer, and scrolls it into view", () => {
    const scrolled: Element[] = [];
    const original = Element.prototype.scrollIntoView;
    Element.prototype.scrollIntoView = function (this: Element) {
      scrolled.push(this);
    };
    try {
      const client = new FakeClient(makeSnapshot());
      const ids = addThreads(client, "alpha", 60);
      const newest = [...ids].reverse();
      expect(newest.indexOf(ids[5]!)).toBe(54);
      render(<Harness client={client} initial={{ kind: "inbox", project: "alpha", threadId: ids[5] }} embedded />);
      expect(rowIds()).toEqual(newest.slice(0, 55));
      const row = document.querySelector<HTMLElement>(`.chan-msgs > li[data-thread="${ids[5]}"]`)!;
      expect(row).toHaveAttribute("data-current", "true");
      expect(scrolled).toContain(row);
      expect(screen.getByRole("button", { name: "Show 5 more (5 remaining)" })).toBeInTheDocument();
      expect(screen.getByRole("complementary", { name: "Thread" })).toBeInTheDocument();
    } finally {
      Element.prototype.scrollIntoView = original;
    }
  });

  it("does not cascade through every page while the pane has no height yet", () => {
    const client = new FakeClient(makeSnapshot());
    const ids = addThreads(client, "alpha", 60);
    const newest = [...ids].reverse();
    FakeObserver.collapsed = true;
    render(<Harness client={client} initial={{ kind: "inbox", project: "alpha" }} embedded />);
    expect(rowIds()).toEqual(newest.slice(0, 15));

    passBy(sentinel(), rect(0));
    expect(rowIds()).toEqual(newest.slice(0, 15));
    expect(screen.getByRole("button", { name: "Show 15 more (45 remaining)" })).toBeInTheDocument();

    FakeObserver.collapsed = false;
    passBy(sentinel(), rect(600));
    expect(rowIds()).toEqual(newest.slice(0, 30));
    passBy(sentinel(), null);
    expect(rowIds()).toEqual(newest.slice(0, 45));
  });
});

describe("a card's reply box", () => {
  it("is a light stub until focused; then the real composer takes the first keystroke and sends", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [first, second] = addThreads(client, "alpha", 2);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    const card = (id: string) => document.querySelector<HTMLElement>(`.tc[data-thread="${id}"]`)!;

    expect(document.querySelector(".tc .mc")).toBeNull();
    const stub = within(card(first!)).getByRole("textbox", { name: "Reply…" });
    expect(stub).toHaveClass("tc-reply-stub");
    expect(stub).toHaveAttribute("placeholder", "Reply…");

    await user.click(stub);
    const box = within(card(first!)).getByRole("textbox", { name: "Reply…" });
    expect(box.tagName).toBe("TEXTAREA");
    expect(box).toHaveFocus();
    expect(card(second!).querySelector(".mc")).toBeNull();
    await user.keyboard("Hi there");
    expect(box).toHaveValue("Hi there");
    await user.click(within(card(first!)).getByRole("button", { name: /^Reply/ }));
    const sent = client.calls.filter((call) => call.command === "mail_post").at(-1)?.request;
    expect(sent).toMatchObject({ project: "alpha", thread_id: first, body: "Hi there" });
    await waitFor(() => expect(within(card(first!)).getAllByRole("article", { name: "You" })).toHaveLength(2));

    const other = within(card(second!)).getByRole("textbox", { name: "Reply…" });
    act(() => other.focus());
    const otherBox = within(card(second!)).getByRole("textbox", { name: "Reply…" });
    expect(otherBox.tagName).toBe("TEXTAREA");
    expect(otherBox).toHaveFocus();
    await user.keyboard("x");
    expect(otherBox).toHaveValue("x");
  });

  it("says a reply reopens a resolved thread", async () => {
    const user = userEvent.setup();
    const client = new FakeClient(makeSnapshot());
    const [id] = addThreads(client, "alpha", 1);
    client.snapshot.state.projects.alpha!.mail![id!]!.status = "resolved";
    settle(client.snapshot.state.projects.alpha!);
    render(<Harness client={client} initial={{ kind: "inbox" }} embedded={false} />);
    await user.click(screen.getByRole("button", { name: "Resolved" }));
    expect(screen.getByRole("textbox", { name: "Reply to reopen…" })).toHaveClass("tc-reply-stub");
  });
});

describe("list thumbnails read their blob only near the viewport", () => {
  const blob: BlobRef = { host: "h-00000000000000000000000001", sha256: sha(0x31), ext: "png", bytes: 1200 };

  function withImage() {
    const client = new FakeClient();
    client.reports.set(blob.sha256, { mime: "image/png", media_token: "t".repeat(32), sha256: blob.sha256 });
    return client;
  }

  function reads(client: FakeClient) {
    return client.calls.filter((call) => call.command === "read_report").length;
  }

  it("a lazy BlobImage waits off screen, then reads once and renders a lazy, async-decoded image", async () => {
    const client = withImage();
    render(
      <ClientContext.Provider value={client}>
        <BlobImage project="alpha" blob={blob} alt="Header" lazy />
      </ClientContext.Provider>,
    );
    const placeholder = document.querySelector<HTMLElement>(".pic-state")!;
    expect(reads(client)).toBe(0);
    expect(watched(placeholder)?.rootMargin).toBe("300px");

    scrollTo(placeholder);
    const image = await screen.findByRole("img", { name: "Header" });
    expect(reads(client)).toBe(1);
    expect(image).toHaveAttribute("loading", "lazy");
    expect(image).toHaveAttribute("decoding", "async");
    expect(FakeObserver.all.size).toBe(0);
    expect(screen.getByRole("img", { name: "Header" })).toBeInTheDocument();
  });

  it("an eager BlobImage (a viewer, a decision's options) reads at once", async () => {
    const client = withImage();
    render(
      <ClientContext.Provider value={client}>
        <BlobImage project="alpha" blob={blob} alt="Option" lazy={false} />
      </ClientContext.Provider>,
    );
    expect(reads(client)).toBe(1);
    expect(FakeObserver.all.size).toBe(0);
    expect(await screen.findByRole("img", { name: "Option" })).not.toHaveAttribute("loading");
  });

  it("a pulse's image evidence waits off screen too", async () => {
    const client = withImage();
    render(
      <ClientContext.Provider value={client}>
        <PulseEvidenceList project="alpha" evidence={[{ kind: "image", blob, alt: "Login page" }]} />
      </ClientContext.Provider>,
    );
    const placeholder = document.querySelector<HTMLElement>(".pev-img.empty")!;
    expect(reads(client)).toBe(0);
    scrollTo(placeholder);
    const image = await screen.findByRole("img", { name: "Login page" });
    expect(reads(client)).toBe(1);
    expect(image).toHaveAttribute("loading", "lazy");
    expect(image).toHaveAttribute("decoding", "async");
  });

  it("everything counts as near without IntersectionObserver", async () => {
    vi.stubGlobal("IntersectionObserver", undefined);
    const client = withImage();
    render(
      <ClientContext.Provider value={client}>
        <BlobImage project="alpha" blob={blob} alt="Header" lazy />
      </ClientContext.Provider>,
    );
    expect(reads(client)).toBe(1);
    expect(await screen.findByRole("img", { name: "Header" })).toHaveAttribute("loading", "lazy");
  });
});

describe("Activity and Reports grow by pages", () => {
  function lines() {
    return document.querySelectorAll(".afeed > li").length;
  }

  it("Activity shows 6, then 25 more at a time, folds back, and starts over on another filter", async () => {
    const user = userEvent.setup();
    const state = makeSnapshot().state.projects.alpha!;
    const items: ActivityItem[] = Array.from({ length: 60 }, (_, at) => ({
      ts: new Date(Date.parse(EVALUATED_AT) - at * 60_000).toISOString(),
      actor: "Claude Code",
      actor_kind: "agent",
      icon: "check",
      text: `Line ${at}`,
      detail: null,
      node: null,
      count: 1,
      ...(at % 2 ? { evidence: [{ kind: "check" as const, label: `check ${at}`, passed: true }] } : {}),
    }));
    render(
      <ClientContext.Provider value={new FakeClient()}>
        <ActivityFeed items={items} project="alpha" state={state} anchor={EVALUATED_AT} />
      </ClientContext.Provider>,
    );
    expect(lines()).toBe(6);
    expect(screen.queryByRole("button", { name: "Show fewer" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Show 25 more (54 remaining)" }));
    expect(lines()).toBe(31);
    await user.click(screen.getByRole("button", { name: "Show 25 more (29 remaining)" }));
    expect(lines()).toBe(56);
    await user.click(screen.getByRole("button", { name: "Show all 60" }));
    expect(lines()).toBe(60);
    expect(screen.queryByRole("button", { name: /^Show (all|\d+ more)/ })).toBeNull();
    await user.click(screen.getByRole("button", { name: "Show fewer" }));
    expect(lines()).toBe(6);

    await user.click(screen.getByRole("button", { name: "Show 25 more (54 remaining)" }));
    expect(lines()).toBe(31);
    await user.click(screen.getByRole("button", { name: "Evidence & Demos" }));
    expect(lines()).toBe(6);
    await user.click(screen.getByRole("button", { name: "Show all 30" }));
    expect(lines()).toBe(30);
    await user.click(screen.getByRole("button", { name: "All" }));
    expect(lines()).toBe(6);
  });

  it("Reports show the newest, then 20 cards at a time when expanded, and start over after Show less", async () => {
    const user = userEvent.setup();
    const report = (at: number): ReportState => ({
      id: `01J000000000000000000R${String(at).padStart(4, "0")}`,
      title: `Report ${at}`,
      summary: `Summary ${at}`,
      report: { host: "h-01J00000000000000000000001", sha256: sha(at), bytes: 100, ext: "md" },
      ts: new Date(Date.parse(EVALUATED_AT) - at * 60_000).toISOString(),
      session: "01J00000000000000000000101",
      harness: "claude_code",
    });
    render(
      <ClientContext.Provider value={new FakeClient()}>
        <ReportCards project="alpha" anchor={EVALUATED_AT} reports={Array.from({ length: 45 }, (_, at) => report(at))} />
      </ClientContext.Provider>,
    );
    const cards = () => [...document.querySelectorAll(".rcard .rt")].map((node) => node.textContent);
    expect(document.querySelectorAll(".rline")).toHaveLength(1);
    expect(screen.getByText("Report 0")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Show all 45" }));
    expect(cards()).toHaveLength(20);
    expect(cards()[0]).toBe("Report 0");
    await user.click(screen.getByRole("button", { name: "Show 20 more (25 remaining)" }));
    expect(cards()).toHaveLength(40);
    await user.click(screen.getByRole("button", { name: "Show 5 more (5 remaining)" }));
    expect(cards()).toHaveLength(45);
    expect(cards()[44]).toBe("Report 44");
    expect(screen.queryByRole("button", { name: /more \(/ })).toBeNull();

    await user.click(screen.getByRole("button", { name: "Show less" }));
    expect(cards()).toHaveLength(0);
    await user.click(screen.getByRole("button", { name: "Show all 45" }));
    expect(cards()).toHaveLength(20);
  });
});
