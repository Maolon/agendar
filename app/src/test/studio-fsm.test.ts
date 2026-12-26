import { describe, expect, it } from "vitest";
import type { Snapshot, StudioLayout } from "../api/types";
import { DEFAULT_SALON_LAYOUT } from "../studio/defaultLayout";
import {
  activeChatBubble,
  actorPlacement,
  APPROACH_PAUSE_MS,
  characterFor,
  clipOf,
  deriveActors,
  withCastPreview,
  deriveTrays,
  ENTER_MS,
  HUDDLE_TURN_MS,
  isSeated,
  MAX_ACTORS,
  pokeActor,
  resolveInteractionFacing,
  retarget,
  runStudio,
  settleStudio,
  slotGoal,
  speedFactor,
  stepStudioSimulation,
  syncStudio,
  TURN_MS,
  type Goal,
  type Phase,
  type SimActor,
  type StudioActor,
  type StudioSim,
} from "../studio/fsm";
import { CELL_SEAT, isFree } from "../studio/grid";
import { resolveLayout } from "../studio/layout";
import { isFourConnected } from "../studio/path";
import { buildPainterQueue, layoutMetrics, rankedProjects } from "../studio/scene";
import { busySnapshot, session, studioSnapshot, T } from "./studioFixtures";

const STEP = 1000 / 60;

function sceneFor(snapshot: Snapshot) {
  const actors = deriveActors(snapshot);
  const layout = resolveLayout(DEFAULT_SALON_LAYOUT, layoutMetrics(snapshot, actors), rankedProjects(snapshot).map((p) => p.slug));
  return { actors, layout };
}

function actor(sim: StudioSim, id: string): SimActor {
  const a = sim.actors.find((x) => x.id === id);
  if (!a) throw new Error(`no actor ${id}`);
  return a;
}

function tileCode(sim: StudioSim, x: number, z: number): number {
  return sim.layout.grid.mask[z * sim.layout.cols + x] ?? -1;
}

function checkFrame(sim: StudioSim) {
  const centers = new Map<string, string>();
  for (const a of sim.actors) {
    if (a.phase === "hidden") continue;
    const integral = Number.isInteger(a.pos.x) && Number.isInteger(a.pos.z);
    if (a.phase === "dwell" && a.goal?.sit) {
      expect(tileCode(sim, a.pos.x, a.pos.z), `${a.id} seated`).toBe(CELL_SEAT);
    } else if (integral && a.phase !== "enter" && a.phase !== "exit") {
      expect(isFree(sim.layout.grid, a.pos.x, a.pos.z), `${a.id} at ${a.pos.x},${a.pos.z} (${a.phase})`).toBe(true);
    }
    if (a.phase === "walk") {
      const from = integral ? a.pos : (a.path[0] ?? a.pos);
      expect(isFourConnected(from, integral ? a.path : a.path.slice(1))).toBe(true);
      for (const t of a.path) expect(isFree(sim.layout.grid, t.x, t.z)).toBe(true);
    }
    if (integral && a.phase === "walk") {
      const key = `${a.pos.x},${a.pos.z}`;
      expect(centers.get(key), `${a.id} shares ${key}`).toBeUndefined();
      centers.set(key, a.id);
    }
  }
}

describe("snapshot → actors", () => {
  it("maps a snapshot to actors with harness identity, states, targets and pending counts", () => {
    const actors = deriveActors(studioSnapshot());
    const by = Object.fromEntries(actors.map((a) => [a.id, a]));
    expect(actors.length).toBeLessThanOrEqual(MAX_ACTORS);
    expect(by.s1).toMatchObject({ harness: "claude_code", character: "claude_code", state: "working", project: "alpha", node: "core/one" });
    expect(by.s1?.target).toEqual({ kind: "project", id: "alpha" });
    expect(by.s2).toMatchObject({ harness: "dsh", state: "waiting", pending: 1, target: { kind: "need", id: "need-1" } });
    expect(by.s3).toMatchObject({ harness: "codex", state: "waiting", pending: 1, inbox: { project: "alpha", threadId: "th1" } });
    expect(by.s4).toMatchObject({ character: "default", state: "offline" });
    expect(by.s5).toMatchObject({ character: "gemini", state: "idle", project: "beta" });
    expect(by.p1).toMatchObject({ harness: "agy", state: "waiting", project: "beta" });
    expect(characterFor("pi")).toBe("default");
    const crowded = studioSnapshot();
    crowded.presence = [...(crowded.presence ?? []), { key: "p2", harness: "mystery-tool", state: "working", since: T, folder: "x" }];
    const seven = deriveActors(crowded);
    expect(seven).toHaveLength(6);
    expect(seven.find((a) => a.id === "s4")).toBeUndefined();
    expect(seven.find((a) => a.id === "p2")).toMatchObject({ harness: "generic", character: "default", state: "working" });
  });

  it("counts inbox trays per project", () => {
    const trays = deriveTrays(studioSnapshot());
    expect(trays.find((t) => t.project === "alpha")).toMatchObject({ needs: 1, threads: 1, total: 2, target: { kind: "need", id: "need-1" } });
    expect(trays.find((t) => t.project === "beta")?.target).toEqual({ kind: "project", id: "beta" });
  });
});

