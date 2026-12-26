import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { BlobRef } from "../api/types";
import { ReportPanel } from "../components/Report";
import { FakeClient, makeDeliverySnapshot, sha } from "./fixtures";

const here = path.dirname(fileURLToPath(import.meta.url));
const css = (name: string) => readFileSync(path.resolve(here, `../styles/${name}`), "utf8");

function rule(sheet: string, selector: string): string {
  const start = sheet.indexOf(`\n${selector} {`);
  if (start < 0) throw new Error(`no rule ${selector}`);
  const open = sheet.indexOf("{", start);
  return sheet.slice(open + 1, sheet.indexOf("}", open));
}

const BLOB: BlobRef = { host: "h-fixture", sha256: sha(0x91), bytes: 200, ext: "md" };
const TEXT = "# Plan\n\n| a | b |\n| --- | --- |\n| 1 | 2 |\n";

function open(onClose = vi.fn()) {
  const client = new FakeClient(makeDeliverySnapshot());
  client.reports.set(BLOB.sha256, { mime: "text/markdown", text: TEXT, sha256: BLOB.sha256 });
  render(
    <ClientContext.Provider value={client}>
      <ReportPanel project="alpha" blob={BLOB} title="Plan" onClose={onClose} />
    </ClientContext.Provider>,
  );
  return onClose;
}

async function dialog() {
  const found = await screen.findByRole("dialog");
  await waitFor(() => expect(found.querySelector(".report-md")).not.toBeNull());
  return found;
}

const backdrop = (el: HTMLElement) => el.closest(".report-backdrop")!;

