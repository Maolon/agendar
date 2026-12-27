import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ClientContext } from "../api/store";
import type { ActivityItem, ClaimState, FeatureState, ProjectState, PulseEvidence } from "../api/types";
import { ActivityFeed, dayLabel, groupByDay } from "../components/ActivityFeed";
import { clusterTimelineMarks, markVisual, nowLabelMode, NowCards, Timeline } from "../components/NowCards";
import { evidenceLabel, safeHttps } from "../components/PulseEvidenceView";
import { StaleSteps, tidyChoices } from "../components/StaleSteps";
import { canClose, canReopen, stepStatusLine } from "../components/StepInspector";
import { SnoozeContext, type SnoozeApi } from "../state/snooze";
import { Project } from "../views/Project";
import { Rescue } from "../views/Rescue";
import { FakeClient, imageBlob, makeDelivery, makeNeed, makeProject, makeSnapshot, projectProps, ulid } from "./fixtures";

const at = (day: number, hour: number, minute = 0) => new Date(2026, 1, day, hour, minute).toISOString();
const ANCHOR = at(10, 15);
const ATTEMPT = ulid(700);

function step(node: string, overrides: Partial<FeatureState> = {}): FeatureState {
  const base = makeProject("alpha").features["core/one"]!;
  const { claim: _claim, phase: _phase, session: _session, ...rest } = base;
  return {
    ...rest,
    node,
    title: node,
    gate: "open",
    progress: "planned",
    depends_on: [],
    unblocks: [],
    liveness: "live",
    ...overrides,
  };
}

function claim(state: ClaimState["state"], lastWord: string): ClaimState {
  return { state, since: lastWord, last_word: lastWord };
}

function pulse(ts: string, node: string, message: string, extra: Partial<ActivityItem> = {}): ActivityItem {
  return {
    ts,
    actor: "Claude Code",
    actor_kind: "agent",
    icon: "radio",
    text: `Claude Code: ${message}`,
    msg: { key: "act.pulse", args: { actor: { t: "text", v: "Claude Code" }, message: { t: "text", v: message } } },
    node,
    count: 1,
    ...extra,
  };
}

function line(ts: string, text: string, extra: Partial<ActivityItem> = {}): ActivityItem {
  return { ts, actor: "Claude Code", actor_kind: "agent", icon: "check", text, node: null, count: 1, ...extra };
}

const SMOKE: PulseEvidence = { kind: "check", label: "Smoke test", passed: true, summary: "30m41s" };
const COMMIT: PulseEvidence = { kind: "ref", ref_kind: "commit", value: "2d71f756f0a1b2c3d4e5" };

function radar(): ProjectState {
  const project = makeProject("alpha");
  project.sessions = {
    "s-main": {
      id: "s-main",
      host: "mac-studio",
      harness: "claude_code",
      last_event: ulid(1),
      last_event_ts: at(10, 14, 50),
      liveness: "live",
      stalled_on: [],
    },
  };
  project.features = {
    "m1/fix": step("m1/fix", {
      title: "Projection fix",
      milestone: "M1",
      progress: "doing",
      session: "s-main",
      attempt: ATTEMPT,
      claim: claim("held", at(10, 14, 50)),
      depends_on: ["m1/base"],
      unblocks: ["m2/ship"],
      eta: {
        agent_range: { min_s: 3600, max_s: 7200 },
        anchor: at(10, 14),
        paused_s: 0,
        agent_finish: { earliest: at(10, 15, 30), latest: at(10, 16) },
        late_by_s: 0,
        paused: false,
      },
    }),
    "m1/base": step("m1/base", { title: "Base schema", progress: "verified" }),
    "m2/ship": step("m2/ship", { title: "Ship it" }),
    "m1/old": step("m1/old", {
      title: "Old spike",
      progress: "doing",
      liveness: "quiet",
      claim: claim("free", at(8, 9)),
    }),
  };
  const delivery = makeDelivery({ id: ulid(710), node: "m1/base", name: "schema-demo", review: "accepted" });
  project.deliveries = { [delivery.id]: delivery };
  project.activity = [
    pulse(at(10, 14, 50), "m1/fix", "Sync fix deployed", {
      attempt: ATTEMPT,
      evidence: [SMOKE, COMMIT],
    }),
    pulse(at(10, 14, 20), "m1/fix", "Reading the projection", { attempt: ATTEMPT }),
    line(at(9, 16, 56), "Claude Code accepted schema-demo", {
      msg: { key: "act.accepted", args: { actor: { t: "text", v: "You" }, name: { t: "text", v: "schema-demo" } } },
      node: "m1/base",
      delivery: delivery.id,
      review_verdict: "accept",
      actor_kind: "human",
    }),
    line(at(9, 11), "Claude Code delivered schema-demo", {
      msg: { key: "act.delivered", args: { actor: { t: "text", v: "Claude Code" }, name: { t: "text", v: "schema-demo" } } },
      node: "m1/base",
      delivery: delivery.id,
    }),
    pulse(at(7, 9), "m1/fix", "First try at the fix", { attempt: ulid(650) }),
    line(at(7, 8), "Claude Code asked you: Which key?", {
      msg: { key: "act.asked", args: { actor: { t: "text", v: "Claude Code" }, question: { t: "text", v: "Which key?" } } },
    }),
  ];
  return project;
}