describe("state → slot", () => {
  it("seats working agents on their workstation's S seat, lounges waiting & idle ones at interactive furniture, hides offline ones", () => {
    const { actors, layout } = sceneFor(studioSnapshot());
    const sim = syncStudio(layout, actors);
    const s1 = actor(sim, "s1");
    expect(s1.goal).toMatchObject({ workstation: "ws_0", sit: true, activity: "sit_work" });
    expect(s1.pos).toEqual({ x: 2, z: 4 });
    expect(s1.phase).toBe("dwell");
    expect(s1.clip).toBe("sit_work");
    expect(tileCode(sim, 2, 4)).toBe(CELL_SEAT);
    expect(isSeated(s1)).toBe(true);
    const loungeActivities = new Set(["tea_sip", "browse", "gaze", "sit_front", "idle"]);
    const waitingSlots = new Set<string>();
    for (const id of ["s2", "s3", "p1"]) {
      const a = actor(sim, id);
      expect(a.goal?.slotKey).toBeTruthy();
      expect(a.goal?.slotKey).not.toMatch(/^ws_/);
      expect(loungeActivities.has(a.goal?.activity ?? "")).toBe(true);
      const expectedClip =
        a.goal?.activity === "idle"
          ? a.facing === "up"
            ? "idle_back"
            : a.facing === "left"
              ? "idle_left"
              : a.facing === "right"
                ? "idle_right"
                : "idle"
          : a.goal?.activity === "sit_front"
            ? a.facing === "up"
              ? "sit_back"
              : a.facing === "left"
                ? "sit_left"
                : a.facing === "right"
                  ? "sit_right"
                  : "sit_front"
            : a.goal?.activity;
      expect(a.clip).toBe(expectedClip);
      expect(a.dwellUntil).not.toBeNull();
      waitingSlots.add(a.goal?.slotKey as string);
    }
    expect(waitingSlots.size).toBe(3);
    let sawWave = false;
    let stepped = sim;
    for (let t = 0; t < 15_000; t += 200) {
      stepped = stepStudioSimulation(stepped, 200);
      if (actor(stepped, "s2").clip === "alert") {
        sawWave = true;
        break;
      }
    }
    expect(sawWave).toBe(true);
    const s5 = actor(sim, "s5");
    expect(s5.goal?.slotKey).toBeTruthy();
    expect(s5.goal?.slotKey).not.toMatch(/^ws_/);
    expect(loungeActivities.has(s5.goal?.activity ?? "")).toBe(true);
    expect(actor(sim, "s4").phase).toBe("hidden");
    checkFrame(sim);
  });

  it("turns a front seat into a stand at its approach when the sheet has no sit_front row", () => {
    const layout = resolveLayout(DEFAULT_SALON_LAYOUT, layoutMetrics(studioSnapshot(), []), []);
    const sofa = layout.slots.find((s) => s.key === "sofa:sit_l")!;
    const standing = slotGoal(sofa, false, true);
    expect(standing).toMatchObject({ tile: sofa.approach, approach: sofa.approach, facing: "down", sit: false, activity: "idle" });
    const seated = slotGoal(sofa, true, true);
    expect(seated).toMatchObject({ tile: sofa.at, sit: true, activity: "sit_front", seatZ: 10.6 });
    const desk = layout.slots.find((s) => s.key === "ws_0:seat")!;
    expect(slotGoal(desk, false, false)).toMatchObject({ tile: { x: 2, z: 4 }, sit: true, facing: "up", seatZ: 4.5, seatDrop: 0.08 });
  });

  it("unlocks the fifth and sixth workstations with the seats needed", () => {
    for (const [n, desks] of [
      [4, 4],
      [5, 5],
      [6, 6],
    ] as const) {
      const { actors, layout } = sceneFor(busySnapshot(n));
      expect(layout.placements.filter((p) => p.id.startsWith("ws_")).length).toBe(desks);
      const sim = syncStudio(layout, actors);
      for (const a of sim.actors) {
        expect(a.goal?.sit).toBe(true);
        expect(tileCode(sim, a.pos.x, a.pos.z)).toBe(CELL_SEAT);
      }
    }
  });
});

