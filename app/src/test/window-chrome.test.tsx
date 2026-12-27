import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { createRef, type ComponentProps } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { WindowChrome } from "../api/types";
import { MediaViewer } from "../components/MediaViewer";
import { Shell } from "../components/Shell";
import { TrayPopover } from "../components/TrayPopover";
import { FakeClient, makeSnapshot } from "./fixtures";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const LAYOUT = path.resolve(HERE, "../styles/layout.css");
const UX_STATUS = path.resolve(HERE, "../styles/ux-status.css");
const MACOS_CONFIG = path.resolve(HERE, "../../src-tauri/tauri.macos.conf.json");

function rule(source: string, selector: string): string {
  const css = `\n${source}`;
  let start = css.indexOf(`\n${selector} {`);
  while (start >= 0 && css.slice(0, start).trimEnd().endsWith(",")) {
    start = css.indexOf(`\n${selector} {`, start + 1);
  }
  if (start < 0) throw new Error(`no rule ${selector}`);
  const open = css.indexOf("{", start + 1 + selector.length);
  return css.slice(open + 1, css.indexOf("}", open));
}

function renderShell(
  client: FakeClient,
  chrome: WindowChrome,
  props: Partial<ComponentProps<typeof Shell>> = {},
) {
  return render(
    <ClientContext.Provider value={client}>
      <Shell
        snapshot={makeSnapshot()}
        phase="ready"
        error={null}
        filter=""
        selection={null}
        quietOpen={false}
        devFixture={false}
        motion={false}
        pulses={new Set()}
        searchRef={createRef<HTMLInputElement>()}
        onFilter={vi.fn()}
        onSelect={vi.fn()}
        onToggleQuiet={vi.fn()}
        onRefresh={vi.fn()}
        chrome={chrome}
        {...props}
      >
        <p>content</p>
      </Shell>
    </ClientContext.Provider>,
  );
}

const TAURI_DRAG_REGION_ATTR = "data-tauri-drag-region";
const CLICKABLE_TAGS = new Set(["A", "BUTTON", "INPUT", "SELECT", "TEXTAREA", "LABEL", "SUMMARY"]);
const INTERACTIVE_ROLES = new Set(["button", "link", "menuitem", "tab", "checkbox", "radio", "switch", "option"]);

function isClickableElement(el: HTMLElement): boolean {
  return (
    CLICKABLE_TAGS.has(el.tagName) ||
    (el.hasAttribute("contenteditable") && el.getAttribute("contenteditable") !== "false") ||
    (el.hasAttribute("tabindex") && el.getAttribute("tabindex") !== "-1") ||
    INTERACTIVE_ROLES.has(el.getAttribute("role") ?? "")
  );
}

function isDragRegion(composedPath: EventTarget[]): boolean {
  for (const el of composedPath) {
    if (!(el instanceof HTMLElement)) continue;
    const attr = el.getAttribute(TAURI_DRAG_REGION_ATTR);
    if (isClickableElement(el) && attr === null) return false;
    if (attr === null) continue;
    if (attr === "false") return false;
    if (attr === "deep") return true;
    if (attr === "" || attr === "true") return el === composedPath[0];
  }
  return false;
}

function drags(target: Element | null | undefined): boolean {
  if (!target) throw new Error("no such element");
  let path: EventTarget[] = [];
  const capture = (event: Event) => {
    path = event.composedPath();
  };
  window.addEventListener("mousedown", capture, { capture: true, once: true });
  target.dispatchEvent(new MouseEvent("mousedown", { bubbles: true, composed: true, button: 0, detail: 1 }));
  window.removeEventListener("mousedown", capture, { capture: true });
  if (path[0] !== target) throw new Error("the press did not reach the element");
  return isDragRegion(path);
}

const OVERLAY: WindowChrome = { overlay_titlebar: true, material: "glass" };

