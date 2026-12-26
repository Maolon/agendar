import { useState } from "react";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DeliveryState, Demo, ReviewDeliveryRequest } from "../api/types";
import { ClientContext } from "../api/store";
import { DemoView } from "../components/Demo";
import { DisclosureView, SHORT_WINDOW } from "../components/Disclosure";
import { translator } from "../i18n";
import { Delivery } from "../views/Delivery";
import { FakeClient, imageBlob, makeDeliveryProject, makeDeliverySnapshot, sha, textBlob } from "./fixtures";

const here = path.dirname(fileURLToPath(import.meta.url));
const source = (file: string) => readFileSync(path.join(here, "..", file), "utf8");

const MD_BLOB = textBlob(sha(0xf1), "md");
const TXT_BLOB = textBlob(sha(0xf2), "txt");
const SHOT_BLOB = imageBlob(sha(0xf3));
const MD = ["# Search check", "", "Ran **three** queries.", "", "| Query | Hits |", "| --- | ---: |", "| tolkien | 4 |", ""].join("\n");

const MD_DEMO: Demo = { kind: "cli_transcript", body: { blob: MD_BLOB } };
const TXT_DEMO: Demo = { kind: "cli_transcript", body: { blob: TXT_BLOB } };
const SHOT_DEMO: Demo = { kind: "screenshot", body: { blob: SHOT_BLOB, alt: "Search results" } };

const CLEAN = { proven: ["Alias lookup returned the real author"], not_proven_yet: [], faked_for_now: [] };
const LONG_PROVEN = [
  "Fast-forward merged the branch to main and pushed it, with no source edits, no migrations and every temporary worktree cleaned.",
  "The blind judge scored four of four held-out cases with no re-judges, two passing and two failing, for an overall median of 2.45.",
  "The paired critic and grounding route met fifteen of fifteen checks with no errors.",
];

function makeClient(): FakeClient {
  const client = new FakeClient(makeDeliverySnapshot());
  client.reports.set(MD_BLOB.sha256, { mime: "text/markdown", text: MD, sha256: MD_BLOB.sha256 });
  client.reports.set(TXT_BLOB.sha256, { mime: "text/plain", text: "$ shelf search\n4 books\nok\n", sha256: TXT_BLOB.sha256 });
  client.reports.set(SHOT_BLOB.sha256, { mime: "image/png", media_token: "token-shot", sha256: SHOT_BLOB.sha256 });
  return client;
}

interface Options {
  overrides?: Partial<DeliveryState>;
  client?: FakeClient;
  canMutate?: boolean;
  onResolved?: (message: string) => void;
  primaryRef?: { current: (() => void) | null };
}

function renderReview({ overrides = {}, client = makeClient(), canMutate = true, onResolved = vi.fn(), primaryRef }: Options = {}) {
  const fixture = makeDeliveryProject();
  const delivery: DeliveryState = { ...fixture.delivery, ...overrides };
  fixture.project.deliveries[delivery.id] = delivery;
  function Harness() {
    const [open, setOpen] = useState(false);
    return (
      <ClientContext.Provider value={client}>
        <Delivery
          project={fixture.project}
          delivery={delivery}
          need={fixture.need}
          anchor="2026-02-10T15:00:00.000Z"
          canMutate={canMutate}
          sendBackOpen={open}
          onSendBackOpen={setOpen}
          onResolved={onResolved}
          onRefresh={vi.fn()}
          {...(primaryRef ? { primaryRef } : {})}
        />
      </ClientContext.Provider>
    );
  }
  const view = render(<Harness />);
  return { client, delivery, ...view };
}

function precedes(a: Element, b: Element): boolean {
  return Boolean(a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING);
}

async function commentOnLine(name: string, text: string): Promise<void> {
  await userEvent.click(await screen.findByRole("button", { name }));
  await userEvent.type(screen.getByRole("textbox", { name: /^Comment on/ }), `${text}{Enter}`);
}

const realMatchMedia = window.matchMedia;

afterEach(() => {
  window.matchMedia = realMatchMedia;
  delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
});

function windowHeight(short: boolean): void {
  window.matchMedia = ((query: string) => ({
    matches: query === SHORT_WINDOW ? short : false,
    media: query,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
  })) as unknown as typeof window.matchMedia;
}

