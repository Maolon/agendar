import { isApiError } from "../api/client";
import type { DropStepsRequest, FeatureState } from "../api/types";
import { tx } from "../i18n";
import { retriedRequests } from "./requests";

export const DROP_NOTE_MAX = 240;

export function canDrop(feature: Pick<FeatureState, "progress">): boolean {
  return feature.progress === "planned" || feature.progress === "doing";
}

export function droppedLabel(feature: Pick<FeatureState, "progress" | "owner_drop">): string {
  const drop = feature.owner_drop;
  if (!drop) return tx("progress.dropped");
  return drop.note ? `${tx("plan.dropped_by_you")} · ${drop.note}` : tx("plan.dropped_by_you");
}

export function refusedIndex(error: unknown): number | null {
  if (!isApiError(error) || !error.field) return null;
  const match = /^\/nodes\/(\d+)$/.exec(error.field);
  return match ? Number(match[1]) : null;
}

export function dropRequests() {
  const send = retriedRequests();
  return <R>(
    project: string,
    nodes: string[],
    note: string,
    drop: (request: DropStepsRequest) => Promise<R>,
  ): Promise<R> => {
    const trimmed = note.trim();
    return send({ project, nodes, ...(trimmed ? { note: trimmed } : {}) }, drop);
  };
}
