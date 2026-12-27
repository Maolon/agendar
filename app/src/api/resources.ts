export type ResourceWindow = "five_hours" | "week" | "lifetime";
export type ResourceMode = "observe" | "propose" | "adaptive" | "delegated";
export type ResourceAction =
  | { kind: "declare"; label: string; unit: string; access: string; capability: string; window: ResourceWindow }
  | { kind: "observe"; remaining: number; source: string; at: string; reset?: string; confidence: "measured" | "estimated" | "partial" }
  | { kind: "allocate"; planned: number }
  | { kind: "grant"; mode: ResourceMode; limit: number; session?: string }
  | { kind: "resolve"; conflict: string }
  | { kind: "remove" };

export interface ResourceRequest {
  project: string;
  request_id: string;
  change: { meter: string; base?: string; reason: string; action: ResourceAction };
}

export interface Resource {
  removed?: boolean;
  label: string;
  unit: string;
  access: string;
  capability: string;
  window: ResourceWindow;
  revision: string;
  mode: ResourceMode;
  session: string | null;
  limit: number | null;
  planned: number | null;
  actual: number | null;
  observation: {
    at: string;
    remaining: number;
    source: string;
    confidence: string;
    reset: string | null;
    unassigned_delta: number | null;
  } | null;
  adjustment: string | null;
  conflicts: string[];
  stale: boolean;
  overallocated: boolean;
  history: { id: string; at: string; session: string | null; conflict: boolean;
    change: { base?: string; reason: string; action: {kind: string; unit?: string; planned?: number; limit?: number; total?: number; remaining?: number; status?: string} } }[];
}

export const isHidden = (row: Resource) => !!row.removed && !row.conflicts.length;
export function liveResources(project: { resources?: Record<string, Resource> | undefined }) {
  return Object.entries(project.resources ?? {}).filter(([, row]) => !isHidden(row));
}

export const isPercent = (unit: string) => unit === "%" || unit.toLowerCase() === "percent";

export function historyWithUnits(row: Resource) {
  const units = new Map<string, string>();
  return row.history.map((record) => {
    const unit = record.change.action.unit ?? units.get(record.change.base ?? "") ?? row.unit;
    units.set(record.id, unit);
    return { ...record, unit };
  }).reverse();
}

export function amount(value: number | null | undefined, unit: string) {
  return value == null ? "—" : (value / 1000).toLocaleString(undefined, {maximumFractionDigits: 3}) + (isPercent(unit) ? "%" : " " + unit);
}

export function poolReadings(rows: Resource[]) {
  const readings = new Map<string | null, NonNullable<Resource["observation"]>>();
  for (const {observation: o, stale} of rows) {
    if (!o || stale || o.confidence !== "measured") continue;
    const previous = readings.get(o.reset);
    if (!previous || Date.parse(previous.at) < Date.parse(o.at)) readings.set(o.reset,o);
  }
  const unused = readings.get(null);
  if (unused && Array.from(readings.values()).some((o) => Date.parse(o.at) > Date.parse(unused.at))) readings.delete(null);
  return Array.from(readings.values());
}
