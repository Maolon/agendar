import type { ActivityItem, ProjectState, PulseEvidence } from "../api/types";

import { pointLive } from "./points";

type Check = Extract<PulseEvidence, {kind: "check"}>;

export interface Highlight {
  key: string;
  head: ActivityItem;
  history: ActivityItem[];
  failed: Check[];
  rank: number;
}

export function highlights(items: ActivityItem[], state: ProjectState): Highlight[] {
  const rows = new Map<string, Highlight>();
  const seen = new Set<string>();
  items.forEach((item, index) => {
    const point = item.point && state.points?.[item.point];
    const request = item.msg?.key === "act.asked";
    const attempt = item.node && item.attempt ? JSON.stringify([item.node, item.attempt]) : null;
    const key = point ? "point:" + point.id : item.delivery ? "delivery:" + item.delivery :
      !attempt || request || item.report || item.actor_kind === "human" ? "event:" + index : attempt;
    const row = rows.get(key) ?? {key, head: item, history: [], failed: [], rank: 3} as Highlight;
    row.history.push(item);
    if (point && pointLive(state, point)) {
      if (point.held) row.rank = 0;
      else if (!point.applied) row.rank = Math.min(1, row.rank);
    } else if (request) {
      row.rank = Math.min(1, row.rank);
    }
    for (const evidence of item.evidence ?? []) {
      if (evidence.kind !== "check") continue;
      const check = JSON.stringify([attempt, evidence.label]);
      if (attempt && seen.has(check)) continue;
      if (!evidence.passed) {
        row.failed.push(evidence);
        row.rank = Math.min(row.rank, 1);
      }
    }
    for (const evidence of item.evidence ?? []) {
      if (attempt && evidence.kind === "check") seen.add(JSON.stringify([attempt, evidence.label]));
    }
    rows.set(key, row);
  });
  return [...rows.values()].sort((a, b) => a.rank - b.rank || b.head.ts.localeCompare(a.head.ts));
}
