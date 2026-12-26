import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { ActivityItem, FeatureState, PulseEvidence } from "../api/types";
import { nowDock, Timeline } from "../components/NowCards";
import { makeProject, ulid } from "./fixtures";

const at = (hour: number, minute = 0) => new Date(2026, 1, 10, hour, minute).toISOString();
const ATTEMPT = ulid(700);
const SMOKE: PulseEvidence = { kind: "check", label: "Smoke test", passed: true };

function step(overrides: Partial<FeatureState> = {}, paused = false): FeatureState {
  const base = makeProject("alpha").features["core/one"]!;
  return {
    ...base,
    node: "m1/fix",
    progress: "doing",
    liveness: "live",
    attempt: ATTEMPT,
    eta: {
      agent_range: { min_s: 3600, max_s: 7200 },
      anchor: at(14),
      paused_s: 0,
      agent_finish: { earliest: at(15), latest: at(16) },
      late_by_s: 0,
      paused,
    },
    ...overrides,
  };
}

function pulse(ts: string, message: string, evidence?: PulseEvidence[]): ActivityItem {
  return {
    ts,
    actor: "Claude Code",
    actor_kind: "agent",
    icon: "radio",
    text: message,
    msg: { key: "act.pulse", args: { actor: { t: "text", v: "Claude Code" }, message: { t: "text", v: message } } },
    node: "m1/fix",
    attempt: ATTEMPT,
    count: 1,
    ...(evidence ? { evidence } : {}),
  };
}

function renderRail(now: string, feature = step(), items: ActivityItem[] = []) {
  const view = render(<Timeline feature={feature} anchor={now} items={items} />);
  const one = (selector: string) => view.container.querySelector<HTMLElement>(selector);
  const box = (selector: string) => {
    const node = one(selector);
    return node ? [node.style.left, node.style.width].map((value) => (value ? parseFloat(value).toFixed(2) : "")) : null;
  };
  return { one, box, root: one(".ntl")!, now: one(".ntl-now")!, track: one(".ntl-track")! };
}

describe("Now: the rail's three regions", () => {
  it("ahead of the window: spent time up to now, bare rail, then the hatched window", () => {
    const { root, box, one, now, track } = renderRail(at(14, 30));
    expect(root.dataset.phase).toBe("ahead");
    expect(one(".ntl-elapsed")!.style.width).toBe("25%");
    expect(box(".ntl-win")).toEqual(["50.00", "50.00"]);
    expect(box(".ntl-bracket")).toEqual(["50.00", "50.00"]);
    expect(one(".ntl-elapsed-win")).toBeNull();
    expect(one(".ntl-over")).toBeNull();
    expect(now.style.left).toBe("25%");
    expect(now.className).toBe("ntl-now");
    expect(track.getAttribute("role")).toBe("img");
    expect(track.getAttribute("aria-label")).toMatch(/^Started .* Expected to finish between .* Now .* On track/);
    expect(one(".ntl-bracket")!.getAttribute("aria-hidden")).toBe("true");
    expect(now.getAttribute("aria-hidden")).toBe("true");
    expect(track.contains(now)).toBe(false);
  });

  it("inside the window: spent time runs into it and the rest of it stays open", () => {
    const { root, box, one, now } = renderRail(at(15, 30));
    expect(root.dataset.phase).toBe("inside");
    expect(one(".ntl-elapsed")!.style.width).toBe("75%");
    expect(box(".ntl-win")).toEqual(["50.00", "50.00"]);
    expect(box(".ntl-elapsed-win")).toEqual(["50.00", "25.00"]);
    expect(one(".ntl-over")).toBeNull();
    expect(now.classList.contains("late")).toBe(false);
    expect(one(".ntl-win-label")!.textContent).toMatch(/by ~/);
  });

  it("late: spent time ends at the window and the overrun runs to now", () => {
    const { root, box, one, now } = renderRail(at(17));
    expect(root.dataset.phase).toBe("late");
    expect(parseFloat(one(".ntl-elapsed")!.style.width).toFixed(2)).toBe("66.67");
    expect(box(".ntl-win")).toEqual(["33.33", "33.33"]);
    expect(box(".ntl-elapsed-win")).toEqual(["33.33", "33.33"]);
    expect(box(".ntl-over")).toEqual(["66.67", "33.33"]);
    expect(now.style.left).toBe("100%");
    expect(now.classList.contains("late")).toBe(true);
    expect(now.classList.contains("flush-end")).toBe(true);
    expect(one(".ntl-status")!.classList.contains("late")).toBe(true);
  });

  it("on hold: its own phase, with no window claim in the spent time", () => {
    const { root, one, now } = renderRail(at(14, 30), step({}, true));
    expect(root.dataset.phase).toBe("paused");
    expect(one(".ntl-elapsed")!.style.width).toBe("25%");
    expect(one(".ntl-over")).toBeNull();
    expect(now.classList.contains("late")).toBe(false);
    expect(one(".ntl-status")!.textContent).toBe("On hold while it waits on you");
  });

  it("unattended past the window: no overrun and no late claim", () => {
    const { root, one, now } = renderRail(at(17), step({ liveness: "lost" }));
    expect(root.dataset.phase).toBe("stopped");
    expect(one(".ntl-elapsed")!.style.width).toBe("100%");
    expect(one(".ntl-over")).toBeNull();
    expect(now.classList.contains("late")).toBe(false);
    expect(one(".ntl-status")!.classList.contains("late")).toBe(false);
  });

  it("a just-started step: an empty rail with the caret flush at its start", () => {
    const { root, one, now } = renderRail(at(14));
    expect(root.dataset.phase).toBe("ahead");
    expect(one(".ntl-elapsed")!.style.width).toBe("0%");
    expect(now.style.left).toBe("0%");
    expect(now.classList.contains("flush-start")).toBe(true);
  });

  it("lines the window label up with the window's nearer edge", () => {
    expect(renderRail(at(14, 30)).one(".ntl-win-label")!.style.right).toBe("0%");
    const label = renderRail(at(20)).one(".ntl-win-label")!;
    expect(parseFloat(label.style.left).toFixed(2)).toBe("16.67");
    expect(label.style.right).toBe("");
  });
});