describe("review desk · structure", () => {
  it("is one view holding the evidence, then the review rail", () => {
    const { container } = renderReview();
    const view = container.querySelector(".view.dl-view")!;
    const desk = view.querySelector(":scope > .dl-desk")!;
    const main = desk.querySelector(":scope > .dl-main")!;
    const rail = desk.querySelector(":scope > .dl-rail")!;
    expect(precedes(main, rail)).toBe(true);
    expect(main.querySelector(".dl-head h1")).not.toBeNull();
    expect(main.querySelector(".dl-canvas .demo")).not.toBeNull();
    expect(rail).toHaveAccessibleName("Review");
    expect(rail.querySelector(":scope > .dl-rail-body")).not.toBeNull();
    expect(rail.querySelector(":scope > .dl-rail-foot [data-accept]")).not.toBeNull();
    const focusable = [...view.querySelectorAll<HTMLElement>("button, [tabindex='0'], textarea, input")];
    const firstInRail = focusable.findIndex((node) => rail.contains(node));
    expect(firstInRail).toBeGreaterThan(0);
    expect(focusable.slice(0, firstInRail).every((node) => main.contains(node))).toBe(true);
  });

  it("puts the receipt, then not proven and faked, then Proven in the rail, and the verdict in its foot", () => {
    const { container } = renderReview();
    const body = container.querySelector(".dl-rail-body")!;
    expect([...body.children].map((child) => child.className)).toEqual(["rc", "cav", "pv"]);
    const [receipt, caveats, proven] = [...body.children] as [Element, Element, Element];
    expect(precedes(caveats, proven)).toBe(true);
    expect(within(receipt as HTMLElement).getByText("You asked for")).toBeInTheDocument();
    expect(within(receipt as HTMLElement).getByText("Use harness adapters")).toHaveClass("rc-chose");
    expect(within(receipt as HTMLElement).getByText("3 criteria")).toBeInTheDocument();
    expect(within(receipt as HTMLElement).getByRole("list", { name: "Receipt criteria" })).toBeInTheDocument();
    expect(caveats).toHaveAccessibleName("Not proven yet · Faked for now");
    expect([...caveats.querySelectorAll("h4")].map((heading) => heading.textContent)).toEqual([
      "Not proven yet",
      "Faked for now",
    ]);
    expect(proven.querySelector("h4")).toHaveTextContent("Proven");
    expect(precedes(body, container.querySelector(".dl-rail-foot")!)).toBe(true);
  });

  it("drops the status strip, the summary chips and the sentence that pointed at the criteria", () => {
    const { container } = renderReview();
    expect(container.querySelector(".strip, .dl-sum, .dl-chip, .lede, .disc")).toBeNull();
    expect(screen.queryByTestId("disclosure-summary")).toBeNull();
    expect(screen.queryByText(/These are the criteria from that receipt/)).toBeNull();
    const status = container.querySelector(".dl-crumb .dl-crumb-end .dl-status")!;
    expect(status).toHaveTextContent("Waiting for you · 20m ago");
  });

  it("splits the title into the delivery's name and a quieter tail, read as one sentence", () => {
    const { container } = renderReview();
    const heading = screen.getByRole("heading", { level: 1 });
    expect(heading).toHaveAccessibleName("search-v2 is ready. Does it do what you asked?");
    expect(heading.querySelector(".dl-name")).toHaveTextContent("search-v2");
    expect(heading.querySelector(".dl-tail")).toHaveTextContent("is ready. Does it do what you asked?");
    expect(container.querySelectorAll(".dl-h .dl-name")).toHaveLength(1);
  });

  it("shows a proposed check directly under the criterion it would observe", () => {
    const { container } = renderReview();
    const items = [...container.querySelectorAll<HTMLElement>(".rc-card .crit-item")];
    expect(items).toHaveLength(3);
    const withCheck = items.filter((item) => item.querySelector(".check"));
    expect(withCheck).toHaveLength(1);
    expect(withCheck[0]).toHaveTextContent("Title search still works");
    expect(within(withCheck[0]!).getByRole("button", { name: "Approve and run" })).toBeInTheDocument();
  });

  it("keeps every disclosure kind on the page, an empty one saying so", () => {
    const { container } = renderReview({ overrides: { disclosure: { proven: [], not_proven_yet: ["Speed"], faked_for_now: [] } } });
    expect(container.querySelectorAll(".dg")).toHaveLength(3);
    expect(container.querySelector('[data-disclosed="faked_for_now"]')).toHaveTextContent("None claimed");
    expect(container.querySelector('[data-disclosed="proven"]')).toHaveTextContent("None claimed");
    expect(container.querySelector('[data-disclosed="proven"] .dg-n')).toHaveTextContent("0");
    expect(container.querySelectorAll('[data-disclosed="not_proven_yet"] ul > li')).toHaveLength(1);
  });

  it("shows the whole disclosure, caveats first, where a delivery is read outside the desk", () => {
    const { container } = render(
      <DisclosureView disclosure={{ proven: ["a"], not_proven_yet: ["b"], faked_for_now: [] }} />,
    );
    expect([...container.querySelectorAll("[data-disclosed]")].map((node) => node.getAttribute("data-disclosed"))).toEqual([
      "not_proven_yet",
      "faked_for_now",
      "proven",
    ]);
    expect(container.querySelector(".pv-toggle")).toBeNull();
  });
});

