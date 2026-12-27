import { currentLanguage, tx } from "../i18n";
import { formatClockTime } from "../api/format";
import type {
  FeatureState,
  NeedsYouItem,
  ProjectState,
  ProjectSummary,
  Snapshot,
  UtcTime,
} from "../api/types";
import { orderedProjects } from "../components/Sidebar";
import { demoGap, demoGapLine } from "./demoGap";
import { planSteps } from "./project";
import { closedStepNeeds, isHidden } from "./snooze";
import { heldBy, hostQuietSince } from "./claim";
import { attentionSteps, movingStepsOf, shownNeeds } from "./counts";

export { isMoving, isStalled, sentBackUnattended } from "./moving";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

export const DONE_CAP = 4;

export interface EtaBar {
  share: number;
  lateS: number;
  paused: boolean;
  earliest: UtcTime;
  latest: UtcTime;
}

export interface MovingStep {
  project: ProjectSummary;
  feature: FeatureState;
  harness: string | undefined;
  startedAt: UtcTime | undefined;
  bar: EtaBar | undefined;
  note: string | undefined;
  lastWord: UtcTime | undefined;
  hostHeard: UtcTime | undefined;
}

export type StalledAgent = "quiet" | "lost" | "none" | "paused" | "sent_back" | "silent" | "abandoned";

export interface StalledStep {
  feature: FeatureState;
  agent: StalledAgent;
  since: UtcTime | undefined;
  lateS: number;
  due: UtcTime | undefined;
  needId: string | undefined;
  blocking?: boolean;
  missedDeadline?: boolean;
}

export interface RiskChip {
  text: string;
  level: "red" | "amber";
  why?: string;
}

export interface StalledGroup {
  project: ProjectSummary;
  risks: RiskChip[];
  steps: StalledStep[];
}

export interface NeedRow {
  need: NeedsYouItem;
  project: ProjectSummary | undefined;
  holds: string[];
  defaultAt: UtcTime | undefined;
  defaultLabel: string | undefined;
  waiting: string[];
}

export interface DoneItem {
  key: string;
  kind: "accepted" | "done";
  title: string;
  project: ProjectSummary;
  ts: UtcTime | undefined;
}

export interface NextItem {
  project: ProjectSummary;
  feature: FeatureState;
  more: number;
}

export interface NowBoard {
  needs: NeedRow[];
  closed: NeedRow[];
  moving: MovingStep[];
  stalled: StalledGroup[];
  unattended: StalledGroup[];
  done: DoneItem[];
  next: NextItem[];
}

const FINISHED = new Set<FeatureState["progress"]>(["done", "verified", "dropped"]);

function ms(value: string | undefined): number {
  return value ? Date.parse(value) : Number.NaN;
}

export function etaBar(feature: FeatureState, now: UtcTime): EtaBar | undefined {
  const eta = feature.eta;
  if (!eta) return undefined;
  const window = eta.likely_finish ?? eta.agent_finish;
  const start = ms(eta.anchor);
  const end = ms(window.latest);
  const at = ms(now);
  if ([start, end, at].some(Number.isNaN)) return undefined;
  const span = end - start;
  const share = span > 0 ? Math.max(0, Math.min(1, (at - start) / span)) : 1;
  return {
    share: eta.late_by_s > 0 ? 1 : share,
    lateS: Math.max(0, eta.late_by_s),
    paused: eta.paused || feature.paused,
    earliest: window.earliest,
    latest: window.latest,
  };
}

export function lateText(seconds: number): string {
  const delta = seconds * 1000;
  if (delta >= DAY) return tx("time.day", { n: Math.floor(delta / DAY) });
  if (delta >= HOUR) return tx("time.hour", { n: Math.floor(delta / HOUR) });
  return tx("time.min", { n: Math.max(1, Math.floor(delta / MINUTE)) });
}

export function dueText(due: UtcTime, now: UtcTime): string {
  const at = ms(due);
  const base = ms(now);
  if (Number.isNaN(at) || Number.isNaN(base)) return "";
  const date = new Date(at);
  const today = new Date(base);
  if (date.toDateString() === today.toDateString()) return formatClockTime(due);
  const locale = currentLanguage();
  if (at - base < 6 * DAY) return new Intl.DateTimeFormat(locale, { weekday: "short" }).format(date);
  return new Intl.DateTimeFormat(locale, { day: "numeric", month: "short" }).format(date);
}

export function windowText(bar: EtaBar, now?: string): string {
  const a = formatClockTime(bar.earliest);
  const b = formatClockTime(bar.latest);
  if (!a || !b) return "";
  if (now !== undefined && a !== b && ms(bar.earliest) <= ms(now) && ms(now) < ms(bar.latest)) {
    return tx("eta.by", { t: b });
  }
  return a === b ? tx("dash.done_at", { t: a }) : tx("dash.done_at", { t: `${a}–${b}` });
}

