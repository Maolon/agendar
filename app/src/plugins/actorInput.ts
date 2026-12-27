import type { ActorIn } from "./v1";
import { mapSimClip } from "./clipMap";
import vocabJson from "./vocab-v1.json";
import {
  activeChatBubble,
  actorPlacement,
  actorSeed,
  clipOf,
  speedFactor,
  WALK_TILES_PER_S,
  type SimActor,
  type StudioSim,
} from "../studio/fsm";
import { isReadingBook } from "../studio/motion";
import { CHAR_H, project, TD, TW } from "../studio/projection";

export const ACTOR_VOCAB = {
  rigKeys: vocabJson.rigKeys.map((entry) => entry.name),
  socketNames: vocabJson.sockets.map((entry) => entry.name),
  eventNames: vocabJson.events.map((entry) => entry.name),
  propNames: [] as string[],
} as const;

export const FIGURE_H = CHAR_H * (186 / 208);
export const MAX_TICK_ACTORS = 64;

export interface BuiltActorInput {
  actorId: string;
  input: ActorIn;
}

export interface ActorInputOptions {
  scale: number;
  still: boolean;
  declaredRigs: ReadonlySet<number>;
  actorStill?: (actor: SimActor) => boolean;
  lookTarget?: { x: number; y: number };
}

export class ActorInputBuilder {
  private readonly ids = new Map<string, string>();
  private nextId = 0;

  build(sim: StudioSim, options: ActorInputOptions): BuiltActorInput[] {
    const visible = sim.actors.filter((actor) => actor.phase !== "hidden");
    if (visible.length > MAX_TICK_ACTORS) throw new Error("studio.actors/1 accepts at most 64 actors");
    const out: BuiltActorInput[] = [];
    for (const actor of visible) {
      const rig = this.rigFor(actor, options.declaredRigs);
      if (rig === null) continue;
      out.push({ actorId: actor.id, input: this.actor(sim, actor, rig, options) });
    }
    return out;
  }

  private idFor(actorId: string): string {
    let id = this.ids.get(actorId);
    if (!id) {
      id = `a${this.nextId}`;
      this.nextId += 1;
      this.ids.set(actorId, id);
    }
    return id;
  }

  private rigFor(actor: SimActor, declared: ReadonlySet<number>): number | null {
    const precedence = [...new Set([actor.character, actor.harness, "default", "fallback"])];
    for (const key of precedence) {
      const index = ACTOR_VOCAB.rigKeys.indexOf(key);
      if (index >= 0 && declared.has(index)) return index;
    }
    return null;
  }

  private actor(
    sim: StudioSim,
    actor: SimActor,
    rig: number,
    options: ActorInputOptions,
  ): ActorIn {
    const timeMs = sim.timeMs;
    const clip = clipOf(actor, timeMs);
    const place = actorPlacement(actor);
    const talking = activeChatBubble(sim, actor)?.speaking === true;
    const semantic = mapSimClip({
      clip,
      facing: actor.facing,
      seated: place.seated,
      talking,
      reading: clip === "browse" && isReadingBook(actorSeed(actor), actor.phaseMs, 4),
    });
    const feet = project(place.x, place.z);
    feet.y += place.sink * CHAR_H;
    const next = actor.path[0];
    const walking = semantic.clip === "walk" && next;
    const dx = walking ? next.x - actor.pos.x : 0;
    const dz = walking ? next.z - actor.pos.z : 0;
    const length = Math.hypot(dx, dz) || 1;
    const speed = walking ? WALK_TILES_PER_S * speedFactor(actor.runDone, actor.runLen) : 0;
    const lookTarget = semantic.clip === "gaze" ? options.lookTarget : undefined;
    return {
      id: this.idFor(actor.id),
      rig,
      posture: semantic.posture,
      facing: semantic.facing,
      clip: semantic.clip,
      clipMs: Math.max(0, timeMs - actor.clipStart),
      talking,
      still: options.still || options.actorStill?.(actor) === true,
      feet,
      figureH: FIGURE_H,
      sortKey: place.sortKey,
      scale: options.scale,
      motion: {
        vx: (dx / length) * speed * TW,
        vy: (dz / length) * speed * TD,
        ax: 0,
        ay: 0,
        walked: actor.walked * TW,
      },
      look: lookTarget
        ? { mode: "target", x: lookTarget.x, y: lookTarget.y }
        : { mode: place.seated ? "rest" : "idle" },
      props: [],
      seed: actorSeed(actor),
    };
  }
}