describe("review desk · verdict", () => {
  it("says Accept on the button and of what in its label", () => {
    const { container } = renderReview({ overrides: { disclosure: CLEAN } });
    const accept = container.querySelector<HTMLButtonElement>("[data-accept]")!;
    expect(accept).toHaveTextContent(/^Accept/);
    expect(accept).not.toHaveTextContent("search-v2");
    expect(accept).toHaveAccessibleName("Accept search-v2");
    expect(accept.textContent?.startsWith(translator("en")("dl.accept"))).toBe(true);
    expect(translator("zh-Hans")("dl.accept")).toBe("接受");
    expect(translator("zh-Hant")("dl.accept")).toBe("接受");
  });

  it("takes amber off Accept while anything is not proven or faked, and keeps it when all is proven", () => {
    const guarded = renderReview();
    const plain = guarded.container.querySelector("[data-accept]")!;
    expect(plain).not.toHaveClass("primary");
    expect(guarded.container.querySelectorAll(".dl-rail-foot .btn.primary")).toHaveLength(0);
    expect(guarded.container.querySelectorAll(".dl-rail-foot .dl-caveat")).toHaveLength(1);
    guarded.unmount();

    const clean = renderReview({ overrides: { disclosure: CLEAN } });
    expect(clean.container.querySelector("[data-accept]")).toHaveClass("primary");
    expect(clean.container.querySelector(".dl-caveat")).toBeNull();
  });

  it("jumps from the reminder to the caveats and lights them once", async () => {
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    const { container } = renderReview();
    const caveats = container.querySelector(".cav")!;
    expect(caveats).not.toHaveAttribute("data-flash");
    await userEvent.click(screen.getByTestId("accept-caveat"));
    expect(scroll).toHaveBeenCalledWith({ block: "center", behavior: "smooth" });
    expect(scroll.mock.contexts[0]).toBe(caveats);
    expect(caveats).toHaveAttribute("data-flash");
    await waitFor(() => expect(caveats).not.toHaveAttribute("data-flash"), { timeout: 3000 });
  });

  it("holds Accept back while comments are pinned, and lists them above the verdict", async () => {
    const { container } = renderReview({ overrides: { demos: [TXT_DEMO] } });
    await commentOnLine("Comment on Transcript line 2", "Show the titles");

    const accept = container.querySelector<HTMLButtonElement>("[data-accept]")!;
    expect(accept).toBeDisabled();
    expect(accept).toHaveAccessibleName("Accept search-v2");
    expect(accept).toHaveAccessibleDescription("Remove comments to accept");
    expect(accept).toHaveTextContent(/^Accept$/);

    const foot = container.querySelector<HTMLElement>(".dl-rail-foot")!;
    const mine = foot.querySelector<HTMLElement>(".dl-mine")!;
    expect(within(mine).getByText("Your comments")).toBeInTheDocument();
    const list = within(mine).getByRole("list", { name: "Comments" });
    expect(within(list).getAllByRole("listitem")).toHaveLength(1);
    expect(list).toHaveTextContent("Transcript line 2");
    expect(list).toHaveTextContent("Show the titles");
    expect(precedes(mine, foot.querySelector(".dl-verdict")!)).toBe(true);
    expect(foot.querySelector(".dl-verdict")).toHaveClass("stack");
    expect(within(foot).getByRole("button", { name: /Send back with 1 comment/ })).toHaveClass("primary");

    await userEvent.click(within(mine).getByRole("button", { name: "Remove comment 1" }));
    expect(container.querySelector(".dl-mine")).toBeNull();
    expect(container.querySelector("[data-accept]")).toBeEnabled();
  });

  it("opens the send-back form in the foot, in place of the verdict buttons", async () => {
    const { container } = renderReview();
    await userEvent.click(screen.getByRole("button", { name: "Send back…" }));
    const foot = container.querySelector<HTMLElement>(".dl-rail-foot")!;
    expect(foot).toHaveClass("sending");
    expect(within(foot).getByRole("form", { name: "Send this delivery back" })).toBeInTheDocument();
    expect(foot.querySelector(".dl-verdict, .dl-caveat, [data-accept]")).toBeNull();
    await userEvent.click(within(foot).getByRole("button", { name: "Send back" }));
    expect(screen.getAllByRole("alert")).toHaveLength(1);
    await userEvent.click(within(foot).getByRole("button", { name: "Cancel" }));
    expect(foot).not.toHaveClass("sending");
    expect(container.querySelector("[data-accept]")).not.toBeNull();
  });

  it("disables the verdict and says why when the app cannot write", () => {
    const { container } = renderReview({ canMutate: false });
    const foot = container.querySelector<HTMLElement>(".dl-rail-foot")!;
    expect(container.querySelector("[data-accept]")).toBeDisabled();
    expect(within(foot).getByRole("button", { name: "Send back…" })).toBeDisabled();
    expect(within(foot).getByText("Actions are disabled until the app refreshes the current state.")).toBeInTheDocument();
  });

  it("accepts on Cmd/Ctrl-Enter, and with comments opens the send-back form instead", async () => {
    const primaryRef: { current: (() => void) | null } = { current: null };
    const onResolved = vi.fn();
    const { client, container } = renderReview({ overrides: { demos: [TXT_DEMO] }, primaryRef, onResolved });
    await screen.findByRole("button", { name: "Comment on Transcript line 2" });

    await commentOnLine("Comment on Transcript line 2", "Show the titles");
    primaryRef.current?.();
    await screen.findByRole("form", { name: "Send this delivery back" });
    expect(client.order).not.toContain("review_delivery");
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    await userEvent.click(screen.getByRole("button", { name: "Remove comment 1" }));

    expect(container.querySelector("[data-accept] kbd")).not.toBeNull();
    primaryRef.current?.();
    await waitFor(() => expect(onResolved).toHaveBeenCalledWith("Accepted search-v2"));
    const request = client.calls.find((call) => call.command === "review_delivery")?.request as ReviewDeliveryRequest;
    expect(request.verdict).toBe("accept");
    expect(client.order.filter((command) => command === "review_delivery")).toHaveLength(1);
  });
});