export function latestNote(project: ProjectState, feature: FeatureState): string | undefined {
  const since = ms(feature.eta?.anchor);
  for (const item of project.activity ?? []) {
    if (item.node !== feature.node || item.msg?.key !== "act.pulse") continue;
    if (!Number.isNaN(since) && ms(item.ts) < since) return undefined;
    const message = item.msg.args?.message;
    return message?.t === "text" && message.v.trim() ? message.v.trim() : undefined;
  }
  return undefined;
}

function harnessOf(project: ProjectState, feature: FeatureState): string | undefined {
  return feature.session ? project.sessions[feature.session]?.harness : undefined;
}

function stalledAgent(project: ProjectState, feature: FeatureState): StalledAgent {
  if (feature.claim) {
    if (feature.phase === "sent_back") return "sent_back";
    if (feature.claim.state === "free") return "abandoned";
    if (feature.claim.state === "stalled") return "silent";
  }
  if (feature.liveness === "lost") return "lost";
  if (feature.phase === "sent_back") return "sent_back";
  if (feature.paused) return "paused";
  if (!feature.session || !project.sessions[feature.session]) return "none";
  return "quiet";
}

function stepLateness(feature: FeatureState, now: UtcTime) {
  const etaLate = feature.claim?.state === "free" ? 0 : feature.eta?.late_by_s ?? 0;
  const deadline = ms(feature.deadline);
  const at = ms(now);
  const deadlineLate =
    !Number.isNaN(deadline) && !Number.isNaN(at) && at > deadline ? Math.floor((at - deadline) / 1000) : 0;
  const lateS = Math.max(etaLate, deadlineLate);
  return { lateS, due: lateS > 0 ? undefined : feature.deadline, missedDeadline: deadlineLate > 0 };
}

export function riskChips(project: ProjectState): RiskChip[] {
  const usage = project.summary.budget;
  const budget = project.policy.value.budget;
  const chips: RiskChip[] = [];
  const level = (used: number, limit: number, over: boolean): RiskChip["level"] | null => {
    if (limit <= 0 || used <= 0) return null;
    if (over) return "red";
    return used * 5 >= limit * 4 ? "amber" : null;
  };
  const gap = level(usage.demo_gap_s, budget.max_demo_gap_s, usage.demo_gap_s >= budget.max_demo_gap_s);
  if (gap) {
    const full = demoGap(project);
    chips.push({
      level: gap,
      text: tx("dash.risk.demo_gap", { d: lateText(usage.demo_gap_s) }),
      ...(full ? { why: demoGapLine(full) } : {}),
    });
  }
  const guesses = level(
    usage.speculative_features,
    budget.max_speculative_features,
    usage.speculative_features > budget.max_speculative_features,
  );
  if (guesses) {
    chips.push({
      level: guesses,
      text: tx("dash.risk.guesses", { n: usage.speculative_features, limit: budget.max_speculative_features }),
    });
  }
  const slices = level(usage.pending_slices, budget.max_pending_slices, usage.pending_slices >= budget.max_pending_slices);
  if (slices) chips.push({ level: slices, text: tx("dash.risk.slices", { n: usage.pending_slices }) });
  return chips;
}

export function runnableSteps(project: ProjectState): FeatureState[] {
  const finished = (node: string) => {
    const dependency = project.features[node];
    return !dependency || dependency.progress === "done" || dependency.progress === "verified";
  };
  return planSteps(project.features)
    .map((step) => step.feature)
    .filter(
      (feature) =>
        feature.progress === "planned" &&
        feature.gate === "open" &&
        !feature.paused &&
        feature.liveness !== "lost" &&
        feature.depends_on.every(finished),
    );
}

export function ulidTime(id: string): number {
  const alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
  if (id.length < 10) return Number.NaN;
  let value = 0;
  for (const char of id.slice(0, 10).toUpperCase()) {
    const digit = alphabet.indexOf(char);
    if (digit < 0) return Number.NaN;
    value = value * 32 + digit;
  }
  return value;
}

function eventTime(ids: (string | undefined)[], since: UtcTime | undefined, now: UtcTime): UtcTime | undefined {
  const low = ms(since);
  const high = ms(now) + MINUTE;
  for (const id of ids) {
    if (!id) continue;
    const at = ulidTime(id);
    if (Number.isNaN(at) || at > high || (!Number.isNaN(low) && at <= low)) continue;
    return new Date(at).toISOString();
  }
  return undefined;
}

