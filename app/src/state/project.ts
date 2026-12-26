import { tx, type MessageKey } from "../i18n";
import { formatFinishWindow, formatWorkRange } from "../api/format";
import { isMoving, isStalled, isWatching } from "./moving";
import type {
  Calibration,
  FeatureState,
  NodePath,
  ProjectForecast,
  ProjectState,
} from "../api/types";

export const PROGRESS_LABEL: Record<FeatureState["progress"], string> = new Proxy(
  {} as Record<FeatureState["progress"], string>,
  { get: (_, progress: string) => tx(`progress.${progress}` as MessageKey) },
);

export interface AgentCounts {
  working: number;
  stalled: number;
  waiting: number;
  idle: number;
}

export interface WorkingBreakdown {
  tracked: number;
  observed: number;
  movingSteps: number;
  total: number;
}

export function workingBreakdown(project: ProjectState): WorkingBreakdown {
  const bound = new Set<string>();
  let movingSteps = 0;
  for (const feature of Object.values(project.features)) {
    if (!feature.paused && isMoving(feature)) {
      movingSteps += 1;
      if (feature.session) bound.add(feature.session);
    }
  }
  const observed = (project.observed_agents ?? []).filter((agent) => agent.state === "working").length;
  return {
    tracked: bound.size,
    observed,
    movingSteps,
    total: Math.max(bound.size + observed, movingSteps),
  };
}

export function agentCounts(project: ProjectState): AgentCounts {
  const working = new Set<string>();
  const connected = new Set<string>();
  const stalled = new Set<string>();
  const asking = new Set<string>();
  let movingSteps = 0;
  for (const feature of Object.values(project.features)) {
    if (!feature.paused && isMoving(feature)) {
      movingSteps += 1;
      if (feature.session) {
        working.add(feature.session);
        if (feature.liveness === "live") connected.add(feature.session);
      }
    } else if (feature.session) {
      if (isStalled(feature) && feature.liveness === "live") {
        stalled.add(feature.session);
      } else if (feature.progress === "doing" && feature.claim?.waiting_on && feature.liveness === "live") {
        asking.add(feature.session);
      }
    }
  }
  for (const session of working) {
    stalled.delete(session);
    asking.delete(session);
  }
  for (const session of stalled) asking.delete(session);
  const rest = Math.max(0, project.summary.active_agents - connected.size);
  const stalledCount = Math.min(stalled.size, rest);
  const waiting = Math.min(asking.size, rest - stalledCount);
  const idle = rest - stalledCount - waiting;
  const observedWorking = (project.observed_agents ?? []).filter((agent) => agent.state === "working").length;
  const totalWorking = Math.max(working.size + observedWorking, movingSteps);
  return { working: totalWorking, stalled: stalledCount, waiting, idle };
}

export function totalAgents(projects: readonly ProjectState[]): AgentCounts {
  const total: AgentCounts = { working: 0, stalled: 0, waiting: 0, idle: 0 };
  for (const project of projects) {
    const counts = agentCounts(project);
    total.working += counts.working;
    total.stalled += counts.stalled;
    total.waiting += counts.waiting;
    total.idle += counts.idle;
  }
  return total;
}

export function workingAgents(project: ProjectState): number {
  return agentCounts(project).working;
}

export function agentsLine({ working, stalled, waiting, idle }: AgentCounts): string | null {
  const parts: string[] = [];
  if (working > 0) parts.push(working === 1 ? tx("agents.working.one") : tx("agents.working.other", { n: working }));
  if (waiting > 0) parts.push(waiting === 1 ? tx("agents.waiting.one") : tx("agents.waiting.other", { n: waiting }));
  if (stalled > 0) parts.push(stalled === 1 ? tx("agents.stalled.one") : tx("agents.stalled.other", { n: stalled }));
  if (parts.length) return parts.join(" · ");
  if (idle > 0) return idle === 1 ? tx("agents.idle.one") : tx("agents.idle.other", { n: idle });
  return null;
}

export function reviewWaiting(project: ProjectState): Set<string> {
  const nodes = new Set<string>();
  for (const delivery of Object.values(project.deliveries)) {
    if (delivery.superseded_by || delivery.review !== "pending") continue;
    const feature = project.features[delivery.node];
    if (!feature || feature.progress === "dropped") continue;
    nodes.add(delivery.node);
  }
  return nodes;
}