describe("review desk · Proven", () => {
  it("shows few, short claims whole, with nothing to fold", () => {
    windowHeight(true);
    const { container } = renderReview();
    expect(container.querySelector(".pv-toggle")).toBeNull();
    expect(container.querySelector(".pv")).not.toHaveAttribute("data-clamp");
  });

  it("folds a long list to one line a claim in a short window, and opens on request", async () => {
    windowHeight(true);
    const { container } = renderReview({ overrides: { disclosure: { ...CLEAN, proven: LONG_PROVEN } } });
    const proven = container.querySelector<HTMLElement>(".pv")!;
    expect(proven).toHaveAttribute("data-clamp");
    const toggle = within(proven).getByRole("button", { name: "Show all" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    const items = [...proven.querySelectorAll("li")];
    expect(items.map((item) => item.textContent)).toEqual(LONG_PROVEN);
    expect(items.map((item) => item.getAttribute("title"))).toEqual(LONG_PROVEN);

    await userEvent.click(toggle);
    expect(proven).not.toHaveAttribute("data-clamp");
    expect(within(proven).getByRole("button", { name: "Collapse" })).toHaveAttribute("aria-expanded", "true");
    expect(proven.querySelector("li")).not.toHaveAttribute("title");
  });

  it("opens the list by itself in a tall window, and folds on request", async () => {
    windowHeight(false);
    const { container } = renderReview({ overrides: { disclosure: { ...CLEAN, proven: LONG_PROVEN } } });
    const proven = container.querySelector<HTMLElement>(".pv")!;
    expect(proven).not.toHaveAttribute("data-clamp");
    await userEvent.click(within(proven).getByRole("button", { name: "Collapse" }));
    expect(proven).toHaveAttribute("data-clamp");
    expect(within(proven).getByRole("button", { name: "Show all" })).toBeInTheDocument();
  });

  it("never folds what is not proven or faked", () => {
    windowHeight(true);
    const { container } = renderReview({
      overrides: { disclosure: { proven: LONG_PROVEN, not_proven_yet: LONG_PROVEN, faked_for_now: LONG_PROVEN } },
    });
    const caveats = container.querySelector<HTMLElement>(".cav")!;
    expect(caveats.querySelector("button")).toBeNull();
    expect(caveats.querySelector("[title]")).toBeNull();
    expect(caveats.querySelectorAll("li")).toHaveLength(6);
  });
});

describe("review desk · evidence canvas", () => {
  it("asks every demo to fill the canvas, and only there", async () => {
    const { container } = renderReview();
    const demos = [...container.querySelectorAll(".dl-canvas .demo")];
    expect(demos).toHaveLength(2);
    expect(demos.every((demo) => demo.classList.contains("fill"))).toBe(true);

    const alone = render(
      <ClientContext.Provider value={makeClient()}>
        <DemoView project="alpha" demo={TXT_DEMO} />
      </ClientContext.Provider>,
    );
    expect(alone.container.querySelector(".demo")).not.toHaveClass("fill");
  });

  it("shows no tabs for a single demo", async () => {
    const { container } = renderReview({ overrides: { demos: [MD_DEMO] } });
    await waitFor(() => expect(container.querySelector(".demo-md-body")).not.toBeNull());
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(container.querySelector(".dl-canvas")).not.toHaveAttribute("data-tabs");
    const panel = container.querySelector(".dl-panel")!;
    expect(panel).toHaveAttribute("data-active");
    expect(panel).not.toHaveAttribute("role");
  });

  it("gives several demos one tab each and marks the panel the canvas shows", async () => {
    const { container } = renderReview({ overrides: { demos: [MD_DEMO, TXT_DEMO, SHOT_DEMO] } });
    await waitFor(() => expect(container.querySelector(".demo-md-body")).not.toBeNull());
    expect(container.querySelector(".dl-canvas")).toHaveAttribute("data-tabs");
    const tablist = screen.getByRole("tablist", { name: "Evidence" });
    const tabs = within(tablist).getAllByRole("tab");
    expect(tabs.map((tab) => tab.textContent)).toEqual(["1 Markdown", "2 Transcript", "3 Search results"]);
    expect(tabs.map((tab) => tab.getAttribute("aria-selected"))).toEqual(["true", "false", "false"]);
    expect(tabs.map((tab) => tab.tabIndex)).toEqual([0, -1, -1]);

    const panels = [...container.querySelectorAll<HTMLElement>(".dl-panel")];
    expect(panels).toHaveLength(3);
    panels.forEach((panel, index) => {
      expect(panel).toHaveAttribute("role", "tabpanel");
      expect(panel.id).toBe(tabs[index]!.getAttribute("aria-controls"));
      expect(panel.getAttribute("aria-labelledby")).toBe(tabs[index]!.id);
    });
    expect(panels.map((panel) => panel.hasAttribute("data-active"))).toEqual([true, false, false]);

    await userEvent.click(tabs[2]!);
    expect(tabs.map((tab) => tab.getAttribute("aria-selected"))).toEqual(["false", "false", "true"]);
    expect(panels.map((panel) => panel.hasAttribute("data-active"))).toEqual([false, false, true]);

    fireEvent.keyDown(tabs[2]!, { key: "ArrowRight" });
    expect(tabs[0]).toHaveAttribute("aria-selected", "true");
    expect(tabs[0]).toHaveFocus();
    fireEvent.keyDown(tabs[0]!, { key: "ArrowLeft" });
    expect(tabs[2]).toHaveFocus();
    fireEvent.keyDown(tabs[2]!, { key: "Home" });
    expect(tabs[0]).toHaveFocus();
    fireEvent.keyDown(tabs[0]!, { key: "End" });
    expect(panels.map((panel) => panel.hasAttribute("data-active"))).toEqual([false, false, true]);
  });

  it("opens a Markdown demo in the full-window reader from its bar, and gives focus back", async () => {
    const { container } = renderReview({ overrides: { demos: [MD_DEMO] } });
    await waitFor(() => expect(container.querySelector(".demo-md-body")).not.toBeNull());
    const bar = container.querySelector<HTMLElement>(".demo-md-bar")!;
    expect(within(bar).getByRole("button", { name: "Preview" })).toHaveAttribute("aria-pressed", "true");
    expect(within(bar).getByRole("button", { name: "Copy the report source" })).toBeInTheDocument();
    const full = within(bar).getByRole("button", { name: "Full screen" });
    expect(full).toHaveClass("rp-full");
    expect(screen.queryByRole("dialog")).toBeNull();

    await userEvent.click(full);
    const viewer = await screen.findByRole("dialog", { name: "Transcript" });
    await waitFor(() => expect(viewer.querySelector(".mv-md-sheet .report-md")).not.toBeNull());
    expect(within(viewer).getByRole("heading", { name: "Search check" })).toBeInTheDocument();

    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(full).toHaveFocus();
  });
});

describe("review desk · stylesheet", () => {
  const calm = source("styles/calm.css");
  const motion = source("styles/motion.css");
  const markdown = source("styles/markdown.css");
  const wideAt = calm.indexOf("@container mainpane (min-width: 860px)");
  const shortAt = calm.indexOf("@media (max-height: 640px)", wideAt);
  const narrow = calm.slice(calm.indexOf("\n.view.dl-view {"), wideAt);
  const wide = calm.slice(wideAt, shortAt);

  it("lets the view fill the main pane through the stages, as a project's Threads tab does", () => {
    for (const selector of [
      ".main:has(> .view.dl-view)",
      ".main:has(> .m-stage > .view.dl-view)",
      ".main:has(> .m-stage > .m-stage > .view.dl-view)",
      ".m-stage:has(> .view.dl-view)",
      ".m-stage:has(> .m-stage > .view.dl-view)",
    ]) {
      expect(motion).toContain(selector);
    }
    const main = motion.slice(motion.indexOf(".main:has(> .view.dl-view)"));
    expect(main).toMatch(/\{[^}]*display: flex;[^}]*flex-direction: column;[^}]*overflow: hidden;/);
    expect(main.slice(0, main.indexOf("}"))).toContain("grid-row-end: -1;");
    const stage = motion.slice(motion.indexOf(".m-stage:has(> .view.dl-view)"));
    expect(stage).toMatch(/\{[^}]*flex: 1;[^}]*min-height: 0;[^}]*display: flex;/);
  });

  it("is one scrolling column by default: the wrappers add no box and caveats come before the evidence", () => {
    expect(wideAt).toBeGreaterThan(0);
    expect(narrow).toMatch(/\.view\.dl-view \{[^}]*flex: 1;[^}]*min-height: 0;[^}]*max-width: none;[^}]*overflow-y: auto;[^}]*scrollbar-gutter: stable;/);
    expect(narrow).toMatch(/\.dl-desk \{[^}]*max-width: 840px;[^}]*padding: 24px 30px 0;/);
    expect(narrow).toMatch(/\.dl-main,\s*\.dl-rail,\s*\.dl-rail-body \{\s*display: contents;/);
    const order = (selector: string) =>
      Number(narrow.match(new RegExp(`${selector.replace(/[.>]/g, "\\$&")} \\{\\s*order: (\\d+);`))?.[1]);
    const sequence = [".dl-head", ".dl-main > .rd", ".cav", ".dl-canvas", ".rc", ".pv", ".dl-rail-foot"].map(order);
    expect(sequence).toEqual([0, 1, 2, 3, 4, 5, 6]);
    expect(narrow).toMatch(/\.dl-rail-foot \{[^}]*position: sticky;[^}]*bottom: 0;/);
    expect(narrow).toMatch(/\.dl-tabs \{\s*display: none;/);
  });

  it("splits into a canvas and a bounded rail once the pane reaches 860px", () => {
    expect(wide).toMatch(/\.view\.dl-view \{[^}]*overflow: hidden;/);
    expect(wide).toMatch(
      /\.dl-desk \{[^}]*display: grid;[^}]*grid-template-columns: minmax\(0, 1fr\) clamp\(312px, 34cqw, 400px\);[^}]*min-height: 0;[^}]*max-width: none;[^}]*padding: 0;/,
    );
    expect(wide).toMatch(/\.dl-main \{[^}]*display: flex;[^}]*min-height: 0;[^}]*overflow-y: auto;/);
    expect(wide).toMatch(/\.dl-rail \{[^}]*display: flex;[^}]*border-left: 1px solid var\(--line\);/);
    expect(wide).toMatch(/\.dl-rail-body \{[^}]*flex: 1;[^}]*min-height: 0;[^}]*overflow-y: auto;/);
    expect(wide).toMatch(/\.dl-rail-body > \* \{[^}]*order: 0;/);
    expect(wide).toMatch(/\.dl-rail-foot,\s*\.dl-rail-foot\.sending \{[^}]*flex-shrink: 0;[^}]*border-top: 1px solid var\(--line\);/);
  });

  it("shows one demo at a time on the canvas, at its full height", () => {
    expect(wide).toMatch(/\.dl-canvas\[data-tabs\] > \.dl-tabs \{[^}]*display: flex;/);
    expect(wide).toMatch(/\.dl-canvas\[data-tabs\] > \.dl-panel:not\(\[data-active\]\) \{\s*display: none;/);
    expect(wide).toMatch(/\.demo\.fill \.demo-md > :is\(\.demo-md-scroll, \.term\) \{[^}]*flex: 1;[^}]*max-height: none;/);
    expect(markdown).toMatch(/\.demo-md-scroll \{[^}]*max-height: 460px;/);
    expect(wide).toMatch(/\.demo\.fill \.shot img \{[^}]*max-width: 100%;[^}]*height: auto;/);
    expect(wide).toMatch(/\.demo\.fill \.diff-lines \{[^}]*overflow-x: auto;/);
    expect(wide).toMatch(/\.demo\.fill \.diff-row \.t \{[^}]*white-space: pre;/);
  });

  it("folds Proven only in the rail", () => {
    expect(narrow).toMatch(/\.pv-toggle \{[^}]*display: none;/);
    expect(narrow).not.toContain("[data-clamp]");
    expect(wide).toMatch(/\.dl-rail \.pv\[data-clamp\] \.dg > ul:not\(\.rd-removed\) > li \{[^}]*text-overflow: ellipsis;[^}]*white-space: nowrap;/);
  });

  it("uses amber for the reminder beside Accept and for nothing else on the review", () => {
    const review = calm.slice(calm.indexOf("\n.view.dl-view {"), shortAt);
    const amberRules = [...review.matchAll(/([^{}]+)\{[^{}]*var\(--amber[^{}]*\}/g)].map((match) => match[1]!.trim().split("\n").pop());
    expect(amberRules).toEqual([".dl-caveat"]);
    expect(review).toMatch(/\.dl-view \.cm-pin \{[^}]*background: var\(--fg2\);/);
    expect(review).toMatch(/\.dl-view \.cm-box input \{[^}]*border-color: var\(--fg2\);/);
    expect(review).toMatch(/\.dl-view \.rd-new \{[^}]*color: var\(--fg\);/);
    expect(review).toMatch(/\.dg\.proven h4 \.ic \{\s*color: var\(--green\);/);
    expect(calm).not.toMatch(/\.dl-chip|\.dl-sum/);
  });

  it("lets a table in the review take the document's width, and keeps a heading's code span whole", () => {
    expect(markdown).toMatch(/\.demo-md \.md-table \{[^}]*width: 100%;[^}]*min-width: 0;/);
    expect(markdown).toMatch(/\.demo-md-body :is\(\.md-h1, \.md-h2, \.md-h3, \.md-h4, \.md-h5, \.md-h6\) \.md-code \{\s*white-space: nowrap;/);
    expect(markdown).toMatch(/\n\.md-table \{[^}]*width: max-content;/);
  });
});