describe("the unified activity timeline", () => {
  it("labels days as Today, Yesterday or a date, never a bare time across days", () => {
    expect(dayLabel(at(10, 9), ANCHOR)).toBe("Today");
    expect(dayLabel(at(9, 23, 59), ANCHOR)).toBe("Yesterday");
    expect(dayLabel(at(7, 9), ANCHOR)).toBe("Feb 7");
    const days = groupByDay(radar().activity!, ANCHOR);
    expect(days.map((day) => [day.label, day.items.length])).toEqual([
      ["Today", 2],
      ["Yesterday", 2],
      ["Feb 7", 2],
    ]);
  });

  it("groups lines under day dividers and filters them by chip", async () => {
    const user = userEvent.setup();
    const project = radar();
    render(
      <ClientContext.Provider value={new FakeClient()}>
        <ActivityFeed items={project.activity} project="alpha" state={project} anchor={ANCHOR} />
      </ClientContext.Provider>,
    );
    expect(screen.getAllByRole("group", { name: /Today|Yesterday|Feb 7/ }).map((day) => day.getAttribute("aria-label")))
      .toEqual(["Today", "Yesterday", "Feb 7"]);
    expect(screen.getAllByRole("listitem")).toHaveLength(6);

    await user.click(screen.getByRole("button", { name: "Evidence & Demos" }));
    expect(screen.getByRole("button", { name: "Evidence & Demos" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getAllByRole("listitem")).toHaveLength(3);

    await user.click(screen.getByRole("button", { name: "Active steps" }));
    const active = screen.getAllByRole("listitem");
    expect(active).toHaveLength(3);
    expect(active.map((item) => item.querySelector(".astep")?.textContent)).toEqual([
      "Projection fix",
      "Projection fix",
      "Projection fix",
    ]);
    expect(active[0]!.querySelector(".astep")).toHaveAttribute("data-step-state", "doing");

    await user.click(screen.getByRole("button", { name: "Decisions & Reports" }));
    expect(screen.getAllByRole("listitem")).toHaveLength(1);
    expect(screen.getByText("Claude Code asked you: Which key?")).toBeInTheDocument();
  });

  it("offers a Step chip for the focused step", async () => {
    const user = userEvent.setup();
    const project = radar();
    render(
      <ClientContext.Provider value={new FakeClient()}>
        <ActivityFeed items={project.activity} project="alpha" state={project} anchor={ANCHOR} focus="m1/base" />
      </ClientContext.Provider>,
    );
    await user.click(screen.getByRole("button", { name: "Step · Base schema" }));
    expect(screen.getAllByRole("listitem")).toHaveLength(2);
  });

  it("renders pulse evidence and the delivery inline under their lines", async () => {
    const project = radar();
    project.activity![1]!.evidence = [
      { kind: "snippet", title: "test output", text: Array.from({ length: 15 }, (_, i) => `line ${i + 1}`).join("\n") },
      { kind: "image", blob: imageBlob(), alt: "Board after the fix" },
      { kind: "ref", ref_kind: "url", value: "https://example.com/run/42", label: "CI run" },
    ];
    const client = new FakeClient();
    client.reports.set(imageBlob().sha256, { mime: "image/png", sha256: imageBlob().sha256, media_token: "tok-1" });
    const user = userEvent.setup();
    const view = render(
      <ClientContext.Provider value={client}>
        <ActivityFeed items={project.activity} project="alpha" state={project} anchor={ANCHOR} />
      </ClientContext.Provider>,
    );
    const check = view.container.querySelector('[data-pev="check"]')!;
    expect(check).toHaveClass("pass");
    expect(check.textContent).toBe("Smoke testPASS30m41s");
    expect(view.container.querySelector('[data-pev="ref"]')!.textContent).toBe("commit2d71f756f");

    const snippet = view.container.querySelector<HTMLElement>('[data-pev="snippet"]')!;
    expect(snippet.querySelector("pre")!.textContent).toBe("line 1\nline 2\nline 3");
    await user.click(within(snippet).getByRole("button", { name: "Show 9 more lines" }));
    expect(snippet.querySelector("pre")!.textContent!.split("\n")).toHaveLength(12);

    const link = view.container.querySelector<HTMLAnchorElement>('a[data-pev="ref"]')!;
    expect(link.href).toBe("https://example.com/run/42");
    expect(link.rel).toBe("noopener noreferrer");

    await user.click(await screen.findByRole("button", { name: "Open image Board after the fix" }));
    expect(await screen.findByRole("dialog")).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });

    const previews = view.container.querySelectorAll(`[data-delivery="${ulid(710)}"]`);
    expect(previews).toHaveLength(2);
    expect(previews[0]!.querySelector(".adlv-thumb")).not.toBeNull();
    expect(previews[1]!.querySelector(".adlv-thumb")).toBeNull();
    expect([...previews].map((preview) => preview.querySelector("[data-verdict]")!.textContent)).toEqual([
      "Accepted",
      "Accepted",
    ]);
  });

  it("opens a pulse's images in one viewer, at the one clicked", async () => {
    const project = radar();
    const second = imageBlob("ab".repeat(32));
    project.activity![1]!.evidence = [
      { kind: "image", blob: imageBlob(), alt: "Board before" },
      { kind: "check", label: "Smoke B", passed: true },
      { kind: "image", blob: second, alt: "Board after" },
    ];
    const client = new FakeClient();
    client.reports.set(imageBlob().sha256, { mime: "image/png", sha256: imageBlob().sha256, media_token: "tok-1" });
    client.reports.set(second.sha256, { mime: "image/png", sha256: second.sha256, media_token: "tok-2" });
    const user = userEvent.setup();
    render(
      <ClientContext.Provider value={client}>
        <ActivityFeed items={project.activity} project="alpha" state={project} anchor={ANCHOR} />
      </ClientContext.Provider>,
    );
    await user.click(await screen.findByRole("button", { name: "Open image Board after" }));
    const dialog = screen.getByRole("dialog", { name: "Board after" });
    expect(within(dialog).getByText("2 / 2")).toBeInTheDocument();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect(within(screen.getByRole("dialog", { name: "Board before" })).getByText("1 / 2")).toBeInTheDocument();
  });

  it("never links a reference that is not https", () => {
    expect(safeHttps("https://example.com/x")).toBe("https://example.com/x");
    expect(safeHttps("http://example.com/x")).toBeNull();
    expect(safeHttps("javascript:alert(1)")).toBeNull();
    expect(evidenceLabel(SMOKE)).toBe("✓ Smoke test");
    expect(evidenceLabel(COMMIT)).toBe("commit 2d71f756f");
  });
});