describe("full screen report reader", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    window.localStorage.clear();
  });

  it("toggles from the header button, reflects it on the panel and backdrop, and remembers it", async () => {
    open();
    const panel = await dialog();
    expect(panel).not.toHaveAttribute("data-full");
    const button = within(panel).getByRole("button", { name: "Full screen" });
    expect(button).toHaveAttribute("title", "Read in full screen (F)");
    const order = [...panel.querySelectorAll(".report-h > *")].map((el) => el.className || el.tagName);
    expect(order).toEqual(["H3", "rp-seg", "btn rp-copy", "btn rp-full", "btn"]);

    await userEvent.click(button);
    expect(panel).toHaveAttribute("data-full", "");
    expect(backdrop(panel)).toHaveAttribute("data-full", "");
    expect(window.localStorage.getItem("agendar.reportFull")).toBe("1");
    expect(within(panel).getByRole("button", { name: "Exit full screen" })).toBeInTheDocument();

    await userEvent.click(within(panel).getByRole("button", { name: "Exit full screen" }));
    expect(panel).not.toHaveAttribute("data-full");
    expect(window.localStorage.getItem("agendar.reportFull")).toBe("0");
  });

  it("opens full screen when that was the last choice", async () => {
    window.localStorage.setItem("agendar.reportFull", "1");
    open();
    expect(await dialog()).toHaveAttribute("data-full", "");
  });

  it("toggles with F, but not with modifiers, while composing, or while typing", async () => {
    open();
    const panel = await dialog();
    const close = within(panel).getByRole("button", { name: "Close the report" });
    fireEvent.keyDown(close, { key: "f" });
    expect(panel).toHaveAttribute("data-full");
    fireEvent.keyDown(close, { key: "F" });
    expect(panel).not.toHaveAttribute("data-full");

    fireEvent.keyDown(close, { key: "f", metaKey: true });
    fireEvent.keyDown(close, { key: "f", ctrlKey: true });
    fireEvent.keyDown(close, { key: "f", altKey: true });
    fireEvent.keyDown(close, { key: "f", isComposing: true });
    expect(panel).not.toHaveAttribute("data-full");

    const field = document.createElement("textarea");
    panel.append(field);
    fireEvent.keyDown(field, { key: "f" });
    const editable = document.createElement("div");
    editable.setAttribute("contenteditable", "true");
    panel.append(editable);
    fireEvent.keyDown(editable, { key: "f" });
    expect(panel).not.toHaveAttribute("data-full");
  });

  it("toggles on a double click on the title bar, not on its buttons", async () => {
    open();
    const panel = await dialog();
    const header = panel.querySelector(".report-h")!;
    fireEvent.doubleClick(within(panel).getByRole("button", { name: "Close the report" }));
    fireEvent.doubleClick(within(panel).getByRole("button", { name: "Source" }));
    fireEvent.doubleClick(panel.querySelector(".rp-seg")!);
    expect(panel).not.toHaveAttribute("data-full");
    fireEvent.doubleClick(header);
    expect(panel).toHaveAttribute("data-full");
    fireEvent.doubleClick(header.querySelector("h3")!);
    expect(panel).not.toHaveAttribute("data-full");
  });

  it("closes with one Escape in full screen", async () => {
    const onClose = open();
    const panel = await dialog();
    const close = within(panel).getByRole("button", { name: "Close the report" });
    fireEvent.keyDown(close, { key: "f" });
    expect(panel).toHaveAttribute("data-full");
    fireEvent.keyDown(close, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("still works when storage throws", async () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("denied");
    });
    open();
    const panel = await dialog();
    expect(panel).not.toHaveAttribute("data-full");
    await userEvent.click(within(panel).getByRole("button", { name: "Full screen" }));
    expect(panel).toHaveAttribute("data-full", "");
  });

  it("keeps the body inside the reading area a side rail can join", async () => {
    open();
    const panel = await dialog();
    expect(panel.querySelector(".report-main > .report-body.report-md")).not.toBeNull();
  });

  it("keeps the window draggable via the overlay top strip and report header without closing on strip clicks", async () => {
    const invoke = vi.fn().mockResolvedValue(undefined);
    const prev = (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
    (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = { invoke };
    try {
      const onClose = open();
      const panel = await dialog();
      const strip = backdrop(panel).querySelector<HTMLElement>(".overlay-drag");
      expect(strip).not.toBeNull();
      expect(strip?.getAttribute("data-tauri-drag-region")).toBe("deep");
      expect(strip?.getAttribute("aria-hidden")).toBe("true");
      fireEvent.click(strip!);
      expect(onClose).not.toHaveBeenCalled();

      const header = panel.querySelector<HTMLElement>(".report-h")!;
      fireEvent.mouseDown(header.querySelector("h3")!, { button: 0, detail: 1 });
      expect(invoke).toHaveBeenCalledWith("plugin:window|start_dragging");
      invoke.mockClear();

      fireEvent.mouseDown(within(panel).getByRole("button", { name: "Close the report" }), { button: 0, detail: 1 });
      fireEvent.mouseDown(header.querySelector("h3")!, { button: 0, detail: 2 });
      expect(invoke).not.toHaveBeenCalled();
    } finally {
      if (prev === undefined) {
        delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
      } else {
        (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = prev;
      }
    }
  });
});

describe("report reader CSS", () => {
  it("keeps table frames from collapsing: every row of the report grid is as tall as its content", () => {
    expect(rule(css("markdown.css"), ".report-body.report-md")).toMatch(/grid-auto-rows:\s*max-content/);
  });

  it("fills the window in full screen with a centered column that tables and code break out of", () => {
    const cards = css("cards.css");
    const full = rule(cards, ".report[data-full]");
    expect(full).toMatch(/width:\s*100%/);
    expect(full).toMatch(/height:\s*100%/);
    expect(full).toMatch(/max-height:\s*none/);
    const fullBackdrop = rule(cards, ".report-backdrop[data-full]");
    expect(fullBackdrop).toMatch(/padding:\s*12px/);
    expect(fullBackdrop).toMatch(/grid-template:\s*minmax\(0, 1fr\) \/ minmax\(0, 1fr\)/);
    expect(rule(cards, ".report[data-full][data-rail] .report-main")).toMatch(
      /grid-template-columns:\s*minmax\(0, 1fr\) 320px/,
    );
    expect(cards).not.toMatch(/\.report[^{]*\{[^}]*backdrop-filter/);

    const md = css("markdown.css");
    const column = rule(md, ".report[data-full] .report-body.report-md");
    expect(column).toMatch(/font-size:\s*15px/);
    expect(column).toMatch(/line-height:\s*1\.75/);
    expect(column).toMatch(/\[text-start\] min\(78ch/);
    expect(rule(md, ".report[data-full] .report-md > *")).toMatch(/grid-column:\s*text/);
    const wide = rule(md, ".report[data-full] .report-md > :is(.md-table-wrap, .md-codeblock)");
    expect(wide).toMatch(/grid-column:\s*full/);
    expect(wide).toMatch(/max-width:\s*min\(.*1100px\)/);
  });

  it("keeps the full screen toggle neutral: no amber in the report header", () => {
    expect(css("markdown.css")).not.toMatch(/\.rp-full[^{]*\{[^}]*amber/);
  });
});
