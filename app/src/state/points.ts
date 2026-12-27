import type { DecisionPoint, ProjectState } from "../api/types";

export function pointLive(project: ProjectState, p: DecisionPoint) {
  const step = project.features[p.node];
  return !project.summary.archived && step?.attempt === p.attempt && step.progress === "doing" &&
    p.outcome !== "aborted" && p.outcome !== "reverted";
}

export function smallPoint(p: DecisionPoint) {
  return !p.held && !p.report.costly && !p.report.user_visible && !p.report.scope_change;
}