describe("Now: pulse anchors on the time line", () => {
  function renderNow(onMark = vi.fn(), onSelect = vi.fn()) {
    const project = radar();
    const view = render(
      <ClientContext.Provider value={new FakeClient()}>
        <NowCards
          project={project}
          anchor={ANCHOR}
          needs={[]}
          selected={null}
          onSelect={onSelect}
          onMark={onMark}
        />
      </ClientContext.Provider>,
    );
    return { view, onMark, onSelect };
  }

  it("places this attempt's pulses at their time and rings the one with evidence", () => {
    const { view } = renderNow();
    const card = view.container.querySelector<HTMLElement>('[data-feat="m1/fix"]')!;
    const marks = [...card.querySelectorAll<HTMLElement>(".ntl-mark")];
    expect(marks.map((mark) => parseFloat(mark.style.left).toFixed(2))).toEqual(["16.67", "41.67"]);
    expect(marks.map((mark) => mark.classList.contains("ev"))).toEqual([false, true]);
    expect(marks[1]!.textContent).toBe(
      `${new Date(at(10, 14, 50)).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" })}` +
        " · Verified checkpoint · Sync fix deployed · ✓ Smoke test · commit 2d71f756f",
    );
    expect(marks[0]!.dataset.tone).toBe("working");
    expect(marks[0]!.dataset.glyph).toBe("dot");
    expect(marks[0]!.classList.contains("start")).toBe(true);
    expect(marks[1]!.dataset.tone).toBe("done");
    expect(marks[1]!.dataset.glyph).toBe("check");
    expect(marks[1]!.classList.contains("start")).toBe(false);
    expect(marks[1]!.classList.contains("end")).toBe(false);
    expect(card.querySelector(".nev-badge")!.textContent).toBe("✓ Smoke test");
    expect(card.querySelector(".nnote")!.textContent).toBe("Sync fix deployed");
  });

  it("assigns 4-color semantic tone and icon glyphs to timeline marks", () => {
    const project = radar();
    const feature = project.features["m1/fix"]!;
    const pulse = (
      ts: string,
      msgKey: string,
      extra: { evidence?: PulseEvidence[]; review_verdict?: "accept" | "send_back" } = {},
    ): ActivityItem => ({
      ts,
      actor: "Claude Code",
      actor_kind: "agent",
      icon: "clock",
      text: msgKey,
      msg: { key: msgKey, args: {} },
      node: "m1/fix",
      attempt: "att_2",
      count: 1,
      ...extra,
    });

    expect(markVisual(pulse(at(10, 14, 0), "act.started"), feature, false, true)).toEqual({
      tone: "working",
      glyph: "start",
      status: "Started",
    });
    expect(markVisual(pulse(at(10, 14, 15), "act.pulse"), feature, false)).toEqual({
      tone: "working",
      glyph: "dot",
      status: "Working",
    });

    expect(markVisual(pulse(at(10, 14, 30), "act.pulse", { evidence: [SMOKE] }), feature, false)).toEqual({
      tone: "done",
      glyph: "check",
      status: "Verified checkpoint",
    });
    expect(markVisual(pulse(at(10, 14, 40), "act.finished"), feature, true)).toEqual({
      tone: "done",
      glyph: "check",
      status: "Completed",
    });

    expect(markVisual(pulse(at(10, 14, 45), "act.asked"), feature, false)).toEqual({
      tone: "warn",
      glyph: "ask",
      status: "Waiting on you",
    });
    expect(markVisual(pulse(at(10, 14, 50), "act.pulse"), { ...feature, paused: true }, true)).toEqual({
      tone: "warn",
      glyph: "pause",
      status: "Paused",
    });
    expect(
      markVisual(
        pulse(at(10, 14, 50), "act.pulse"),
        { ...feature, claim: { state: "stalled", since: at(10, 14, 0), last_word: at(10, 14, 20) } },
        true,
      ),
    ).toEqual({
      tone: "warn",
      glyph: "pause",
      status: "Quiet / overdue",
    });

    expect(
      markVisual(
        pulse(at(10, 14, 50), "act.pulse", { evidence: [{ kind: "check", label: "cargo test", passed: false }] }),
        feature,
        false,
      ),
    ).toEqual({
      tone: "error",
      glyph: "error",
      status: "Issue / stopped",
    });
    expect(markVisual(pulse(at(10, 14, 50), "act.sent_back", { review_verdict: "send_back" }), feature, false)).toEqual({
      tone: "error",
      glyph: "error",
      status: "Issue / stopped",
    });
    expect(markVisual(pulse(at(10, 14, 50), "act.pulse"), { ...feature, dormant: true }, true)).toEqual({
      tone: "error",
      glyph: "error",
      status: "Stale / stopped",
    });
  });

  it("opens the step on a mark click without toggling the card", () => {
    const { view, onMark, onSelect } = renderNow();
    const mark = view.container.querySelector<HTMLElement>('[data-feat="m1/fix"] .ntl-mark.ev')!;
    fireEvent.click(mark);
    expect(onMark).toHaveBeenCalledWith(
      expect.objectContaining({ node: "m1/fix" }),
      expect.objectContaining({ ts: at(10, 14, 50) }),
    );
    expect(onSelect).not.toHaveBeenCalled();
  });
});

