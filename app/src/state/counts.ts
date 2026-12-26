import type { FeatureState, NeedsYouItem, ProjectState, Snapshot } from "../api/types";
import { isMoving, isStalled, isUnattended } from "./moving";
import { agentCounts, planSteps, totalAgents, type AgentCounts } from "./project";
import { activeNeeds } from "./snooze";

export function shownNeeds(snapshot: Snapshot): NeedsYouItem[] {
  return activeNeeds(snapshot).filter((need) => !snapshot.state.projects[need.project]?.summary.archived);
}

export function liveProjects(snapshot: Snapshot): ProjectState[] {
  return Object.values(snapshot.state.projects).filter((project) => !project.summary.archived);
}

export function movingStepsOf(project: ProjectState): FeatureState[] {
  return planSteps(project.features)
    .map((step) => step.feature)
    .filter(isMoving);
}

export function attentionSteps(project: ProjectState, now: string) {
  const stalled: FeatureState[] = [];
  const unattended: FeatureState[] = [];
  const blockers = new Set(Object.values(project.features)
    .filter((step) => step.gate === "awaiting_upstream" && !step.paused &&
      !["done", "verified", "dropped"].includes(step.progress))
    .flatMap((step) => step.depends_on));
  for (const { feature } of planSteps(project.features)) {
    if (isUnattended(feature)) {
      const overdue = feature.deadline && Date.parse(feature.deadline) <= Date.parse(now);
      (overdue || blockers.has(feature.node) ? stalled : unattended).push(feature);
    } else if (isStalled(feature)) stalled.push(feature);
  }
  return { stalled, unattended, blockers };
}

export function hasMovingWork(project: ProjectState): boolean {
  return movingStepsOf(project).length > 0 || agentCounts(project).working > 0;
}

export function needsOwner(project: ProjectState): boolean {
  return project.summary.needs_count > 0 || agentCounts(project).waiting > 0;
}

export function isQuietProject(project: ProjectState): boolean {
  return project.summary.variance === "quiet" && !needsOwner(project) && !hasMovingWork(project);
}

export type ProjectGroup = "moving" | "still" | "quiet";

export function projectGroup(project: ProjectState): ProjectGroup {
  if (hasMovingWork(project)) return "moving";
  return isQuietProject(project) ? "quiet" : "still";
}

export interface BoardCounts {
  needs: number;
  movingSteps: number;
  stalledSteps: number;
  projects: number;
  movingProjects: number;
  stillProjects: number;
  quietProjects: number;
  agents: AgentCounts;
}

export function boardCounts(snapshot: Snapshot): BoardCounts {
  const projects = liveProjects(snapshot);
  const counts: BoardCounts = {
    needs: shownNeeds(snapshot).length,
    movingSteps: 0,
    stalledSteps: 0,
    projects: projects.length,
    movingProjects: 0,
    stillProjects: 0,
    quietProjects: 0,
    agents: totalAgents(projects),
  };
  for (const project of projects) {
    counts.movingSteps += movingStepsOf(project).length;
    counts.stalledSteps += attentionSteps(project, snapshot.state.evaluated_at).stalled.length;
    const group = projectGroup(project);
    if (group === "moving") counts.movingProjects += 1;
    else if (group === "quiet") counts.quietProjects += 1;
    else counts.stillProjects += 1;
  }
  return counts;
}