function needRow(snapshot: Snapshot, need: NeedsYouItem): NeedRow {
  const project = snapshot.state.projects[need.project];
  const holds = need.unblocks
    .map((node) => project?.features[node])
    .filter((feature): feature is FeatureState => Boolean(feature) && !FINISHED.has(feature!.progress))
    .map((feature) => feature.title);
  const decision = project?.decisions[need.source];
  const pending = decision?.lifecycle === "open" && project?.policy.value.allow_timeouts !== false;
  const defaultAt = pending ? decision?.default_at : undefined;
  const defaultLabel = defaultAt
    ? decision?.card.options.find((option) => option.id === decision.card.recommended.option)?.label
    : undefined;
  const waiting = heldBy(project, need).map((feature) => feature.title);
  return { need, project: project?.summary, holds, defaultAt, defaultLabel, waiting };
}

export function nowBoard(snapshot: Snapshot): NowBoard {
  const now = snapshot.state.evaluated_at;
  const since = snapshot.preferences.last_looked_at;
  const needs = shownNeeds(snapshot);
  const projects = orderedProjects(snapshot)
    .map((summary) => snapshot.state.projects[summary.slug])
    .filter((project): project is ProjectState => Boolean(project));

  const moving: MovingStep[] = [];
  const stalled: StalledGroup[] = [];
  const unattended: StalledGroup[] = [];
  const next: NextItem[] = [];
  for (const project of projects) {
    for (const feature of movingStepsOf(project)) {
      moving.push({
        project: project.summary,
        feature,
        harness: harnessOf(project, feature),
        startedAt: feature.eta?.anchor,
        bar: etaBar(feature, now),
        note: latestNote(project, feature),
        lastWord: feature.claim && feature.liveness !== "live" ? feature.claim.last_word : undefined,
        hostHeard: hostQuietSince(project, feature, now),
      });
    }
    const attention = attentionSteps(project, now);
    const toRow = (feature: FeatureState): StalledStep => {
      const rescue = snapshot.needs.find(
        (need) =>
          need.kind === "rescue" &&
          need.project === project.summary.slug &&
          need.node === feature.node &&
          !isHidden(snapshot, need.id),
      );
      const agent = stalledAgent(project, feature);
      const since =
        agent === "abandoned" ? feature.claim?.since : agent === "silent" ? feature.claim?.last_word : undefined;
      return {
        feature, agent, since, ...stepLateness(feature, now),
        blocking: attention.blockers.has(feature.node), needId: rescue?.id,
      };
    };
    if (attention.unattended.length) {
      unattended.push({ project: project.summary, risks: [], steps: attention.unattended.map(toRow) });
    }
    const steps = attention.stalled.map(toRow);
    if (steps.length) {
      steps.sort((a, b) => b.lateS - a.lateS);
      stalled.push({ project: project.summary, risks: riskChips(project), steps });
    }
    const runnable = runnableSteps(project);
    if (runnable[0]) next.push({ project: project.summary, feature: runnable[0], more: runnable.length - 1 });
  }

  const done: DoneItem[] = [];
  const seen = new Set<string>();
  for (const row of snapshot.brief.delivered) {
    const project = row.target.kind === "project" ? snapshot.state.projects[row.target.id] : undefined;
    if (!project || project.summary.archived) continue;
    const delivery = row.source_ids.map((id) => project.deliveries[id]).find(Boolean);
    if (!delivery) continue;
    seen.add(`${project.summary.slug}/${delivery.node}`);
    done.push({
      key: row.id,
      kind: "accepted",
      title: delivery.name,
      project: project.summary,
      ts: eventTime([delivery.review_event, delivery.id], since, now),
    });
  }
  const low = ms(since);
  for (const project of projects) {
    for (const item of project.activity ?? []) {
      if (item.msg?.key !== "act.finished" || !item.node) continue;
      if (!Number.isNaN(low) && ms(item.ts) <= low) continue;
      const key = `${project.summary.slug}/${item.node}`;
      if (seen.has(key)) continue;
      seen.add(key);
      done.push({
        key: `done:${key}`,
        kind: "done",
        title: project.features[item.node]?.title ?? item.detail ?? item.node,
        project: project.summary,
        ts: item.ts,
      });
    }
  }
  done.sort((a, b) => (ms(b.ts) || 0) - (ms(a.ts) || 0));

  return {
    needs: needs.map((need) => needRow(snapshot, need)),
    closed: closedStepNeeds(snapshot)
      .filter((need) => !snapshot.state.projects[need.project]?.summary.archived)
      .map((need) => needRow(snapshot, need)),
    moving,
    stalled,
    unattended,
    done,
    next,
  };
}

export function boardEmpty(board: NowBoard): boolean {
  return !board.needs.length && !board.moving.length && !board.stalled.length && !board.unattended.length && !board.closed.length && !board.done.length && !board.next.length;
}

export function stalledCount(board: NowBoard): number {
  return board.stalled.reduce((total, group) => total + group.steps.length, 0);
}
