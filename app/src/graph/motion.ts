import type { ChangedEvent, FeatureState, UtcTime } from "../api/types";

export const BLIP_REMOVE_MS = 1300;

export const PACKET_REMOVE_MS = 1300;
export const PACKET_STAGGER_MS = 90;
export const SEGMENT_FLASH_MS = 900;
export const UNBLOCK_PACKET_MS = 350;
export const UNBLOCK_BLIP_MS = 1050;
export const UNBLOCK_WINDOW_MS = 60_000;
export const FRESH_MS = 15 * 60 * 1000;
export const PULSE_MEMORY = 256;
export const PULSE_BATCH_LIMIT = 32;

export interface MotionGate {
  preference: boolean;
  reduced: boolean;
  visible: boolean;
  fresh: boolean;
}

export function motionAllowed(gate: MotionGate): boolean {
  return gate.preference && !gate.reduced && gate.visible && gate.fresh;
}

export function isMotionEligible(
  feature: FeatureState | undefined,
  anchor: UtcTime,
  lastActivity?: UtcTime,
): boolean {
  if (!feature) return false;
  if (feature.progress !== "doing") return false;
  if (feature.phase === "in_review") return false;
  if (feature.gate !== "open") return false;
  if (feature.basis === "tainted") return false;
  if (feature.paused) return false;
  if (feature.liveness !== "live") return false;
  if (!lastActivity) return true;
  const anchorMs = Date.parse(anchor);
  const activityMs = Date.parse(lastActivity);
  if (!Number.isFinite(anchorMs) || !Number.isFinite(activityMs)) return true;
  return anchorMs - activityMs <= FRESH_MS;
}

export interface MotionPulse {
  id: string;
  project: string;
  node: string;
  host: string;
  event_ts: UtcTime;
}

export interface PulseBatch {
  pulses: MotionPulse[];
  batch: ChangedEvent["batch"];
  asOf: UtcTime;
}

export function animatablePulses(
  event: ChangedEvent,
  seen: Set<string>,
  eligible: (pulse: ChangedEvent["pulses"][number]) => boolean,
): PulseBatch {
  const batch = { pulses: [] as MotionPulse[], batch: event.batch, asOf: event.as_of };
  if (event.batch === "time" || event.batch === "rebuild") return batch;
  for (const pulse of event.pulses ?? []) {
    if (!pulse || typeof pulse.id !== "string") continue;
    if (seen.has(pulse.id)) continue;
    seen.add(pulse.id);
    if (batch.pulses.length >= PULSE_BATCH_LIMIT) continue;
    if (!eligible(pulse)) continue;
    batch.pulses.push({
      id: pulse.id,
      project: pulse.project,
      node: pulse.node,
      host: pulse.host,
      event_ts: pulse.event_ts,
    });
  }
  pruneSeen(seen);
  return batch;
}

export function pruneSeen(seen: Set<string>, limit = PULSE_MEMORY): void {
  if (seen.size <= limit) return;
  let excess = seen.size - limit;
  for (const id of seen) {
    if (excess <= 0) break;
    seen.delete(id);
    excess -= 1;
  }
}

export interface PlayableUnblock {
  answerId: string;
  project: string;
  from: string;
  released: string[];
}

export function playableUnblock(
  play: { project: string; from: string; released: string[]; answer_id: string; at: number } | null,
  project: string,
  now: number,
): PlayableUnblock | null {
  if (!play) return null;
  if (play.project !== project) return null;
  if (now - play.at > UNBLOCK_WINDOW_MS) return null;
  if (!play.released.length) return null;
  return {
    answerId: play.answer_id,
    project: play.project,
    from: play.from,
    released: [...play.released],
  };
}

export interface PacketPlan {
  from: string;
  to: string;
  path: string;
  delay: number;
}

export function pulsePacketPlan(
  node: string,
  outgoing: readonly string[],
  pathFor: (to: string) => string | undefined,
): PacketPlan[] {
  const plans: PacketPlan[] = [];
  outgoing.forEach((to, index) => {
    const path = pathFor(to);
    if (!path) return;
    plans.push({ from: node, to, path, delay: index * PACKET_STAGGER_MS });
  });
  return plans;
}

export function unblockPacketPlan(
  edges: readonly { from: string; to: string; path: string }[],
  from: string,
  released: readonly string[],
): PacketPlan[] {
  const targets = new Set(released);
  const outgoing = edges.filter((edge) => edge.from === from);
  const fromIsDrawable = outgoing.some((edge) => targets.has(edge.to));
  const chosen = fromIsDrawable
    ? outgoing.filter((edge) => targets.has(edge.to))
    : edges.filter((edge) => targets.has(edge.to));
  return chosen.map((edge, index) => ({
    from: edge.from,
    to: edge.to,
    path: edge.path,
    delay: index * PACKET_STAGGER_MS,
  }));
}