export function waitsForReview(feature: FeatureState, waiting: ReadonlySet<string>): boolean {
  if (feature.phase === "in_review") return true;
  return (feature.progress === "done" || feature.progress === "verified") && waiting.has(feature.node);
}

const FINISHED_PROGRESS = new Set<FeatureState["progress"]>(["done", "verified", "dropped"]);

export function isStale(feature: FeatureState): boolean {
  if (FINISHED_PROGRESS.has(feature.progress)) return false;
  if (feature.phase === "in_review" || feature.paused) return false;
  if (feature.dormant === true) return true;
  return feature.claim ? feature.claim.state === "free" : feature.liveness === "lost";
}

export function isOverdue(feature: FeatureState): boolean {
  if (feature.kind === "watch") return false;
  return !isStale(feature) && feature.progress === "doing" && feature.claim?.state === "stalled";
}

export function isActive(feature: FeatureState): boolean {
  return isMoving(feature) && !isStale(feature);
}

export function watchingCount(project: ProjectState): number {
  if (project.summary.watching_count !== undefined) return project.summary.watching_count;
  return Object.values(project.features).filter(isWatching).length;
}

export function staleCount(project: ProjectState): number {
  if (project.summary.stale_steps !== undefined) return project.summary.stale_steps;
  const counted = Object.values(project.features).filter(isStale).length;
  return Math.max(counted, project.summary.stopped_steps ?? 0);
}

export function lastActivity(feature: FeatureState, pulse?: string): number {
  const times = [pulse, feature.claim?.last_word, feature.watching_since, feature.eta?.anchor]
    .map((value) => (value ? Date.parse(value) : Number.NaN))
    .filter((value) => !Number.isNaN(value));
  return times.length ? Math.max(...times) : Number.NaN;
}

export function byFreshness(pulseOf: (feature: FeatureState) => string | undefined) {
  return (a: FeatureState, b: FeatureState): number => {
    const left = lastActivity(a, pulseOf(a));
    const right = lastActivity(b, pulseOf(b));
    const l = Number.isNaN(left) ? Number.NEGATIVE_INFINITY : left;
    const r = Number.isNaN(right) ? Number.NEGATIVE_INFINITY : right;
    return r - l || a.title.localeCompare(b.title);
  };
}

export interface PlanStep {
  feature: FeatureState;
  depth: number;
}

export function planSteps(features: Record<NodePath, FeatureState>): PlanStep[] {
  const list = Object.values(features);
  const index = new Map(list.map((feature, position) => [feature.node, position]));
  const depths = new Map<string, number>();
  const visiting = new Set<string>();

  const depthOf = (node: string): number => {
    const known = depths.get(node);
    if (known !== undefined) return known;
    const feature = features[node];
    if (!feature) return 0;
    if (visiting.has(node)) return 0;
    visiting.add(node);
    let depth = 0;
    for (const dependency of feature.depends_on) {
      if (dependency === node || !features[dependency]) continue;
      depth = Math.max(depth, depthOf(dependency) + 1);
    }
    visiting.delete(node);
    depths.set(node, depth);
    return depth;
  };

  return list
    .map((feature) => ({ feature, depth: depthOf(feature.node) }))
    .sort((a, b) => {
      if (a.depth !== b.depth) return a.depth - b.depth;
      return (index.get(a.feature.node) ?? 0) - (index.get(b.feature.node) ?? 0);
    });
}

export function gateLabel(gate: string): string {
  const key = `gate.${gate}`;
  return key === "gate.open" || key === "gate.awaiting_decision" || key === "gate.awaiting_upstream"
    ? tx(key)
    : gate.replace("_", " ");
}

export function unblockLabels(feature: FeatureState, project: ProjectState): string[] {
  return feature.unblocks.map((node) => project.features[node]?.title ?? node);
}

export function ratioFactor(ratioMilli: number): string {
  return (ratioMilli / 1000).toFixed(2).replace(/0+$/, "").replace(/\.$/, "");
}

export interface EtaClaims {
  text: string;
  agent: string;
  ratio: string;
  title: string;
}