describe("Now: time line labels and marks never collide", () => {
  function renderLine(now: string, items: ActivityItem[] = [], endHour = 16) {
    const feature = radar().features["m1/fix"]!;
    feature.eta = {
      ...feature.eta!,
      anchor: at(10, 14),
      agent_finish: { earliest: at(10, endHour - 1), latest: at(10, endHour) },
    };
    const view = render(<Timeline feature={feature} anchor={now} items={items} />);
    return {
      label: view.container.querySelector<HTMLElement>(".ntl-now-label")!,
      ends: view.container.querySelector<HTMLElement>(".ntl-ends")!,
      marks: [...view.container.querySelectorAll<HTMLElement>(".ntl-mark")],
    };
  }

  it("puts a newly started step's now label in flow beside started", () => {
    const { label, ends } = renderLine(at(10, 14, 1));
    expect(label.classList.contains("near-start")).toBe(true);
    expect(label.style.left).toBe("");
    expect(ends.textContent).toMatch(/started .*now /);
    expect(ends.children).toHaveLength(2);
  });

  it("anchors a late-in-window now label to the right edge", () => {
    const { label } = renderLine(at(10, 15, 54));
    expect(label.classList.contains("near-end")).toBe(true);
    expect(label.style.left).toBe("");
  });

  it("centres the now label under the tick in between", () => {
    const { label } = renderLine(at(10, 15));
    expect(label.classList.contains("near-start")).toBe(false);
    expect(label.classList.contains("near-end")).toBe(false);
    expect(label.style.left).toBe("50%");
  });

  it("falls back to the inline label when a narrow card leaves no room", () => {
    expect(nowLabelMode(50, { width: 400, started: 72, label: 56 })).toBe("mid");
    expect(nowLabelMode(40, { width: 200, started: 72, label: 56 })).toBe("near-start");
    expect(nowLabelMode(90, { width: 400, started: 72, label: 56 })).toBe("near-end");
    expect(nowLabelMode(90, { width: 120, started: 72, label: 56 })).toBe("near-start");
    expect(nowLabelMode(1)).toBe("near-start");
  });

  it("groups marks closer than 4% into the latest one", () => {
    const clusters = clusterTimelineMarks([
      { item: "a", at: 0 },
      { item: "b", at: 0.6 },
      { item: "c", at: 16.67 },
      { item: "d", at: 41.67 },
    ]);
    expect(clusters).toEqual([
      { at: 0.6, items: ["a", "b"] },
      { at: 16.67, items: ["c"] },
      { at: 41.67, items: ["d"] },
    ]);
  });

  it("draws two pulses a minute apart as one mark with a combined tip", () => {
    const time = (ts: string) =>
      new Date(ts).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
    const items = [
      pulse(at(10, 15, 15), "m1/fix", "Halfway", { attempt: ATTEMPT }),
      pulse(at(10, 14, 30), "m1/fix", "Reading", { attempt: ATTEMPT }),
      pulse(at(10, 14, 1), "m1/fix", "Tests green", { attempt: ATTEMPT, evidence: [SMOKE] }),
      pulse(at(10, 14), "m1/fix", "Starting", { attempt: ATTEMPT }),
    ];
    const { marks } = renderLine(at(10, 14, 2), items, 17);
    expect(marks).toHaveLength(3);
    expect(marks.map((mark) => parseFloat(mark.style.left).toFixed(2))).toEqual(["0.56", "16.67", "41.67"]);
    const [first, ...rest] = marks;
    expect(first!.dataset.clusterCount).toBe("2");
    expect(first!.dataset.mark).toBe(at(10, 14, 1));
    expect(first!.dataset.tone).toBe("done");
    expect(first!.classList.contains("ev")).toBe(true);
    const tip = first!.querySelector(".ntl-tip")!.textContent!;
    expect(tip.startsWith(`${time(at(10, 14, 1))} · Verified checkpoint · Tests green`)).toBe(true);
    expect(tip).toContain("+1 earlier");
    expect(tip).toContain("Starting");
    expect(rest.map((mark) => mark.dataset.clusterCount)).toEqual([undefined, undefined]);
    expect(rest.map((mark) => mark.querySelector(".ntl-tip-more"))).toEqual([null, null]);
  });

  it("keeps a mark at either end of the rail inside the track", () => {
    const { marks } = renderLine(
      at(10, 16),
      [
        pulse(at(10, 16), "m1/fix", "Done", { attempt: ATTEMPT }),
        pulse(at(10, 15), "m1/fix", "Midway", { attempt: ATTEMPT }),
        pulse(at(10, 14), "m1/fix", "Starting", { attempt: ATTEMPT }),
      ],
    );
    expect(marks.map((mark) => mark.style.left)).toEqual(["0%", "50%", "100%"]);
    expect(marks.map((mark) => mark.classList.contains("flush-start"))).toEqual([true, false, false]);
    expect(marks.map((mark) => mark.classList.contains("flush-end"))).toEqual([false, false, true]);
  });
});

