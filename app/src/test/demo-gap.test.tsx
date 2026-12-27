import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { FeatureState, ProjectState } from "../api/types";
import { DemoGapNote } from "../components/DemoGapNote";
import { Sidebar } from "../components/Sidebar";
import { translator } from "../i18n";
import { demoGap, demoGapLine } from "../state/demoGap";
import { makeDelivery, makeProject, makeSnapshot } from "./fixtures";

const at = (n: number) => `01J${n}${"0".repeat(22)}`;

function gapProject(gapS: number, steps: Partial<FeatureState>[], named?: number): ProjectState {
  const project = makeProject("alpha");
  const base = project.features["core/one"]!;
  project.features = Object.fromEntries(
    steps.map((step, index) => {
      const node = `core/s${index}`;
      return [node, { ...base, node, ...step }];
    }),
  );
  project.summary.budget = {
    ...project.summary.budget,
    demo_gap_s: gapS,
    ...(named === undefined ? {} : { demo_gap_node: `core/s${named}` }),
  };
  project.deliveries = {};
  return project;
}

const LINE =
  "No verifiable checkpoint for 5h (limit 4h): Search index has been running without proof or a reviewable output yet. Clears with the next reviewable delivery.";

describe("proof budget, said in full", () => {
  it("names the step the core records and what clears it, without the CLI", () => {
    const project = gapProject(
      18_000,
      [
        { title: "Importer", progress: "doing", attempt: at(1) },
        { title: "Search index", progress: "doing", attempt: at(2) },
        { title: "Later", progress: "planned" },
      ],
      1,
    );
    const gap = demoGap(project)!;
    expect(gap.over).toBe(true);
    expect(gap.steps.map((step) => step.title)).toEqual(["Search index", "Importer"]);
    expect(demoGapLine(gap)).toBe(
      "No verifiable checkpoint for 5h (limit 4h): Search index and 1 more have been running without proof or a reviewable output yet. Clears with the next reviewable delivery.",
    );
    expect(demoGapLine(gap)).not.toMatch(/No demo|agendar deliver/);
  });

  it("says a review clears it when everything in flight is delivered", () => {
    const project = gapProject(18_000, [{ title: "Search index", progress: "done", attempt: at(1) }]);
    const delivery = makeDelivery({ node: "core/s0" });
    project.deliveries = { [delivery.id]: delivery };
    expect(demoGapLine(demoGap(project)!)).toBe(
      "No verifiable checkpoint for 5h (limit 4h): Search index waits for your review. Clears when you review.",
    );
  });

  it("is silent with nothing in flight, and not over below the limit", () => {
    expect(demoGap(gapProject(0, []))).toBeNull();
    expect(demoGap(gapProject(3_600, [{ title: "A", progress: "doing" }], 0))!.over).toBe(false);
  });

  it("ignores abandoned, lost and dormant steps", () => {
    const zombies = gapProject(
      150_000,
      [
        {
          title: "Abandoned",
          progress: "doing",
          claim: { state: "free", since: "2026-02-08T10:00:00.000Z", last_word: "2026-02-08T10:00:00.000Z" },
        },
        { title: "Lost", progress: "doing", liveness: "lost" },
        { title: "Dormant", progress: "doing", dormant: true },
      ],
      0,
    );
    expect(demoGap(zombies)).toBeNull();
    const { unmount } = render(<DemoGapNote project={zombies} />);
    expect(screen.queryByRole("note")).toBeNull();
    unmount();
    const mixed = gapProject(
      18_000,
      [
        { title: "Lost", progress: "doing", liveness: "lost" },
        { title: "Live", progress: "doing", liveness: "live" },
      ],
      0,
    );
    const gap = demoGap(mixed)!;
    expect(gap.review).toBe(false);
    expect(gap.steps.map((step) => step.title)).toEqual([]);
  });

  it("names no step when the core records none", () => {
    const gap = demoGap(gapProject(18_000, [{ title: "A", progress: "doing", attempt: at(1) }]))!;
    expect(gap.steps).toEqual([]);
    expect(demoGapLine(gap)).toBe(
      "No verifiable checkpoint for 5h (limit 4h). Clears with the next reviewable delivery.",
    );
  });

  it("renders the core's reason with the step it names", () => {
    const args = { gap: "5h", limit: "4h", step: "Search index" };
    expect(translator("en")("budget.demo_gap", args)).toBe(
      "No verifiable checkpoint for 5h (limit 4h): Search index has been running without proof or a reviewable output yet.",
    );
    expect(translator("zh-Hans")("budget.demo_gap", args)).toBe(
      "已持续 5h 无进展证据（上限 4h）：“Search index” 仍在运行，尚未产出可核验的中间证据或交付。",
    );
    expect(translator("zh-Hant")("budget.demo_gap", args)).toBe(
      "已持續 5h 無進展證據（上限 4h）：「Search index」仍在執行，尚未產出可核驗的中間證據或交付。",
    );
    expect(translator("en")("budget.demo_gap.no_step", args)).toBe("No verifiable checkpoint for 5h (limit 4h).");
  });

  it("words every language without No demo, and keeps the command for the tooltip", () => {
    const hans = translator("zh-Hans");
    const hant = translator("zh-Hant");
    expect(hans("gap.what", { d: "5小时", limit: "4小时" })).toBe("已持续 5小时 无进展证据（上限 4小时）");
    expect(hant("gap.what", { d: "5小時", limit: "4小時" })).toBe("已持續 5小時 無進展證據（上限 4小時）");
    expect(hans("gap.doing.one", { x: "A" })).toBe("“A” 仍在运行，尚未产出可核验的中间证据或交付");
    expect(hant("gap.doing.one", { x: "A" })).toBe("「A」仍在執行，尚未產出可核驗的中間證據或交付");
    expect(hans("variance.no_demo")).toBe("未验证");
    expect(hant("variance.no_demo")).toBe("未驗證");
    expect(translator("en")("variance.no_demo")).toBe("Unverified");
    for (const lang of ["zh-Hans", "zh-Hant"] as const) {
      expect(translator(lang)("gap.clear.deliver")).not.toContain("agendar deliver");
      expect(translator(lang)("gap.hint", { cmd: "agendar deliver" })).toContain("agendar deliver");
    }
  });

  it("puts one line under the project header only while over the limit", () => {
    const over = gapProject(18_000, [{ title: "Search index", progress: "doing", attempt: at(1) }], 0);
    const { unmount } = render(<DemoGapNote project={over} />);
    const note = screen.getByRole("note");
    expect(note).toHaveTextContent(LINE);
    expect(note.querySelector("b")).toHaveTextContent("No verifiable checkpoint for 5h (limit 4h)");
    expect(note.querySelector("code")).toBeNull();
    expect(note).toHaveAttribute("title", "Agents clear this by running agendar deliver.");
    unmount();
    render(<DemoGapNote project={gapProject(3_600, [{ title: "A", progress: "doing" }], 0)} />);
    expect(screen.queryByRole("note")).toBeNull();
  });

  it("explains the sidebar's unverified note on hover and to a screen reader", () => {
    const project = gapProject(18_000, [{ title: "Search index", progress: "doing", attempt: at(1) }], 0);
    project.summary.variance = "no_demo";
    project.needs_you = [];
    const snapshot = makeSnapshot();
    snapshot.state.projects = { alpha: project };
    snapshot.needs = [];
    render(
      <Sidebar snapshot={snapshot} selection={null} quietOpen={false} onSelect={vi.fn()} onToggleQuiet={vi.fn()} />,
    );
    expect(screen.getByText("4h+ unverified")).toHaveAttribute("title", LINE);
    expect(screen.queryByText("No demo")).toBeNull();
    expect(document.querySelector("[data-row='project:alpha']")).toHaveAttribute("aria-description", LINE);
  });

  it("raises no unverified note in the sidebar for a project of zombies", () => {
    const project = gapProject(150_000, [{ title: "Gone", progress: "doing", liveness: "lost" }], 0);
    project.summary.variance = "no_demo";
    project.needs_you = [];
    const snapshot = makeSnapshot();
    snapshot.state.projects = { alpha: project };
    snapshot.needs = [];
    render(
      <Sidebar snapshot={snapshot} selection={null} quietOpen={false} onSelect={vi.fn()} onToggleQuiet={vi.fn()} />,
    );
    const row = document.querySelector<HTMLElement>("[data-row='project:alpha']")!;
    expect(row.querySelector(".punv")).toBeNull();
    expect(row).not.toHaveAttribute("aria-description");
    expect(row.querySelector(".track")).not.toBeNull();
    expect(row.querySelector(".pstale")?.textContent).toBe("1 stale");
  });
});