export function etaClaims(feature: FeatureState, now?: string): EtaClaims {
  const text = etaText(feature, now);
  const eta = feature.eta;
  const empty = { text, agent: "", ratio: "", title: text };
  if (!eta) return empty;
  const likely = eta.likely_finish ? formatFinishWindow(eta.likely_finish) : "";
  const claimed = formatFinishWindow(eta.agent_finish);
  const agent = likely && claimed && claimed !== likely ? tx("eta.agent_says", { t: claimed }) : "";
  const ratio = eta.ratio_milli && likely ? `${ratioFactor(eta.ratio_milli)}×` : "";
  const title = [text, agent, ratio ? tx("eta.adjusted", { r: ratio }) : ""].filter(Boolean).join(" · ");
  return { text, agent, ratio, title };
}

export function etaText(feature: FeatureState, now?: string): string {
  const eta = feature.eta;
  if (feature.paused) return tx("eta.paused");
  if (!eta) return "";
  if (eta.paused) return tx("eta.on_hold");
  if (eta.late_by_s > 0) {
    const minutes = Math.round(eta.late_by_s / 60);
    const late =
      minutes >= 60
        ? tx("time.hour_min", { h: Math.floor(minutes / 60), m: minutes % 60 })
        : tx("time.min", { n: minutes });
    return tx("eta.late", { d: late });
  }
  const window = eta.likely_finish ?? eta.agent_finish;
  const finish = formatFinishWindow(window, now);
  if (finish && finish === formatFinishWindow(window)) return tx("eta.at", { t: finish });
  return finish;
}

export function projectEtaLabel(project: ProjectState): string {
  const features = Object.values(project.features);
  if (features.some((feature) => feature.paused)) {
    const running = features.some(
      (feature) => feature.progress === "doing" && !feature.paused && feature.eta && !feature.eta.paused,
    );
    if (!running) return tx("eta.paused");
  }
  let earliest: string | undefined;
  for (const feature of features) {
    if (feature.progress !== "doing" || feature.paused || !feature.eta || feature.eta.paused) {
      continue;
    }
    const range = feature.eta.likely_finish ?? feature.eta.agent_finish;
    if (!range) continue;
    if (!earliest || Date.parse(range.earliest) < Date.parse(earliest)) earliest = range.earliest;
  }
  if (earliest) return formatFinishWindow({ earliest, latest: earliest });
  const held = features.some((feature) => feature.eta?.paused);
  return held ? tx("eta.held") : "";
}

export function projectFinishLabel(project: ProjectState): string {
  const forecast = project.stats?.forecast;
  if (forecast?.finish) return formatFinishWindow(forecast.finish);
  if (forecast) return forecast.work_ms[1] > 0 ? tx("eta.left", { work: formatWorkRange(forecast.work_ms) }) : "";
  const fallback = projectEtaLabel(project);
  return fallback === tx("eta.paused") || fallback === tx("eta.held") ? fallback : "";
}

export function forecastBasis(forecast: ProjectForecast): string {
  const open =
    forecast.open_steps === 1 ? tx("fb.open.one") : tx("fb.open.other", { n: forecast.open_steps });
  const split = forecast.agents > 1 ? tx("fb.split", { n: forecast.agents }) : "";
  const idle = forecast.agents === 0 ? tx("fb.idle") : "";
  return tx("fb.basis", {
    open,
    pace: formatWorkRange(forecast.step_ms),
    n: forecast.basis_steps,
    split,
    idle,
  });
}

export function calibrationLine(calibrations: Calibration[]): string {
  const usable = calibrations.filter((item) => item.samples > 0 && item.ratio_milli > 0);
  if (!usable.length) {
    return tx("plan.no_calibration");
  }
  const main = usable.reduce((best, item) => (item.samples > best.samples ? item : best));
  const factor = main.ratio_milli / 1000;
  const harness = main.harness.replace("_", " ");
  if (factor < 0.95) {
    return tx("plan.calibration_faster", { pct: Math.round((1 - factor) * 100), n: main.samples, harness });
  }
  if (factor > 1.05) {
    return tx("plan.calibration_slower", { x: ratioFactor(main.ratio_milli), n: main.samples, harness });
  }
  return tx("plan.calibration_close", { n: main.samples, harness });
}