describe("slot lifecycle", () => {
  it("walks a newcomer in from spawn: walk → 350 ms pause → 150 ms turn → 320 ms enter → seated", () => {
    const snap = studioSnapshot();
    const { actors, layout } = sceneFor(snap);
    const base = syncStudio(layout, actors.filter((a) => a.id !== "s1"));
    let sim = syncStudio(layout, actors, base);
    const s1 = actor(sim, "s1");
    expect(s1.phase).toBe("walk");
    expect(s1.pos).toEqual({ x: 8, z: 18 });
    expect(s1.goal?.workstation).toBe("ws_0");
    expect(s1.path[s1.path.length - 1]).toEqual(s1.goal?.approach);
    const seen: { phase: Phase; t: number }[] = [];
    for (let t = 0; t < 30_000; t += STEP) {
      sim = stepStudioSimulation(sim, STEP);
      checkFrame(sim);
      const now = actor(sim, "s1").phase;
      if (seen[seen.length - 1]?.phase !== now) seen.push({ phase: now, t: sim.timeMs });
      if (now === "dwell") break;
    }
    expect(seen.map((s) => s.phase)).toEqual(["walk", "approach_pause", "turn", "enter", "dwell"]);
    const at = (p: Phase) => seen.find((s) => s.phase === p)!.t;
    expect(at("turn") - at("approach_pause")).toBeCloseTo(APPROACH_PAUSE_MS, -1.5);
    expect(at("enter") - at("turn")).toBeCloseTo(TURN_MS, -1.5);
    expect(at("dwell") - at("enter")).toBeCloseTo(ENTER_MS, -1.5);
    const seated = actor(sim, "s1");
    expect(seated.pos).toEqual(seated.goal?.tile);
    expect(tileCode(sim, seated.pos.x, seated.pos.z)).toBe(CELL_SEAT);
    expect(seated.facing).toBe("up");
    expect(actorPlacement(seated)).toMatchObject({ seated: true, sortKey: 4.5, sink: 0.08 });
  });

  it("walks 1.5 tiles/s with eased runs", () => {
    expect(speedFactor(0, 4)).toBeCloseTo(0.25);
    expect(speedFactor(1, 4)).toBe(1);
    expect(speedFactor(3.9, 4)).toBeLessThan(0.5);
    const { actors, layout } = sceneFor(studioSnapshot());
    const base = syncStudio(layout, actors.filter((a) => a.id !== "s1"));
    let sim = syncStudio(layout, actors, base);
    const tiles = actor(sim, "s1").path.length;
    let walkMs = 0;
    while (actor(sim, "s1").phase === "walk" && walkMs < 60_000) {
      sim = stepStudioSimulation(sim, STEP);
      walkMs += STEP;
    }
    expect(walkMs).toBeGreaterThan((tiles / 1.5) * 1000);
    expect(walkMs).toBeLessThan((tiles / 1.5) * 1000 + 3000);
  });

  it("slides out of the seat before walking on, and hops once when a step finishes", () => {
    const snap = studioSnapshot();
    const { actors, layout } = sceneFor(snap);
    let sim = syncStudio(layout, actors);
    const alpha = snap.state.projects.alpha!;
    const next: Snapshot = {
      ...snap,
      state: {
        ...snap.state,
        projects: { ...snap.state.projects, alpha: { ...alpha, sessions: { ...alpha.sessions, s1: session("s1", { liveness: "quiet" }) } } },
      },
    };
    sim = syncStudio(layout, deriveActors(next), sim);
    expect(actor(sim, "s1").state).toBe("idle");
    expect(actor(sim, "s1").phase).toBe("exit");
    const phases: Phase[] = [];
    let jumped = false;
    for (let t = 0; t < 40_000; t += STEP) {
      sim = stepStudioSimulation(sim, STEP);
      checkFrame(sim);
      const a = actor(sim, "s1");
      if (a.clip === "jump") jumped = true;
      if (phases[phases.length - 1] !== a.phase) phases.push(a.phase);
      if (a.phase === "dwell" && phases.length > 2) break;
    }
    expect(phases[0]).toBe("exit");
    expect(phases).toContain("walk");
    expect(phases[phases.length - 1]).toBe("dwell");
    expect(jumped).toBe(true);
    const rested = actor(sim, "s1");
    expect(rested.goal?.slotKey).not.toMatch(/^ws_/);
  });

  it("rotates idle agents to a different free slot after their dwell, deterministically", () => {
    const { actors, layout } = sceneFor(studioSnapshot());
    const s0 = syncStudio(layout, actors);
    const first = actor(s0, "s5").goal?.slotKey;
    let sim = s0;
    let moved = false;
    for (let t = 0; t < 70_000; t += 50) {
      sim = stepStudioSimulation(sim, 50);
      if (actor(sim, "s5").goal?.slotKey !== first) {
        moved = true;
        break;
      }
    }
    expect(moved).toBe(true);
    expect(actor(sim, "s5").visits).toBe(1);
    expect(runStudio(s0, 5000)).toEqual(runStudio(s0, 5000));
  });

  it("property: across resyncs and rotations nobody stands in furniture and seats are only S cells", () => {
    const snap = studioSnapshot();
    const { actors, layout } = sceneFor(snap);
    let sim = syncStudio(layout, actors);
    const flip = (i: number): StudioActor[] =>
      actors.map((a, k) =>
        (i + k) % 3 === 0 && a.state !== "offline" ? { ...a, state: a.state === "working" ? "idle" : "working" } : a,
      );
    for (let round = 0; round < 8; round += 1) {
      sim = syncStudio(layout, flip(round), sim);
      for (let t = 0; t < 9000; t += STEP) {
        sim = stepStudioSimulation(sim, STEP);
        checkFrame(sim);
      }
    }
  });

  it("lets head-on walkers pass: the lower id yields and both arrive", () => {
    const corridor: StudioLayout = {
      version: 1,
      grid: { cols: 8, rows: 8, spawn: [0, 3] },
      furniture: { wall: { mount: "floor", cells: ["XXXXXXXX"] } },
      placements: [
        { id: "top", type: "wall", at: [0, 2] },
        { id: "bottom", type: "wall", at: [0, 5] },
      ],
    };
    const layout = resolveLayout(corridor, { seatsNeeded: 0, milestonesDone: 0, activeProjects: 0 }, []);
    const make = (id: string): StudioActor => ({ id, harness: "claude_code", character: "claude_code", project: "", projectTitle: id, state: "idle", target: { kind: "inbox" }, pending: 0 });
    const post = (x: number): Goal => ({ slotKey: null, tile: { x, z: 3 }, approach: { x, z: 3 }, facing: "down", sit: false, activity: "idle", seatZ: null, seatDrop: 0, dwellMs: null });
    let sim = settleStudio(syncStudio(layout, [make("a"), make("b")]));
    sim = {
      ...sim,
      actors: [
        { ...actor(sim, "a"), pos: { x: 0, z: 3 }, goal: post(0), phase: "dwell" },
        { ...actor(sim, "b"), pos: { x: 7, z: 3 }, goal: post(7), phase: "dwell" },
      ],
    };
    sim = { ...sim, actors: [retarget(sim, actor(sim, "a"), post(7)), actor(sim, "b")] };
    sim = { ...sim, actors: [actor(sim, "a"), retarget(sim, actor(sim, "b"), post(0))] };
    for (let t = 0; t < 30_000; t += STEP) {
      sim = stepStudioSimulation(sim, STEP);
      checkFrame(sim);
      if (sim.actors.every((a) => a.phase === "dwell")) break;
    }
    expect(actor(sim, "a").pos).toEqual({ x: 7, z: 3 });
    expect(actor(sim, "b").pos).toEqual({ x: 0, z: 3 });
  });

  it("breaks mutual goal-approach swaps (7,1 <-> 8,1) by sidestepping instead of deadlocking", () => {
    const layout = resolveLayout(DEFAULT_SALON_LAYOUT, { seatsNeeded: 0, milestonesDone: 0, activeProjects: 0 }, []);
    const make = (id: string): StudioActor => ({ id, harness: "claude_code", character: "claude_code", project: "", projectTitle: id, state: "idle", target: { kind: "inbox" }, pending: 0 });
    const post = (x: number, z: number): Goal => ({ slotKey: null, tile: { x, z }, approach: { x, z }, facing: "down", sit: false, activity: "idle", seatZ: null, seatDrop: 0, dwellMs: null });
    let sim = settleStudio(syncStudio(layout, [make("a"), make("b")]));
    sim = {
      ...sim,
      actors: [
        { ...actor(sim, "a"), pos: { x: 7, z: 1 }, goal: post(7, 1), phase: "dwell" },
        { ...actor(sim, "b"), pos: { x: 8, z: 1 }, goal: post(8, 1), phase: "dwell" },
      ],
    };
    sim = { ...sim, actors: [retarget(sim, actor(sim, "a"), post(8, 1)), actor(sim, "b")] };
    sim = { ...sim, actors: [actor(sim, "a"), retarget(sim, actor(sim, "b"), post(7, 1))] };
    for (let t = 0; t < 15_000; t += STEP) {
      sim = stepStudioSimulation(sim, STEP);
      checkFrame(sim);
      if (sim.actors.every((a) => a.phase === "dwell")) break;
    }
    expect(actor(sim, "a").pos).toEqual({ x: 8, z: 1 });
    expect(actor(sim, "b").pos).toEqual({ x: 7, z: 1 });
  });

  it("forms spontaneous 2-person and multi-person (3–4 agent) chat huddles, cycles speakers, survives resyncs, and disperses cleanly", () => {
    const layout = resolveLayout(DEFAULT_SALON_LAYOUT, { seatsNeeded: 0, milestonesDone: 0, activeProjects: 0 }, []);
    const mk = (id: string, character: StudioActor["character"]): StudioActor => ({
      id,
      harness: character === "default" ? "generic" : character,
      character,
      project: id,
      projectTitle: id,
      state: "idle",
      target: { kind: "project", id },
      pending: 0,
    });
    const roster = [mk("a", "claude_code"), mk("b", "gemini"), mk("c", "codex"), mk("d", "dsh")];
    const roam = (x: number, z: number): Goal => ({
      slotKey: null,
      tile: { x, z },
      approach: { x, z },
      facing: "down",
      sit: false,
      activity: "idle",
      seatZ: null,
      seatDrop: 0,
      dwellMs: [12_000, 18_000],
    });
    let sim = settleStudio(syncStudio(layout, roster));
    sim = {
      ...sim,
      actors: [
        { ...actor(sim, "a"), pos: { x: 6, z: 7 }, goal: roam(6, 7), phase: "dwell" },
        { ...actor(sim, "b"), pos: { x: 9, z: 7 }, goal: roam(9, 7), phase: "dwell" },
        { ...actor(sim, "c"), pos: { x: 7, z: 10 }, goal: roam(7, 10), phase: "dwell" },
        { ...actor(sim, "d"), pos: { x: 8, z: 11 }, goal: roam(8, 11), phase: "dwell" },
      ],
    };
    sim = {
      ...sim,
      actors: [
        retarget(sim, actor(sim, "a"), roam(10, 7)),
        retarget(sim, actor(sim, "b"), roam(5, 7)),
        retarget(sim, actor(sim, "c"), roam(7, 6)),
        retarget(sim, actor(sim, "d"), roam(8, 6)),
      ],
    };

    let maxMembers = 0;
    const speakers = new Set<string>();
    const roles = new Set<string>();
    const phasesSeen = new Set<string>();
    let resyncedDuringHuddle = false;
    let sawHorizontalFaceToFace = false;
    for (let t = 0; t < 45_000; t += STEP) {
      sim = stepStudioSimulation(sim, STEP);
      checkFrame(sim);
      const h = sim.huddles?.[0];
      if (h) {
        phasesSeen.add(h.phase);
        maxMembers = Math.max(maxMembers, h.members.length);
        if (h.phase === "chatting") {
          const sa = h.slots.a;
          const sb = h.slots.b;
          if (sa && sb && sa.tile.z === sb.tile.z && ((sa.facing === "right" && sb.facing === "left") || (sa.facing === "left" && sb.facing === "right"))) {
            sawHorizontalFaceToFace = true;
          }
        }
        if (!resyncedDuringHuddle && h.phase === "chatting" && h.members.length >= 2) {
          const beforeId = h.id;
          sim = syncStudio(layout, roster, sim);
          expect(sim.huddles?.some((x) => x.id === beforeId)).toBe(true);
          resyncedDuringHuddle = true;
        }
        for (const m of sim.actors) {
          const b = activeChatBubble(sim, m);
          if (b) {
            roles.add(b.role);
            if (b.speaking) speakers.add(m.id);
          }
        }
      }
      if (maxMembers >= 3 && speakers.size >= 2 && roles.has("react") && phasesSeen.has("farewell") && (sim.huddles?.length ?? 0) === 0) {
        break;
      }
    }
    expect(sawHorizontalFaceToFace).toBe(true);
    expect(phasesSeen.has("forming")).toBe(true);
    expect(phasesSeen.has("chatting")).toBe(true);
    expect(phasesSeen.has("farewell")).toBe(true);
    expect(roles.has("speak")).toBe(true);
    expect(roles.has("react")).toBe(true);
    expect(roles.has("farewell")).toBe(true);
    expect(maxMembers).toBeGreaterThanOrEqual(3);
    expect(speakers.size).toBeGreaterThanOrEqual(2);
    expect(resyncedDuringHuddle).toBe(true);
    const after = runStudio(sim, 16_000);
    expect(after.huddles?.length ?? 0).toBe(0);
    for (const a of after.actors) expect(a.huddleId).toBeUndefined();
  });

  it("aligns vertical encounters into horizontal face-to-face pairs and locks waiting agents without alert-wave interruption", () => {
    const layout = resolveLayout(DEFAULT_SALON_LAYOUT, { seatsNeeded: 0, milestonesDone: 0, activeProjects: 0 }, []);
    const mk = (id: string): StudioActor => ({
      id,
      harness: "claude_code",
      character: "claude_code",
      project: id,
      projectTitle: id,
      state: "waiting",
      target: { kind: "project", id },
      pending: 1,
    });
    const roam = (x: number, z: number): Goal => ({
      slotKey: null,
      tile: { x, z },
      approach: { x, z },
      facing: "down",
      sit: false,
      activity: "idle",
      seatZ: null,
      seatDrop: 0,
      dwellMs: [12_000, 18_000],
    });
    let sim = settleStudio(syncStudio(layout, [mk("a"), mk("b")]));
    sim = {
      ...sim,
      actors: [
        { ...actor(sim, "a"), pos: { x: 7, z: 6 }, goal: roam(7, 6), phase: "dwell" },
        { ...actor(sim, "b"), pos: { x: 7, z: 9 }, goal: roam(7, 9), phase: "dwell" },
      ],
    };
    sim = {
      ...sim,
      actors: [
        retarget(sim, actor(sim, "a"), roam(7, 10)),
        retarget(sim, actor(sim, "b"), roam(7, 5)),
      ],
    };
    let lockedDurationMs = 0;
    let sawAlertDuringChat = false;
    let horizontalPair = false;
    for (let t = 0; t < 30_000; t += STEP) {
      sim = stepStudioSimulation(sim, STEP);
      checkFrame(sim);
      const h = sim.huddles?.[0];
      if (h && h.phase === "chatting") {
        lockedDurationMs += STEP;
        const a = actor(sim, "a");
        const b = actor(sim, "b");
        if (a.pos.z === b.pos.z && ((a.facing === "right" && b.facing === "left") || (a.facing === "left" && b.facing === "right"))) {
          horizontalPair = true;
        }
        if (a.clip === "alert" || b.clip === "alert") sawAlertDuringChat = true;
      }
    }
    expect(horizontalPair).toBe(true);
    expect(lockedDurationMs).toBeGreaterThanOrEqual(13_500);
    expect(sawAlertDuringChat).toBe(false);
  });

  it("synchronizes co-located sofa loungers so a buddy stays bound for >= 12 s when a friend joins", () => {
    const layout = resolveLayout(DEFAULT_SALON_LAYOUT, { seatsNeeded: 0, milestonesDone: 0, activeProjects: 0 }, []);
    const mk = (id: string): StudioActor => ({
      id,
      harness: "claude_code",
      character: "claude_code",
      project: id,
      projectTitle: id,
      state: "idle",
      target: { kind: "project", id },
      pending: 0,
    });
    const sL = layout.slots.find((s) => s.key === "sofa:sit_l")!;
    const sR = layout.slots.find((s) => s.key === "sofa:sit_r")!;
    let sim = settleStudio(syncStudio(layout, [mk("a"), mk("b")], null, { sitFront: () => true }));
    sim = {
      ...sim,
      timeMs: 10_000,
      actors: [
        { ...actor(sim, "a"), pos: { ...sL.at }, goal: slotGoal(sL, true, true), phase: "dwell", dwellUntil: 11_000 },
        { ...actor(sim, "b"), pos: { ...sR.approach }, goal: slotGoal(sR, true, true), phase: "enter", phaseMs: ENTER_MS - 10 },
      ],
    };
    sim = stepStudioSimulation(sim, 20);
    expect(actor(sim, "a").dwellUntil!).toBeGreaterThanOrEqual(22_000);
    const seen = new Set<string>();
    for (let t = 0; t < HUDDLE_TURN_MS * 4; t += 400) {
      const s = { ...sim, timeMs: 10_100 + t };
      for (const a of s.actors) {
        const b = activeChatBubble(s, a);
        if (b?.speaking) seen.add(a.id);
      }
    }
    expect([...seen].sort()).toEqual(["a", "b"]);
  });

  it("pokes a resting idle actor into a wave, and leaves busy ones alone", () => {
    const { actors, layout } = sceneFor(studioSnapshot());
    const sim = syncStudio(layout, actors);
    const poked = pokeActor(sim, "s5");
    expect(actor(poked, "s5").reaction?.kind).toBe("wave");
    expect(actor(poked, "s5").clip).toBe("wave");
    expect(pokeActor(sim, "s1")).toBe(sim);
    const later = runStudio(poked, 1400);
    expect(actor(later, "s5").clip).not.toBe("wave");
  });

  it("honors directional inward facing around collab_table and never lets front-only tea_sip spin an up/side slot away", () => {
    const layout = resolveLayout(DEFAULT_SALON_LAYOUT, { seatsNeeded: 1, milestonesDone: 0, activeProjects: 1 }, []);
    const base: StudioActor = {
      id: "c1",
      harness: "claude_code",
      character: "claude_code",
      project: "p1",
      projectTitle: "P1",
      state: "idle",
      target: { kind: "project", id: "p1" },
      pending: 0,
    };
    const sim0 = settleStudio(syncStudio(layout, [base]));
    const checkSlot = (slotKey: string, expectedFacing: string, expectedClip: string) => {
      const slot = layout.slots.find((s) => s.key === slotKey)!;
      const g = slotGoal(slot, true, true);
      const placed = settleStudio({
        ...sim0,
        actors: [{ ...actor(sim0, "c1"), goal: g }],
      });
      const a = actor(placed, "c1");
      expect(a.facing).toBe(expectedFacing);
      expect(a.clip).toBe(expectedClip);
    };
    checkSlot("collab:north_l", "down", "tea_sip");
    checkSlot("collab:south_l", "up", "sit_back");
    checkSlot("collab:west", "right", "sit_right");
    checkSlot("collab:east", "left", "sit_left");
    const southSlot = layout.slots.find((s) => s.key === "collab:south_l")!;
    const legacyGoal = { ...slotGoal(southSlot, true, true), sit: false, activity: "tea_sip" as const };
    const legacySim = settleStudio({
      ...sim0,
      actors: [{ ...actor(sim0, "c1"), goal: legacyGoal }],
    });
    expect(actor(legacySim, "c1").clip).toBe("idle_back");
  });

  it("resolves slot entry_facing from arrival walk direction and mirrors left/right entries on mirrored placements", () => {
    const custom = structuredClone(DEFAULT_SALON_LAYOUT);
    const admire = custom.furniture.trophy_stand!.slots![0]!;
    admire.entry_facing = { right: "right", left: "left", up: "up" };
    const normal = resolveLayout(custom, { seatsNeeded: 1, milestonesDone: 1, activeProjects: 1 }, []);
    const normalSlot = normal.slots.find((s) => s.key === "trophy:admire")!;
    expect(resolveInteractionFacing(slotGoal(normalSlot, true, true), "right")).toBe("right");
    expect(resolveInteractionFacing(slotGoal(normalSlot, true, true), "left")).toBe("left");
    expect(resolveInteractionFacing(slotGoal(normalSlot, true, true), "down")).toBe("up");

    const customTurn = structuredClone(DEFAULT_SALON_LAYOUT);
    customTurn.furniture.trophy_stand!.slots![0]!.entry_facing = { left: "right", up: "up" };
    const resolvedTurn = resolveLayout(customTurn, { seatsNeeded: 1, milestonesDone: 1, activeProjects: 1 }, []);
    const tSlot = resolvedTurn.slots.find((s) => s.key === "trophy:admire")!;
    const goal = slotGoal(tSlot, true, true);
    const baseSim = syncStudio(resolvedTurn, [
      {
        id: "t1",
        harness: "codex",
        character: "codex",
        project: "p1",
        projectTitle: "P1",
        state: "idle",
        target: { kind: "project", id: "p1" },
        pending: 0,
      },
    ]);
    const pausing: StudioSim = {
      ...baseSim,
      actors: [
        {
          ...actor(baseSim, "t1"),
          pos: { ...tSlot.approach },
          facing: "left",
          phase: "approach_pause",
          phaseMs: APPROACH_PAUSE_MS - 10,
          goal,
        },
      ],
    };
    const turned = stepStudioSimulation(pausing, 30);
    expect(actor(turned, "t1").phase).toBe("turn");
    expect(actor(turned, "t1").facing).toBe("right");
    const dwelling = stepStudioSimulation(turned, TURN_MS + 10);
    expect(actor(dwelling, "t1").phase).toBe("dwell");
    expect(actor(dwelling, "t1").facing).toBe("right");
    expect(actor(dwelling, "t1").clip).toBe("idle_right");

    const baseWalker = actor(baseSim, "t1");
    expect(
      clipOf(
        { ...baseWalker, phase: "walk", facing: "right", path: [{ x: 4, z: 5 }], blockedMs: 0, stuckMs: 0, cornerMs: 0 },
        100,
      ),
    ).toBe("walk_right");
    expect(
      clipOf(
        { ...baseWalker, phase: "walk", facing: "right", path: [{ x: 4, z: 5 }], blockedMs: 120, stuckMs: 120, cornerMs: 0 },
        100,
      ),
    ).toBe("idle_right");
    expect(
      clipOf(
        { ...baseWalker, phase: "walk", facing: "left", path: [{ x: 4, z: 5 }], blockedMs: 0, stuckMs: 600, cornerMs: 0 },
        100,
      ),
    ).toBe("idle_left");
    expect(
      clipOf(
        { ...baseWalker, phase: "walk", facing: "down", path: [{ x: 4, z: 5 }], blockedMs: 0, stuckMs: 0, cornerMs: 50 },
        100,
      ),
    ).toBe("idle");
    const seatSlot = resolvedTurn.slots.find((s) => s.key === "collab:west")!;
    const seatGoal = slotGoal(seatSlot, true, true);
    expect(clipOf({ ...baseWalker, phase: "enter", phaseMs: ENTER_MS * 0.2, facing: "right", goal: seatGoal }, 100)).toBe("idle_right");
    expect(clipOf({ ...baseWalker, phase: "enter", phaseMs: ENTER_MS * 0.7, facing: "right", goal: seatGoal }, 100)).toBe("sit_right");
    expect(clipOf({ ...baseWalker, phase: "exit", phaseMs: ENTER_MS * 0.2, facing: "right", leaving: seatGoal }, 100)).toBe("sit_right");
    expect(clipOf({ ...baseWalker, phase: "exit", phaseMs: ENTER_MS * 0.8, facing: "right", leaving: seatGoal }, 100)).toBe("idle_right");

    const mirroredLayout = structuredClone(DEFAULT_SALON_LAYOUT);
    mirroredLayout.furniture.trophy_stand!.slots![0]!.entry_facing = { left: "right", up: "left" };
    mirroredLayout.placements.find((p) => p.id === "trophy")!.mirror = true;
    const mirrored = resolveLayout(mirroredLayout, { seatsNeeded: 1, milestonesDone: 1, activeProjects: 1 }, []);
    const mSlot = mirrored.slots.find((s) => s.key === "trophy:admire")!;
    expect(mSlot.entryFacing).toEqual({ right: "left", up: "right" });
  });
});