describe("the Step Inspector drawer", () => {
  function renderProject(project: ProjectState, selectedNode?: string) {
    const client = new FakeClient();
    client.snapshot.state.projects["alpha"] = project;
    const onSelectNode = vi.fn();
    const onRefresh = vi.fn();
    const props = projectProps(project, client, { anchor: ANCHOR, onSelectNode, onRefresh, selectedNode });
    const view = render(
      <ClientContext.Provider value={client}>
        <Project {...props} />
      </ClientContext.Provider>,
    );
    const rerender = (node: string | undefined) =>
      view.rerender(
        <ClientContext.Provider value={client}>
          <Project {...props} selectedNode={node} />
        </ClientContext.Provider>,
      );
    return { view, client, onSelectNode, onRefresh, rerender };
  }

  it("opens from Now, Activity and the plan, with the step's own timeline first", async () => {
    const project = radar();
    const { view, onSelectNode, rerender } = renderProject(project);
    expect(screen.queryByRole("complementary")).toBeNull();

    fireEvent.click(view.container.querySelector('[data-feat="m1/fix"]')!);
    expect(onSelectNode).toHaveBeenLastCalledWith("feature:m1/fix");
    fireEvent.click(screen.getAllByRole("button", { name: "Open step Base schema" })[0]!);
    expect(onSelectNode).toHaveBeenLastCalledWith("feature:m1/base");

    fireEvent.click(view.container.querySelector('[data-feat="m1/fix"] .ntl-mark.ev')!);
    expect(onSelectNode).toHaveBeenLastCalledWith("feature:m1/fix");
    rerender("feature:m1/fix");

    const drawer = screen.getByRole("complementary", { name: "Step details: Projection fix" });
    expect(drawer).toHaveAttribute("data-graph-detail", "m1/fix");
    expect(within(drawer).getByText("M1")).toBeInTheDocument();
    expect(within(drawer).getByText(/Claude Code · mac-studio/)).toBeInTheDocument();
    expect(within(drawer).getAllByRole("button", { name: /Sync fix deployed/ })).toHaveLength(1);
    expect(within(drawer).getByRole("button", { name: "Drop Projection fix" })).toBeInTheDocument();
    expect(within(drawer).getByRole("button", { name: "Mark Projection fix done" })).toBeInTheDocument();
    expect(within(drawer).getByRole("button", { name: "Mark Projection fix superseded" })).toBeInTheDocument();
    expect(within(drawer).queryByRole("button", { name: "Re-open Projection fix" })).toBeNull();

    const timeline = within(drawer).getByRole("region", { name: "Step timeline" });
    expect(within(timeline).getAllByRole("listitem")).toHaveLength(2);
    expect(timeline.querySelector('[data-pev="check"]')).not.toBeNull();
    expect(timeline.querySelector("li.hl")?.textContent).toContain("Sync fix deployed");
    await userEvent.click(within(timeline).getByRole("button", { name: "Earlier history (1)" }));
    expect(within(timeline).getAllByRole("listitem")).toHaveLength(3);
    expect(within(timeline).getByText("Claude Code: First try at the fix")).toBeInTheDocument();

    await userEvent.click(within(drawer).getByRole("button", { name: "Open step Ship it" }));
    expect(onSelectNode).toHaveBeenLastCalledWith("feature:m2/ship");
  });

  it("keeps one window-anchored frame and resets only the selected step's content", () => {
    const { rerender } = renderProject(radar(), "feature:m1/fix");
    const frame = screen.getByRole("complementary");
    expect(frame.closest(".m-stage")).toBeNull();
    const body = frame.querySelector(".sinsp-body")!;
    fireEvent.click(within(frame).getByRole("button", { name: "Earlier history (1)" }));
    rerender("feature:m2/ship");
    expect(screen.getByRole("complementary")).toBe(frame);
    expect(frame).toHaveAttribute("data-graph-detail", "m2/ship");
    expect(frame.querySelector(".sinsp-body")).not.toBe(body);
    rerender("feature:m1/fix");
    expect(within(frame).getByRole("button", { name: "Earlier history (1)" })).toHaveAttribute("aria-expanded", "false");
  });

  it("closes on × and on Escape", async () => {
    const { onSelectNode } = renderProject(radar(), "feature:m1/fix");
    const drawer = screen.getByRole("complementary", { name: "Step details: Projection fix" });
    await userEvent.click(within(drawer).getByRole("button", { name: "Close step details" }));
    expect(onSelectNode).toHaveBeenLastCalledWith(null);
    onSelectNode.mockClear();
    within(drawer).getByRole("button", { name: "Mark Projection fix done" }).focus();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(onSelectNode).toHaveBeenCalledWith(null);
  });

  it("marks a step done, superseded by another, or reopens it", async () => {
    const user = userEvent.setup();
    const project = radar();
    const { client, onRefresh, rerender } = renderProject(project, "feature:m2/ship");
    let drawer = screen.getByRole("complementary", { name: "Step details: Ship it" });
    await user.click(within(drawer).getByRole("button", { name: "Mark Ship it superseded" }));
    await user.selectOptions(within(drawer).getByRole("combobox", { name: "Replaced by (optional)" }), "m1/fix");
    await user.type(within(drawer).getByRole("textbox", { name: "Note (optional)" }), "folded in");
    await user.click(within(drawer).getByRole("button", { name: "Mark superseded" }));
    await waitFor(() => expect(onRefresh).toHaveBeenCalled());
    expect(client.calls.find((call) => call.command === "close_steps")?.request).toMatchObject({
      project: "alpha",
      nodes: ["m2/ship"],
      reason: "superseded",
      superseded_by: "m1/fix",
      note: "folded in",
    });

    await user.click(within(drawer).getByRole("button", { name: "Mark Ship it done" }));
    await user.click(within(drawer).getByRole("button", { name: "Mark done" }));
    await waitFor(() => expect(client.calls.filter((call) => call.command === "close_steps")).toHaveLength(2));
    expect(client.calls.filter((call) => call.command === "close_steps")[1]!.request).toMatchObject({
      nodes: ["m2/ship"],
      reason: "completed",
    });

    project.features["m2/ship"] = {
      ...project.features["m2/ship"]!,
      progress: "dropped",
      owner_close: { event: ulid(720), at: at(10, 14), reason: "superseded", superseded_by: "m1/fix", note: "folded in" },
    };
    rerender("feature:m2/ship");
    drawer = screen.getByRole("complementary", { name: "Step details: Ship it" });
    expect(within(drawer).getByText("Closed by you · Superseded by Projection fix · folded in")).toBeInTheDocument();
    expect(within(drawer).queryByRole("button", { name: "Drop Ship it" })).toBeNull();
    await user.click(within(drawer).getByRole("button", { name: "Re-open Ship it" }));
    await user.click(within(drawer).getByRole("button", { name: "Return to planned" }));
    await waitFor(() => expect(client.calls.some((call) => call.command === "reopen_steps")).toBe(true));
    expect(client.calls.find((call) => call.command === "reopen_steps")?.request).toMatchObject({ nodes: ["m2/ship"] });
  });

  it("keeps only deliveries waiting for review above Activity", async () => {
    const project = radar();
    const pending = makeDelivery({ id: ulid(730), node: "m1/fix", name: "fix-demo", review: "pending" });
    project.deliveries[pending.id] = pending;
    const { view } = renderProject(project);
    const strip = screen.getByRole("group", { name: "Waiting for your review" });
    expect(strip.querySelectorAll(".ev")).toHaveLength(1);
    expect(strip.querySelector(".ev")).toHaveAttribute("data-delivery", ulid(730));
    expect(view.container.querySelector(`.ev[data-delivery="${ulid(710)}"]`)).toBeNull();
    expect(screen.getByRole("button", {name: "Highlights"})).toHaveAttribute("aria-pressed", "true");
    expect(view.container.querySelector(`.adlv[data-delivery="${ulid(710)}"]`)).toBeNull();
    await userEvent.click(screen.getByText(/Details.*Demo/));
    await waitFor(() => expect(view.container.querySelector(`.adlv[data-delivery="${ulid(710)}"]`)).not.toBeNull());
  });
});