describe("window chrome", () => {
  it("has one toolbar row without the app name, and the window drags from it", () => {
    const client = new FakeClient();
    const { container } = renderShell(client, { overlay_titlebar: false, material: "solid" });
    const toolbar = container.querySelector(".toolbar");
    expect(toolbar).not.toBeNull();
    expect(toolbar?.hasAttribute("data-tauri-drag-region")).toBe(true);
    expect(within(toolbar as HTMLElement).queryByText("Agendar")).toBeNull();
    expect(container.querySelector(".titlebar")).toBeNull();
    expect(screen.getByRole("button", { name: "Hide sidebar" })).toBeInTheDocument();
    expect(client.calls.some((call) => call.command === "set_glass_regions")).toBe(false);
  });

  it("marks glass and overlay, reports glass regions and clears them on unmount", async () => {
    const client = new FakeClient();
    const { container, unmount } = renderShell(client, {
      overlay_titlebar: true,
      material: "glass",
    });
    const win = container.querySelector(".win");
    expect(win?.getAttribute("data-material")).toBe("glass");
    expect(win?.getAttribute("data-overlay")).toBe("true");
    await waitFor(() =>
      expect(client.calls.some((call) => call.command === "set_glass_regions")).toBe(true),
    );
    const before = client.calls.filter((call) => call.command === "set_glass_regions").length;
    unmount();
    const after = client.calls.filter((call) => call.command === "set_glass_regions");
    expect(after.length).toBe(before + 1);
    expect(after.at(-1)?.request).toEqual({ regions: [] });
  });

  it("updates the native sidebar once per collapse without an intermediate glass reset", async () => {
    const client = new FakeClient();
    const bounds = vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.matches(".side") && !this.closest(".pane-collapsed")
        ? new DOMRect(8, 8, 280, 600)
        : new DOMRect();
    });
    const calls = () => client.calls.filter((call) => call.command === "set_glass_regions");
    try {
      renderShell(client, OVERLAY);
      await waitFor(() => expect(calls()).toHaveLength(1));
      fireEvent.click(screen.getByRole("button", { name: "Hide sidebar" }));
      await waitFor(() => expect(calls().at(-1)?.request).toEqual({ regions: [] }));
      fireEvent.click(screen.getByRole("button", { name: "Show sidebar" }));
      await waitFor(() => expect(calls().at(-1)?.request).toEqual(calls()[0]?.request));
      expect(calls()).toHaveLength(3);
    } finally {
      bounds.mockRestore();
      window.localStorage.clear();
    }
  });

  it("makes the whole menu bar popover a glass panel when glass is available", async () => {
    const client = new FakeClient();
    const { container } = render(
      <ClientContext.Provider value={client}>
        <TrayPopover
          snapshot={makeSnapshot()}
          chrome={{ overlay_titlebar: false, material: "glass" }}
          canMutate
          onOpen={vi.fn()}
          onAnswered={vi.fn()}
          onRefresh={vi.fn()}
        />
      </ClientContext.Provider>,
    );
    expect(container.querySelector(".pop")?.getAttribute("data-material")).toBe("glass");
    await waitFor(() =>
      expect(client.calls.some((call) => call.command === "set_glass_regions")).toBe(true),
    );
  });

  it("gives the macOS popover a shadowless transparent window with a gutter for the panel", async () => {
    const config = JSON.parse(await readFile(MACOS_CONFIG, "utf8")) as {
      app: { windows: Array<Record<string, unknown>> };
    };
    const popover = config.app.windows.find((window) => window.label === "popover");
    expect(popover).toBeDefined();
    expect(popover?.transparent).toBe(true);
    expect(popover?.decorations).toBe(false);
    expect(popover?.shadow).toBe(false);
    expect(popover?.width).toBe(380 + 12 + 12);
    expect(popover?.height).toBe(420 + 8 + 16);
  });

  it("insets only the glass popover and rounds its shadow; the solid popover stays flush", async () => {
    const css = await readFile(LAYOUT, "utf8");
    const canvas = rule(
      css,
      ':root:has(.pop[data-material="glass"]),\n:root:has(.pop[data-material="glass"]) body,\n:root:has(.pop[data-material="glass"]) #root,\n:root:has(.pop[data-material="glass"]) .app',
    );
    expect(canvas).toMatch(/background:\s*transparent\s*!important/);
    expect(canvas).toMatch(/border:\s*0/);
    expect(canvas).toMatch(/outline:\s*0/);
    const gutter = rule(css, ':root:has(.pop[data-material="glass"]) .app');
    expect(gutter).toMatch(/padding:\s*8px 12px 16px/);
    expect(gutter).toMatch(/box-sizing:\s*border-box/);
    const panel = rule(css, '.pop[data-material="glass"]');
    expect(panel).toMatch(/border-radius:\s*16px/);
    expect(panel).toMatch(/box-shadow:\s*0 10px 28px rgba\(0, 0, 0, 0\.36\), 0 2px 8px rgba\(0, 0, 0, 0\.22\)/);
    expect(rule(css, ':root[data-theme="light"] .pop[data-material="glass"]')).toMatch(/box-shadow:/);
    const solid = rule(css, ".pop");
    expect(solid).not.toMatch(/padding|border-radius|box-shadow/);
    expect(rule(css, ".app")).not.toMatch(/padding/);
  });

  it("reports the inset glass panel rect with its 16 px radius", async () => {
    const rect = { x: 12, y: 8, left: 12, top: 8, width: 380, height: 420, right: 392, bottom: 428 };
    const bounds = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockImplementation(function (this: HTMLElement) {
        return (this.classList.contains("pop") ? rect : { ...rect, width: 0, height: 0 }) as DOMRect;
      });
    const sheet = document.createElement("style");
    sheet.textContent = ".pop { border-top-left-radius: 16px; }";
    document.head.append(sheet);
    try {
      const client = new FakeClient();
      render(
        <ClientContext.Provider value={client}>
          <TrayPopover
            snapshot={makeSnapshot()}
            chrome={{ overlay_titlebar: false, material: "glass" }}
            canMutate
            onOpen={vi.fn()}
            onAnswered={vi.fn()}
            onRefresh={vi.fn()}
          />
        </ClientContext.Provider>,
      );
      await waitFor(() =>
        expect(client.calls.some((call) => call.command === "set_glass_regions")).toBe(true),
      );
      const sent = client.calls.filter((call) => call.command === "set_glass_regions").at(-1);
      expect((sent?.request as { regions: unknown[] }).regions).toEqual([
        { x: 12, y: 8, width: 380, height: 420, radius: 16, anchor: "fill" },
      ]);
    } finally {
      bounds.mockRestore();
      sheet.remove();
    }
  });
});

