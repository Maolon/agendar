import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { AgendarClient } from "../api/client";
import { ClientContext } from "../api/store";
import type { ProjectState, Snapshot } from "../api/types";
import { MailboxView } from "../views/MailboxView";

function makeProject(slug: string, title: string): ProjectState {
  return {
    summary: {
      slug,
      title,
      goal: "",
      glyph: "radar",
      archived: false,
      needs_you: 0,
      doing: 0,
      done: 0,
      total: 0,
      health: "quiet",
      mail_open: 0,
      mail_unread_replies: 0,
      mail_waiting_agent: 0,
    },
    features: {},
    decisions: {},
    receipts: {},
    deliveries: {},
    reports: [],
    mail: {},
    sessions: {},
    activity: [],
    rules: [],
    tags: [],
  } as unknown as ProjectState;
}

function makeSnapshot(names: [string, string][]): Snapshot {
  const projects: Record<string, ProjectState> = {};
  for (const [slug, title] of names) projects[slug] = makeProject(slug, title);
  return {
    state: {
      evaluated_at: "2026-11-29T22:00:00.000Z",
      projects,
    },
    local: { vault_id: "v-fixture" },
  } as unknown as Snapshot;
}

describe("AllThreads channel pill strip overflow & scrolling", () => {
  it("renders all 7+ channels including Thready, shows scroll arrows on overflow, and scrolls on wheel/click", () => {
    const snapshot = makeSnapshot([
      ["agendar", "Agendar"],
      ["ap-browser", "AP Browser Connect"],
      ["ark", "Ark — AP Agent Team"],
      ["daily", "Daily"],
      ["lantern", "Lantern"],
      ["pafp", "PAFP — Personal Agent Fabric Protocol"],
      ["thready", "Thready"],
    ]);
    const fakeClient = {} as unknown as AgendarClient;

    render(
      <ClientContext.Provider value={fakeClient}>
        <MailboxView
          snapshot={snapshot}
          selection={{ kind: "inbox" }}
          canMutate
          onNavigate={vi.fn()}
          onOpenProject={vi.fn()}
          onOpenStep={vi.fn()}
          onRefresh={vi.fn()}
        />
      </ClientContext.Provider>,
    );

    const threadyBtn = screen.getByRole("button", { name: "# Thready" });
    expect(threadyBtn).toBeInTheDocument();
    expect(threadyBtn).toHaveAttribute("title", "Thready");
    const pafpBtn = screen.getByRole("button", { name: /# PAFP/ });
    expect(pafpBtn).toHaveAttribute("title", "PAFP — Personal Agent Fabric Protocol");
    expect(pafpBtn.querySelector(".all-chan-lbl")).not.toBeNull();

    const strip = screen.getByRole("group", { name: "Channels" });
    let scrollLeft = 0;
    Object.defineProperty(strip, "clientWidth", { value: 600, configurable: true });
    Object.defineProperty(strip, "scrollWidth", { value: 1100, configurable: true });
    Object.defineProperty(strip, "scrollLeft", {
      get: () => scrollLeft,
      set: (v: number) => {
        scrollLeft = Math.max(0, Math.min(500, v));
      },
      configurable: true,
    });
    strip.scrollBy = vi.fn((opts?: ScrollToOptions | number) => {
      const dx = typeof opts === "number" ? opts : (opts?.left ?? 0);
      scrollLeft = Math.max(0, Math.min(500, scrollLeft + dx));
    }) as unknown as typeof strip.scrollBy;

    fireEvent.scroll(strip);
    const rightArrow = screen.getByRole("button", { name: "Scroll channels right" });
    expect(rightArrow).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Scroll channels left" })).toBeNull();

    fireEvent.click(rightArrow);
    expect(scrollLeft).toBe(240);
    expect(screen.getByRole("button", { name: "Scroll channels left" })).toBeInTheDocument();

    fireEvent.wheel(strip, { deltaY: 100, deltaX: 0 });
    expect(scrollLeft).toBe(340);
  });
});
