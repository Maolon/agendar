import { describe, expect, it } from "vitest";
import { ACTOR_VOCAB, ActorInputBuilder, FIGURE_H } from "../plugins/actorInput";
import { buildStudioScene } from "../studio/scene";
import { actorPlacement, deriveActors, settleStudio, syncStudio, type SimActor, type StudioSim } from "../studio/fsm";
import { CHAR_H, project, TW } from "../studio/projection";
import { studioSnapshot } from "./studioFixtures";

function simulation(): StudioSim {
  const snapshot = studioSnapshot();
  const actors = deriveActors(snapshot);
  const scene = buildStudioScene(snapshot, actors, null);
  return settleStudio(syncStudio(scene.layout, actors));
}

const allRigs = new Set(ACTOR_VOCAB.rigKeys.map((_, index) => index));

describe("studio.actors/1 input builder", () => {
  it("builds opaque positional records with vocabulary rig and clip indices", () => {
    const sim = simulation();
    const builder = new ActorInputBuilder();
    const built = builder.build(sim, { scale: 1.5, still: false, declaredRigs: allRigs });
    expect(built.length).toBe(sim.actors.filter((actor) => actor.phase !== "hidden").length);
    expect(new Set(built.map((entry) => entry.input.id)).size).toBe(built.length);
    expect(built.every((entry) => entry.input.id.length <= 16 && entry.input.id !== entry.actorId)).toBe(true);

    const s1 = built.find((entry) => entry.actorId === "s1")!;
    expect(ACTOR_VOCAB.rigKeys[s1.input.rig]).toBe("claude_code");
    expect(s1.input).toMatchObject({
      clip: "sit_work",
      posture: "sit",
      facing: "up",
      scale: 1.5,
      figureH: FIGURE_H,
      props: [],
      still: false,
      look: { mode: "rest" },
    });
    const actor = sim.actors.find((entry) => entry.id === "s1")!;
    const place = actorPlacement(actor);
    const feet = project(place.x, place.z);
    feet.y += place.sink * CHAR_H;
    expect(s1.input.feet).toEqual(feet);
    expect(s1.input.sortKey).toBe(place.sortKey);
    expect(s1.input.seed).toBeTypeOf("number");

    const again = builder.build(sim, { scale: 1.5, still: true, declaredRigs: allRigs });
    expect(again.map((entry) => entry.input.id)).toEqual(built.map((entry) => entry.input.id));
    expect(again.every((entry) => entry.input.still)).toBe(true);
  });

  it("uses only declared rigs and otherwise leaves the actor to sprite fallback", () => {
    const sim = simulation();
    const built = new ActorInputBuilder().build(sim, {
      scale: 1,
      still: false,
      declaredRigs: new Set([ACTOR_VOCAB.rigKeys.indexOf("codex")]),
    });
    expect(built.map((entry) => entry.actorId)).toEqual(["s3"]);
    expect(ACTOR_VOCAB.rigKeys[built[0]!.input.rig]).toBe("codex");
  });

  it("maps walking to semantic clips and stage-reference velocity/walked", () => {
    const sim = simulation();
    const walker = sim.actors[0]!;
    const changed: SimActor = {
      ...walker,
      pos: { x: 1, z: 1 },
      phase: "walk",
      path: [{ x: 2, z: 1 }],
      facing: "right",
      runDone: 0,
      runLen: 1,
      walked: 1.25,
      blockedMs: 0,
      cornerMs: 0,
      stuckMs: 0,
    };
    const walking = { ...sim, actors: [changed] };
    const built = new ActorInputBuilder().build(walking, { scale: 2, still: false, declaredRigs: allRigs });
    expect(built[0]!.input).toMatchObject({ clip: "walk", posture: "stand", facing: "right" });
    expect(built[0]!.input.motion.vx).toBeGreaterThan(0);
    expect(built[0]!.input.motion.vy).toBe(0);
    expect(built[0]!.input.motion.walked).toBe(1.25 * TW);
  });
});