describe("window drag regions (Tauri 2.12.5 semantics)", () => {
  afterEach(() => {
    window.localStorage.clear();
  });

  it("ports the three modes: self only, deep and disabled", () => {
    const host = document.createElement("div");
    host.innerHTML = `
      <div id="self" data-tauri-drag-region><span id="self-child">a</span></div>
      <div id="true" data-tauri-drag-region="true"><span id="true-child">a</span></div>
      <div id="deep" data-tauri-drag-region="deep">
        <span id="deep-child">a</span>
        <button id="deep-button"><i id="deep-button-icon"></i></button>
        <button id="deep-drag-button" data-tauri-drag-region>b</button>
        <a id="deep-link">l</a>
        <span id="deep-tab" tabindex="0">t</span>
        <span id="deep-notab" tabindex="-1">t</span>
        <span id="deep-role" role="option">o</span>
        <span id="deep-edit" contenteditable="true">e</span>
        <div id="deep-off" data-tauri-drag-region="false"><span id="deep-off-child">x</span></div>
      </div>
      <div id="plain"><span id="plain-child">a</span></div>`;
    document.body.append(host);
    try {
      const at = (id: string) => drags(host.querySelector(`#${id}`));
      expect(at("self")).toBe(true);
      expect(at("self-child")).toBe(false);
      expect(at("true")).toBe(true);
      expect(at("true-child")).toBe(false);
      expect(at("deep")).toBe(true);
      expect(at("deep-child")).toBe(true);
      expect(at("deep-notab")).toBe(true);
      expect(at("deep-drag-button")).toBe(true);
      for (const id of ["deep-button", "deep-button-icon", "deep-link", "deep-tab", "deep-role", "deep-edit"]) {
        expect(at(id), id).toBe(false);
      }
      expect(at("deep-off")).toBe(false);
      expect(at("deep-off-child")).toBe(false);
      expect(at("plain")).toBe(false);
      expect(at("plain-child")).toBe(false);
    } finally {
      host.remove();
    }
  });

  it("drags from the whole toolbar, the breadcrumb and the sidebar top, never from a control", async () => {
    vi.useFakeTimers();
    try {
      const searchRef = createRef<HTMLInputElement>();
      const { container } = renderShell(new FakeClient(), OVERLAY, {
        selection: { kind: "project", id: "alpha" },
        filter: "alpha",
        searchRef,
      });
      const q = (selector: string) => container.querySelector(selector);
      expect(q(".win")?.getAttribute("data-overlay")).toBe("true");
      expect(q(".crumbs .crumb-home")?.textContent).toBe("Now");
      expect(q(".crumbs .crumb-here")).not.toBeNull();

      fireEvent.focus(searchRef.current!);
      await act(async () => {
        await vi.advanceTimersByTimeAsync(200);
      });
      expect(q(".search-wrap .search-panel")).not.toBeNull();

      const draggable = [
        ".toolbar",
        ".toolbar-lead",
        ".crumbs",
        ".crumb-sep",
        ".crumb-here",
        ".toolbar > div:last-child",
        ".side > .side-drag",
        ".wbody > .side-top-gutter",
      ];
      for (const selector of draggable) expect(drags(q(selector)), selector).toBe(true);

      const fixed = [
        ".toolbar .icon-btn.cap",
        ".toolbar .icon-btn.cap svg",
        ".crumb-home",
        ".search-wrap",
        ".search",
        ".search > svg",
        ".search input",
        ".search kbd",
        ".search-clear",
        ".search-panel",
        ".search-panel .sr-gh",
        ".search-panel .sr-row",
        ".search-panel .sr-title",
        ".pane-grip",
        ".side",
        ".side-scroll",
        ".side-nav",
        ".side-nav .side-home",
        ".side-nav .side-inbox",
        ".side-scroll .gh",
        ".side-scroll [data-row^='project:']",
        ".side-foot",
        ".main",
      ];
      for (const selector of fixed) expect(drags(q(selector)), selector).toBe(false);

      expect(q(".toolbar > div:last-child")?.childElementCount).toBe(0);
      expect(q(".side")?.firstElementChild).toBe(q(".side-drag"));
      expect(q(".side-drag")?.nextElementSibling).toBe(q(".side-scroll"));
      for (const selector of [".side-drag", ".side-top-gutter"]) {
        expect(q(selector)?.getAttribute("aria-hidden")).toBe("true");
        expect(q(selector)?.childElementCount).toBe(0);
      }
    } finally {
      vi.useRealTimers();
    }
  });

  it("gives the loading sidebar the same drag strip", () => {
    const { container } = renderShell(new FakeClient(), OVERLAY, { snapshot: null, phase: "loading" });
    const side = container.querySelector(".side");
    expect(screen.getByText("Loading…")).toBeInTheDocument();
    expect(side?.firstElementChild).toBe(container.querySelector(".side-drag"));
    expect(drags(container.querySelector(".side > .side-drag"))).toBe(true);
    expect(drags(container.querySelector(".wbody > .side-top-gutter"))).toBe(true);
    expect(drags(container.querySelector(".toolbar"))).toBe(true);
    expect(drags(container.querySelector(".side-scroll"))).toBe(false);
    expect(drags(container.querySelector(".side-scroll .skeleton"))).toBe(false);
  });

  it("keeps the toolbar draggable with the sidebar hidden, and drops the sidebar rim", () => {
    const { container } = renderShell(new FakeClient(), OVERLAY, { selection: { kind: "project", id: "alpha" } });
    fireEvent.click(screen.getByRole("button", { name: "Hide sidebar" }));
    expect(container.querySelector(".win")?.classList.contains("pane-collapsed")).toBe(true);
    expect(container.querySelector(".side-top-gutter")).toBeNull();
    expect(container.querySelector(".pane-grip")).toBeNull();
    for (const selector of [".toolbar", ".toolbar-lead", ".crumbs", ".crumb-sep", ".crumb-here", ".toolbar > div:last-child"]) {
      expect(drags(container.querySelector(selector)), selector).toBe(true);
    }
    for (const selector of [".toolbar .icon-btn.cap", ".crumb-home", ".search-wrap", ".search", ".search input"]) {
      expect(drags(container.querySelector(selector)), selector).toBe(false);
    }
    expect(screen.getByRole("button", { name: "Show sidebar" })).toBeInTheDocument();
  });

  it("shows the sidebar drag strip and rim only under an overlay title bar, 40px above the first row", async () => {
    const css = await readFile(LAYOUT, "utf8");
    expect(rule(css, ".side-drag,\n.side-top-gutter")).toMatch(/display:\s*none/);
    const strip = rule(css, '.win[data-overlay="true"] .side-drag');
    expect(strip).toMatch(/display:\s*block/);
    expect(strip).toMatch(/flex:\s*none/);
    expect(strip).not.toMatch(/background|border/);
    const px = (declarations: string, property: string) =>
      Number(declarations.match(new RegExp(`(?:^|[;\\s])${property}:\\s*(\\d+)px`))?.[1]);
    const scroll = rule(css, '.win[data-overlay="true"] .side-scroll');
    expect(px(strip, "height") + px(scroll, "padding-top")).toBe(40);
    expect(px(scroll, "padding-top")).toBeGreaterThanOrEqual(4);
    const rim = rule(css, '.win[data-overlay="true"] .side-top-gutter');
    expect(rim).toMatch(/position:\s*absolute/);
    expect(rim).toMatch(/top:\s*0/);
    expect(rim).toMatch(/left:\s*0/);
    expect(rim).toMatch(/width:\s*calc\(var\(--pane\) - 1px\)/);
    expect(rule(css, ".pane-grip")).toMatch(/left:\s*calc\(var\(--pane\) - 1px\)/);
    expect(rule(css, ".side")).toMatch(/margin:\s*8px 0 8px 8px/);
    expect(px(rim, "height")).toBe(9);
    expect(rim).not.toMatch(/background|border/);
  });

  it("never selects breadcrumb text while the window drags from it", async () => {
    const css = await readFile(UX_STATUS, "utf8");
    for (const selector of [".toolbar-lead", ".crumbs"]) {
      const declarations = rule(css, selector);
      expect(declarations, selector).toMatch(/(?:^|[;\s])user-select:\s*none/);
      expect(declarations, selector).toMatch(/-webkit-user-select:\s*none/);
    }
  });

  it("keeps the top overlay drag strip active in viewer overlays and drags MediaViewer from its header", async () => {
    const css = await readFile(LAYOUT, "utf8");
    expect(rule(css, ".overlay-drag")).toMatch(/display:\s*none/);
    const overlayDrag = rule(css, ':root[data-overlay="true"] .overlay-drag');
    expect(overlayDrag).toMatch(/display:\s*block/);
    expect(overlayDrag).toMatch(/position:\s*absolute/);
    expect(overlayDrag).toMatch(/height:\s*40px/);

    const client = new FakeClient();
    render(
      <ClientContext.Provider value={client}>
        <MediaViewer
          project="alpha"
          items={[{ kind: "image", title: "Demo shot", blob: undefined }]}
          start={0}
          onClose={vi.fn()}
        />
      </ClientContext.Provider>,
    );
    const header = document.body.querySelector(".mv-h");
    expect(drags(header)).toBe(true);
    expect(drags(header?.querySelector("h3"))).toBe(true);
    expect(drags(header?.querySelector(".mv-btn"))).toBe(false);
  });
});
