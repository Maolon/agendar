import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { ProjectState } from "../api/types";
import { seedAgentsFixture } from "../dev/fixtureAgents";
import { Project } from "../views/Project";
import {
  buildAgentsTable,
  findRow,
  formatUsd,
  priceChart,
  ratios,
  ulidMs,
  visibleRows,
  windowData,
  type AgentRow,
} from "../state/agentsAnalytics";
import { FakeClient, makeProject, makeSnapshot, projectProps } from "./fixtures";

const ANCHOR = "2026-11-27T15:06:00.000Z";

function seeded(full: boolean): ProjectState {
  const project = makeProject("alpha", {
    summary: { ...makeProject("alpha").summary, title: "Agendar", active_agents: 2 },
  });
  seedAgentsFixture(project, ANCHOR, full);
  return project;
}

function table(full: boolean, win: "24h" | "7d" | "30d" = "7d") {
  const project = seeded(full);
  const wd = windowData(project.stats?.analytics, project.stats?.tokens, win, ANCHOR);
  return { project, wd, table: buildAgentsTable(project, wd) };
}

function flat(rows: readonly AgentRow[]): AgentRow[] {
  return rows.flatMap((r) => [r, ...flat(r.children)]);
}

const sumPrice = (rows: readonly AgentRow[]) => rows.reduce((sum, r) => sum + (r.usage?.price ?? 0), 0);

const treePrice = (rows: readonly AgentRow[]): number =>
  rows.reduce((sum, r) => sum + (r.usage?.price ?? 0) + (r.session ? treePrice(r.children) : 0), 0);

describe("agents tree", () => {
  it("groups by harness today: sessions under one agent row, quiet ones folded, tokens per harness only", () => {
    const { wd, table: t } = table(false);
    expect(t.links).toBe(false);
    expect(t.perSession).toBe(false);
    const agy = t.rows.find((r) => r.id === "h:agy")!;
    expect(agy.kind).toBe("agent");
    expect(agy.sessionCount).toBe(8);
    expect(agy.steps).toBe(10);
    expect(agy.children.map((c) => c.kind)).toEqual(["session", "session", "rest"]);
    expect(agy.children[2]!.sessionCount).toBe(6);
    expect(flat(t.rows).every((r) => r.role === undefined)).toBe(true);
    expect(agy.children.every((c) => c.usage === undefined)).toBe(true);
    const agyModels = wd.models.filter((m) => m.harness === "agy");
    expect(agy.usage?.price).toBeCloseTo(agyModels.reduce((s, m) => s + (m.price?.total ?? 0), 0), 6);
    expect(sumPrice(t.rows)).toBeCloseTo(wd.price!.mix.total, 6);
    const pi = t.rows.find((r) => r.harness === "pi")!;
    expect(pi.sessionCount).toBe(0);
    expect(pi.usage?.price).toBeUndefined();
  });

  it("nests workers under their orchestrator and fills session columns when the later slices' fields are present", () => {
    const { wd, table: t } = table(true);
    expect(t.links).toBe(true);
    expect(t.perSession).toBe(true);
    const orch = t.rows.find((r) => r.role === "orchestrator")!;
    expect(orch.state).toBe("working");
    expect(orch.now.kind).toBe("step");
    expect(orch.children).toHaveLength(1);
    expect(orch.children[0]!.role).toBe("worker");
    expect(orch.children[0]!.noStep).toBe(true);
    expect(orch.models[0]).toBe("claude-opus-5-5");
    const agy = t.rows.find((r) => r.id === "h:agy")!;
    expect(agy.children.every((c) => c.usage !== undefined)).toBe(true);
    expect(agy.usage?.price).toBeCloseTo(sumPrice(agy.children), 6);
    const pi = t.rows.find((r) => r.harness === "pi")!;
    expect(pi.unsessioned).toBe(true);
    expect(treePrice(t.rows)).toBeCloseTo(wd.price!.mix.total, 6);
  });

  it("opens orchestrators and the costliest agent by default, and walks only open rows", () => {
    const { table: t } = table(true);
    const open = new Set<string>();
    expect(visibleRows(t.rows, open)).toHaveLength(t.rows.length);
    open.add("h:agy");
    const shown = visibleRows(t.rows, open);
    expect(shown.length).toBe(t.rows.length + findRow(t.rows, "h:agy")!.children.length);
  });

  it("adds the footer rows: project total, not in any project, no price", () => {
    const { wd, table: t } = table(false);
    expect(t.total.steps).toBe(wd.finished.length);
    expect(t.total.usage?.price).toBeCloseTo(wd.price!.mix.total, 6);
    expect(t.total.perStep).toBeCloseTo(wd.price!.mix.total / wd.finished.length, 6);
    expect(t.unattributed?.host).toBe("h-01h0000000000000000004desk");
    expect(t.unattributed?.usage.price).toBeGreaterThan(0);
    expect(t.unattributed?.models[0]).toBe("claude-opus-5-5");
    expect(t.noPrice?.models).toEqual(["glm-5.4"]);
    expect(t.noPrice?.harnesses).toEqual(["pi"]);

    const bare = seeded(false);
    const analytics = bare.stats!.analytics!;
    delete analytics.unattributed_7d;
    analytics.token_models_7d = analytics.token_models_7d!.filter((m) => m.price);
    const t2 = buildAgentsTable(bare, windowData(analytics, undefined, "7d", ANCHOR));
    expect(t2.unattributed).toBeUndefined();
    expect(t2.noPrice).toBeUndefined();
  });

  it("switches windows: each picks its own models, price, steps and waits", () => {
    const day = table(false, "24h");
    const week = table(false, "7d");
    const month = table(false, "30d");
    expect(day.wd.price).toBe(day.project.stats!.analytics!.price_24h);
    expect(month.wd.price).toBe(month.project.stats!.analytics!.price_30d);
    expect(day.wd.finished).toHaveLength(0);
    expect(week.wd.finished).toHaveLength(13);
    expect(month.wd.finished).toHaveLength(15);
    expect(month.wd.price!.mix.total).toBeGreaterThan(week.wd.price!.mix.total);
    expect(month.table.rows.find((r) => r.id === "h:agy")!.sessionCount).toBe(9);
  });

  it("charts price by day with finished steps under the bars, summing to the window price", () => {
    const { wd } = table(false, "7d");
    const chart = priceChart(wd);
    expect(chart.buckets).toHaveLength(7);
    expect(chart.series).toEqual(["agy", "claude_code"]);
    expect(chart.total).toBeCloseTo(wd.price!.mix.total, 6);
    expect(chart.buckets.reduce((s, b) => s + b.finished, 0)).toBe(13);
    const hours = priceChart(windowData(seeded(false).stats!.analytics, undefined, "24h", ANCHOR));
    expect(hours.buckets).toHaveLength(24);
  });

  it("computes the ratio strip, with price outside steps only when sessions carry usage", () => {
    const base = table(false);
    const r = ratios(base.project, base.wd, base.table);
    expect(r.perAccepted?.accepted).toBe(7);
    expect(r.sentBack).toEqual({ sentBack: 1, reviewed: 8, pending: 1 });
    expect(r.outsideSteps).toBeUndefined();
    expect(r.cacheRead?.share).toBeGreaterThan(0.9);
    expect(r.parallel?.peak).toBeGreaterThanOrEqual(1);
    const full = table(true);
    expect(ratios(full.project, full.wd, full.table).outsideSteps?.sessions).toBeGreaterThan(0);
  });

  it("reads review times from ULIDs and formats prices tersely", () => {
    expect(ulidMs("01M8F9ZQK47M1GBXE138240001")).toBeGreaterThan(Date.parse("2025-01-01"));
    expect(ulidMs("not-a-ulid")).toBe(0);
    expect(formatUsd(0.004)).toBe("<$0.01");
    expect(formatUsd(4.267)).toBe("$4.27");
    expect(formatUsd(2045.74)).toBe("$2,046");
  });
});