describe("owner close and reopen rules", () => {
  it("follow the core: close planned or working steps, Done on a dropped one; reopen what nobody holds", () => {
    expect(canClose({ progress: "planned" }, "superseded")).toBe(true);
    expect(canClose({ progress: "dropped" }, "completed")).toBe(true);
    expect(canClose({ progress: "dropped" }, "superseded")).toBe(false);
    expect(canClose({ progress: "verified" }, "completed")).toBe(false);
    expect(canReopen(step("a", { progress: "dropped" }))).toBe(true);
    expect(canReopen(step("a", { progress: "doing", claim: claim("free", ANCHOR) }))).toBe(true);
    expect(canReopen(step("a", { progress: "doing", claim: claim("held", ANCHOR) }))).toBe(false);
    expect(canReopen(step("a", { progress: "planned" }))).toBe(false);
    expect(tidyChoices(step("a", { progress: "doing", claim: claim("free", ANCHOR) }))).toEqual(["drop", "done", "reopen"]);
    const project = radar();
    expect(stepStatusLine(project, project.features["m1/old"]!)).toBe("Abandoned");
  });
});

describe("cleanup on the stale list and the rescue page", () => {
  function stale(): ProjectState {
    const project = radar();
    project.features["m1/lost"] = step("m1/lost", {
      title: "Lost run",
      progress: "doing",
      liveness: "lost",
      claim: claim("free", at(9, 9)),
    });
    return project;
  }

  function renderStale(project: ProjectState) {
    const client = new FakeClient();
    const onRefresh = vi.fn();
    const steps = [project.features["m1/old"]!, project.features["m1/lost"]!];
    render(
      <ClientContext.Provider value={client}>
        <StaleSteps project={project} steps={steps} anchor={ANCHOR} canMutate onRefresh={onRefresh} onDetails={vi.fn()} />
      </ClientContext.Provider>,
    );
    return { client, onRefresh };
  }

  it("marks a stale row done or superseded and re-opens one inline", async () => {
    const user = userEvent.setup();
    const { client, onRefresh } = renderStale(stale());
    const row = document.querySelector<HTMLElement>('[data-stale="m1/old"]')!;
    expect(within(row).getByRole("button", { name: "Mark Old spike done" }).textContent).toBe("Done");
    await user.click(within(row).getByRole("button", { name: "Mark Old spike done" }));
    await user.click(within(row).getByRole("button", { name: "Mark done" }));
    await waitFor(() => expect(onRefresh).toHaveBeenCalledTimes(1));
    expect(client.calls.find((call) => call.command === "close_steps")?.request).toMatchObject({
      nodes: ["m1/old"],
      reason: "completed",
    });

    await user.click(within(row).getByRole("button", { name: "More actions for Old spike" }));
    await user.click(within(row).getByRole("button", { name: "Mark Old spike superseded" }));
    await user.click(within(row).getByRole("button", { name: "Mark superseded" }));
    await waitFor(() => expect(onRefresh).toHaveBeenCalledTimes(2));
    expect(client.calls.filter((call) => call.command === "close_steps")[1]!.request).toMatchObject({
      nodes: ["m1/old"],
      reason: "superseded",
    });
    expect(client.calls.filter((call) => call.command === "close_steps")[1]!.request).not.toHaveProperty(
      "superseded_by",
    );

    await user.click(within(row).getByRole("button", { name: "Re-open Old spike" }));
    await user.click(within(row).getByRole("button", { name: "Return to planned" }));
    await waitFor(() => expect(onRefresh).toHaveBeenCalledTimes(3));
    expect(client.calls.find((call) => call.command === "reopen_steps")?.request).toMatchObject({ nodes: ["m1/old"] });
  });

  it("lets Tidy pick Drop, Done or Re-open per row and applies them with one confirm", async () => {
    const user = userEvent.setup();
    const { client, onRefresh } = renderStale(stale());
    await user.click(screen.getByRole("button", { name: "Tidy" }));
    await user.click(screen.getByRole("checkbox", { name: "Select Old spike" }));
    await user.click(screen.getByRole("checkbox", { name: "Select Lost run" }));
    expect(screen.getByRole("button", { name: "Drop 2" })).toBeInTheDocument();
    await user.selectOptions(screen.getByRole("combobox", { name: "What to do with Old spike" }), "done");
    await user.selectOptions(screen.getByRole("combobox", { name: "What to do with Lost run" }), "reopen");
    await user.type(screen.getByRole("textbox", { name: "Note (optional)" }), "cleanup");
    await user.click(screen.getByRole("button", { name: "Apply 2" }));
    await waitFor(() => expect(onRefresh).toHaveBeenCalledTimes(1));
    expect(client.calls.map((call) => call.command)).toEqual(["close_steps", "reopen_steps"]);
    expect(client.calls[0]!.request).toMatchObject({ nodes: ["m1/old"], reason: "completed", note: "cleanup" });
    expect(client.calls[1]!.request).toMatchObject({ nodes: ["m1/lost"], note: "cleanup" });
    expect(screen.queryByRole("checkbox")).toBeNull();
  });

  const SNOOZE: SnoozeApi = {
    until: () => null,
    offers: () => [],
    open: null,
    setOpen: () => undefined,
    snooze: async () => undefined,
    restore: async () => undefined,
    dismissed: () => false,
    dismiss: async () => undefined,
  };

  it("offers Mark done, Superseded and Return to planned for an abandoned step's rescue", async () => {
    const user = userEvent.setup();
    const project = stale();
    const client = new FakeClient(makeSnapshot());
    const onResolved = vi.fn();
    const onRefresh = vi.fn();
    const need = makeNeed({ id: `rescue:silent:${ulid(1)}`, kind: "rescue", project: "alpha", node: "m1/old", unblocks: [] });
    render(
      <ClientContext.Provider value={client}>
        <SnoozeContext.Provider value={SNOOZE}>
          <Rescue project={project} need={need} anchor={ANCHOR} canMutate onResolved={onResolved} onRefresh={onRefresh} />
        </SnoozeContext.Provider>
      </ClientContext.Provider>,
    );
    expect(screen.getByRole("button", { name: "Drop Old spike" })).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Mark Old spike done" }));
    await user.click(screen.getByRole("button", { name: "Mark done" }));
    await waitFor(() => expect(onResolved).toHaveBeenCalledWith("Step marked done"));
    expect(onRefresh).toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Mark Old spike superseded" }));
    await user.click(screen.getByRole("button", { name: "Mark superseded" }));
    await waitFor(() => expect(onResolved).toHaveBeenCalledWith("Step marked superseded"));

    const reopen = screen.getByRole("button", { name: "Re-open Old spike" });
    expect(reopen.textContent).toBe("Return to planned");
    await user.click(reopen);
    await user.click(screen.getByRole("button", { name: "Return to planned" }));
    await waitFor(() => expect(onResolved).toHaveBeenCalledWith("Step returned to planned"));
    expect(client.calls.map((call) => call.command)).toEqual(["close_steps", "close_steps", "reopen_steps"]);
    expect(client.calls[1]!.request).toMatchObject({ nodes: ["m1/old"], reason: "superseded" });
  });
});