describe("Now: the caret and a mark never share a spot", () => {
  it("steps the caret down under a checkpoint that lands at now", () => {
    const { now, one } = renderRail(at(15), step(), [pulse(at(14, 59), "Smoke green", [SMOKE])]);
    expect(now.classList.contains("docked")).toBe(true);
    expect(now.classList.contains("dot")).toBe(false);
    expect(parseFloat(one(".ntl-mark")!.style.left).toFixed(2)).toBe("49.17");
    expect(now.style.left).toBe("50%");
  });

  it("steps it down less under a plain pulse dot", () => {
    const { now } = renderRail(at(15), step(), [pulse(at(15), "Halfway")]);
    expect(now.classList.contains("docked")).toBe(true);
    expect(now.classList.contains("dot")).toBe(true);
  });

  it("leaves the caret on the rail when the latest mark is well behind now", () => {
    const { now } = renderRail(at(15), step(), [pulse(at(14, 20), "Reading", [SMOKE])]);
    expect(now.classList.contains("docked")).toBe(false);
  });

  it("decides by drawn pixels once the rail is measured", () => {
    const dot = [{ at: 48, glyph: false }];
    expect(nowDock(50, dot)).toBe("dot");
    expect(nowDock(50, dot, 800)).toBeUndefined();
    expect(nowDock(50, dot, 300)).toBe("dot");
    expect(nowDock(50, [{ at: 49, glyph: true }], 800)).toBe("glyph");
    expect(nowDock(50, [...dot, { at: 50.5, glyph: true }], 300)).toBe("glyph");
    expect(nowDock(100, [{ at: 97, glyph: true }], 300)).toBe("glyph");
    expect(nowDock(100, [{ at: 90, glyph: true }], 300)).toBeUndefined();
    expect(nowDock(50, [])).toBeUndefined();
  });

  it("gives each mark its rail position for the tip's sliding anchor", () => {
    const { one } = renderRail(at(15), step(), [pulse(at(14, 50), "Deployed", [SMOKE])]);
    expect(one(".ntl-mark")!.style.getPropertyValue("--ntl-at")).toBe("41.67");
  });
});
