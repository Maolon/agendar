import type { CardinalFacing } from "../api/types";
import type { ClipName } from "../studio/motion";
import clipMapJson from "./clip-map-v1.json";

export type FacingRule = CardinalFacing | "keep" | "not_up" | "side";

export interface ClipRule {
  clip: string;
  facing: FacingRule;
  talking?: string;
}

export interface SimClipRule extends ClipRule {
  reading?: ClipRule;
  seated?: ClipRule;
}

export interface ClipMapV1 {
  format: "agendar-plugin-clipmap/1";
  vocab: "agendar-plugin-vocab/1";
  simClips: Record<ClipName, SimClipRule>;
}

export const CLIP_MAP_V1 = clipMapJson as ClipMapV1;

export interface SimClipState {
  clip: ClipName;
  facing: CardinalFacing;
  seated: boolean;
  talking: boolean;
  reading: boolean;
}

export interface SemanticClip {
  clip: string;
  facing: CardinalFacing;
  posture: "stand" | "sit";
}

function applyFacing(rule: FacingRule, facing: CardinalFacing): CardinalFacing {
  if (rule === "keep") return facing;
  if (rule === "not_up") return facing === "up" ? "down" : facing;
  if (rule === "side") return facing === "left" || facing === "right" ? facing : "right";
  return rule;
}

export function mapSimClip(state: SimClipState, map: ClipMapV1 = CLIP_MAP_V1): SemanticClip {
  const posture = state.seated ? "sit" : "stand";
  const base = map.simClips[state.clip] as SimClipRule | undefined;
  if (!base) return { clip: "idle", facing: state.facing, posture };
  const rule: ClipRule = (state.seated && base.seated) || (state.reading && base.reading) || base;
  const clip = state.talking && rule.talking ? rule.talking : rule.clip;
  return { clip, facing: applyFacing(rule.facing, state.facing), posture };
}
