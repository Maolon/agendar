import type { FeatureState } from "../api/types";

const FINISHED = new Set<FeatureState["progress"]>(["done", "verified", "dropped"]);

export function sentBackUnattended(feature: FeatureState): boolean {
  if (feature.progress !== "doing" || feature.phase !== "sent_back") return false;
  const claim = feature.claim;
  if (claim?.waiting_on || claim?.waiting_on_handoff) return false;
  return feature.liveness !== "live" || (claim !== undefined && claim.state !== "held");
}

export function isWatch(feature: FeatureState): boolean {
  return feature.kind === "watch";
}

export function isWatching(feature: FeatureState): boolean {
  if (
    feature.kind !== "watch" ||
    feature.progress !== "doing" ||
    feature.paused ||
    feature.dormant ||
    feature.phase === "in_review"
  ) {
    return false;
  }
  const claim = feature.claim;
  if (!claim) return feature.liveness !== "lost";
  return claim.state === "held" && !claim.waiting_on && !claim.waiting_on_handoff;
}

export function isMoving(feature: FeatureState): boolean {
  if (feature.kind === "watch" || feature.paused || feature.dormant || feature.handoff || feature.waits_on.length > 0) return false;
  if (feature.progress !== "doing" || feature.phase === "in_review") return false;
  if (sentBackUnattended(feature)) return false;
  const claim = feature.claim;
  if (!claim) return feature.liveness === "live";
  return claim.state === "held" && !claim.waiting_on && !claim.waiting_on_handoff;
}

export function isUnattended(feature: FeatureState): boolean {
  return feature.progress === "doing" && feature.phase !== "in_review" && feature.phase !== "sent_back" &&
    !feature.paused && !feature.handoff && !feature.waits_on.length && !isWatch(feature) &&
    !feature.claim?.waiting_on && !feature.claim?.waiting_on_handoff &&
    (feature.claim?.state === "free" || feature.dormant === true);
}

export function isStalled(feature: FeatureState): boolean {
  if (feature.phase === "in_review" || feature.paused || feature.handoff || feature.waits_on.length ||
      feature.claim?.waiting_on || feature.claim?.waiting_on_handoff || isUnattended(feature)) return false;
  if (isWatching(feature)) return false;
  if (sentBackUnattended(feature)) return true;
  if (feature.progress === "doing") {
    const claim = feature.claim;
    if (claim) return claim.state !== "held";
    return feature.liveness !== "live";
  }
  return feature.liveness === "lost" && !FINISHED.has(feature.progress);
}