describe("Agents tab", () => {
  function renderTab(full: boolean) {
    const project = seeded(full);
    const baseSnap = makeSnapshot();
    const snapshot = { ...baseSnap, state: { ...baseSnap.state, evaluated_at: ANCHOR, projects: { alpha: project } } };
    const client = new FakeClient(snapshot);
    const onSelectNode = vi.fn();
    render(
      <ClientContext.Provider value={client}>
        <Project {...projectProps(project, client)} snapshot={snapshot} anchor={ANCHOR} onSelectNode={onSelectNode} />
      </ClientContext.Provider>,
    );
    return { project, onSelectNode };
  }

  async function openTab(full: boolean) {
    const user = userEvent.setup();
    const out = renderTab(full);
    await user.click(screen.getByRole("tab", { name: "Agents" }));
    return { user, view: screen.getByTestId("agents-tab-view"), ...out };
  }

  it("opens on 7 days with the four header numbers and switches window", async () => {
    const { user, view, project } = await openTab(false);
    expect(within(view).getByRole("button", { name: "7 days" })).toHaveAttribute("aria-pressed", "true");
    expect(view).toHaveAttribute("data-mode", "execution");
    await user.click(within(view).getByRole("button", {name: "Usage"}));
    expect(view).toHaveAttribute("data-mode", "usage");
    expect(view).toHaveTextContent("Equivalent API prices are estimates");
    const price = screen.getByTestId("agents-header-price");
    const a = project.stats!.analytics!;
    expect(price).toHaveTextContent(`≈ ${formatUsd(a.price_7d!.mix.total)} API price`);
    expect(screen.getByTestId("agents-header")).toHaveTextContent("13 finished · 7 accepted · 1 sent back");
    await user.click(within(view).getByRole("button", { name: "30 days" }));
    expect(price).toHaveTextContent(`≈ ${formatUsd(a.price_30d!.mix.total)} API price`);
    await user.click(within(view).getByRole("button", { name: "24 hours" }));
    expect(price).toHaveTextContent(`≈ ${formatUsd(a.price_24h!.mix.total)} API price`);
    expect(view).toHaveTextContent("No step finished in this window.");
  });

  it("shows dashes, not zeros, where session data is absent; and the footer rows", async () => {
    const { view } = await openTab(false);
    const tree = screen.getByTestId("agents-tree");
    const page = within(tree)
      .getAllByRole("row")
      .find((r) => r.textContent?.includes("session PAGE"))!;
    expect(page.querySelector(".c-new")).toHaveTextContent("—");
    expect(page.querySelector(".c-price")).toHaveTextContent("—");
    expect(screen.getByTestId("agents-foot-total")).toHaveTextContent("Agendar");
    expect(screen.getByTestId("agents-foot-unattributed")).toHaveTextContent("Not in any project · desk");
    expect(screen.getByTestId("agents-foot-no-price")).toHaveTextContent("glm-5.4");
    expect(view).toHaveTextContent("equivalent API price, not spend");
    expect(view.textContent?.replace("not spend", "")).not.toMatch(/\bcost|spend|bill/i);
    expect(screen.getByTestId("agents-sources")).toHaveTextContent("Prices LiteLLM 2026-12-04 · 1 by alias · 1 without a price");
    expect(view).not.toHaveTextContent("orchestrator");
  });

  it("fills session columns and roles when present", async () => {
    await openTab(true);
    const tree = screen.getByTestId("agents-tree");
    expect(tree).toHaveTextContent("orchestrator");
    expect(tree).toHaveTextContent("worker");
    const page = within(tree)
      .getAllByRole("row")
      .find((r) => r.textContent?.includes("session PAGE"))!;
    expect(page.querySelector(".c-price")?.textContent).toMatch(/^\$\d/);
    expect(screen.getByTestId("agents-ratios")).toHaveTextContent("price outside steps");
  });

  it("drills agent → session → step, steps back by breadcrumb, and Esc closes the sheet first", async () => {
    const { user, onSelectNode } = await openTab(true);
    const tree = screen.getByTestId("agents-tree");
    await user.click(within(tree).getAllByRole("row").find((r) => r.textContent?.startsWith("Antigravity"))!);
    let sheet = screen.getByTestId("agents-drill");
    expect(within(sheet).getByTestId("agents-drill-crumb")).toHaveTextContent(/^Antigravity$/);
    expect(sheet).toHaveTextContent("Sessions");

    await user.click(within(sheet).getAllByRole("row").find((r) => r.textContent?.includes("session 8R2M"))!);
    sheet = screen.getByTestId("agents-drill");
    expect(within(sheet).getByTestId("agents-drill-crumb")).toHaveTextContent("Antigravity › session 8R2M");
    expect(sheet).toHaveTextContent("no parent");

    await user.click(within(sheet).getAllByRole("row").find((r) => r.textContent?.includes("type-scale"))!);
    sheet = screen.getByTestId("agents-drill");
    expect(within(sheet).getByTestId("agents-drill-crumb")).toHaveTextContent(
      "Antigravity › session 8R2M › reader/type-scale",
    );
    expect(sheet).toHaveTextContent("Type scale");
    expect(sheet).toHaveTextContent("estimate 2–4 h");
    expect(sheet).toHaveTextContent("waiting on you 28 min");
    expect(within(sheet).getByTestId("agents-drill-band").children).toHaveLength(1);
    expect(sheet).toHaveTextContent("Rate / 1M");

    await user.click(within(sheet).getByRole("button", { name: "session 8R2M" }));
    expect(within(screen.getByTestId("agents-drill")).getByTestId("agents-drill-crumb")).toHaveTextContent(
      /session 8R2M$/,
    );

    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByTestId("agents-drill")).toBeNull();
    expect(screen.getByTestId("agents-tab-view")).toBeInTheDocument();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByTestId("agents-tab-view")).toBeNull();
    expect(onSelectNode).not.toHaveBeenCalled();
  });

  it("leaves out step sections without data and opens the step on Radar", async () => {
    const { user, onSelectNode } = await openTab(false);
    const steps = screen.getByTestId("agents-steps");
    await user.click(within(steps).getAllByRole("row").find((r) => r.textContent?.includes("type-scale"))!);
    const sheet = screen.getByTestId("agents-drill");
    expect(sheet).not.toHaveTextContent("Rate / 1M");
    expect(sheet).not.toHaveTextContent("no parent");
    await user.click(within(sheet).getByRole("button", { name: "Open step" }));
    expect(onSelectNode).toHaveBeenCalledWith("feature:reader/type-scale");
  });
});
