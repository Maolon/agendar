import { isApiError } from "../api/client";
import { newRequestId } from "../api/format";
import type { DropStepsRequest, FeatureState } from "../api/types";
import { tx } from "../i18n";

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

export function dropRequests(): (project: string, nodes: string[], note: string) => DropStepsRequest {
  let last: { key: string; id: string } | null = null;
  return (project, nodes, note) => {
    const trimmed = note.trim();
    const body = { project, nodes, ...(trimmed ? { note: trimmed } : {}) };
    const key = JSON.stringify(body);
    if (last?.key !== key) last = { key, id: newRequestId() };
    return { request_id: last.id, ...body };
  };
}