describe("painter's queue", () => {
  it("sorts a walker behind the tea counter above its front edge and in front of it below", () => {
    const layout = resolveLayout(DEFAULT_SALON_LAYOUT, { seatsNeeded: 1, milestonesDone: 0, activeProjects: 1 }, []);
    const tea = layout.parts.filter((p) => p.placementId === "tea");
    expect(tea[0]?.sortKey).toBe(11);
    const behind = buildPainterQueue(tea, [{ id: "w", sortKey: 9.5, actor: "row9" }]);
    expect(behind.map((i) => i.kind)).toEqual(["actor", "part"]);
    const front = buildPainterQueue(tea, [{ id: "w", sortKey: 11.5, actor: "row11" }]);
    expect(front.map((i) => i.kind)).toEqual(["part", "actor"]);
    expect(buildPainterQueue(tea, [{ id: "w", sortKey: 11, actor: "tie" }]).map((i) => i.kind)).toEqual(["part", "actor"]);
  });

  it("puts a seated actor between the chair seat and the chair back, which covers the hips", () => {
    const { actors, layout } = sceneFor(studioSnapshot());
    const sim = syncStudio(layout, actors);
    const s1 = actor(sim, "s1");
    const ws = layout.parts.filter((p) => p.placementId === "ws_0");
    const queue = buildPainterQueue(ws, [{ id: s1.id, sortKey: actorPlacement(s1).sortKey, actor: s1 }]);
    expect(queue.map((i) => (i.kind === "part" ? i.part.prop : "actor"))).toEqual(["desk", "chair_seat", "actor", "chair_back"]);
    const rug = layout.parts.filter((p) => p.prop === "rug");
    expect(buildPainterQueue(rug, [])).toEqual([]);
  });

  it("withCastPreview adds missing canonical characters while deduplicating agy with gemini and respecting MAX_ACTORS", () => {
    const base: StudioActor[] = [
      {
        id: "s-agy",
        harness: "agy",
        character: "agy",
        project: "agendar",
        projectTitle: "Agendar",
        state: "working",
        target: { kind: "project", id: "agendar" },
        pending: 0,
      },
      {
        id: "s-claude",
        harness: "claude_code",
        character: "claude_code",
        project: "daily",
        projectTitle: "Daily",
        state: "idle",
        target: { kind: "project", id: "daily" },
        pending: 0,
      },
    ];
    const preview = withCastPreview(base);
    expect(preview.map((a) => a.character)).toEqual(["agy", "claude_code", "codex", "dsh"]);
    expect(preview.filter((a) => a.id.startsWith("preview:")).every((a) => a.state === "idle")).toBe(true);
    expect(preview.length).toBeLessThanOrEqual(MAX_ACTORS);
  });
});
