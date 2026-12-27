import { tx } from "../i18n";
import type { FeatureState, ProjectState } from "../api/types";
import { lateText } from "./now";
import { isStale, reviewWaiting } from "./project";

export const DELIVER_COMMAND = "agendar deliver";

export interface DemoGap {
  gapS: number;
  limitS: number;
  over: boolean;
  steps: FeatureState[];
  review: boolean;
}

export function demoGap(project: ProjectState): DemoGap | null {
  const gapS = project.summary.budget.demo_gap_s;
  const limitS = project.policy.value.budget.max_demo_gap_s;
  if (gapS <= 0 || limitS <= 0) return null;
  const features = Object.values(project.features);
  const byTitle = (list: FeatureState[]) => [...list].sort((a, b) => a.title.localeCompare(b.title));
  const doing = features.filter((feature) => feature.progress === "doing" && !isStale(feature));
  const node = project.summary.budget.demo_gap_node;
  const core = node ? project.features[node] : undefined;
  const named = core && !isStale(core) ? core : undefined;
  const review = !named && doing.length === 0;
  let steps: FeatureState[] = [];
  if (named) {
    steps = [named, ...byTitle(doing.filter((feature) => feature !== named))];
  } else if (review) {
    const waiting = reviewWaiting(project);
    steps = byTitle(features.filter((feature) => feature.progress === "done" && waiting.has(feature.node)));
    if (!steps.length) return null;
  }
  return { gapS, limitS, over: gapS >= limitS, steps, review };
}

export function demoGapWhat(gap: DemoGap): string {
  return tx("gap.what", { d: lateText(gap.gapS), limit: lateText(gap.limitS) });
}

const TITLE_MAX = 40;

function shortTitle(title: string): string {
  const chars = Array.from(title);
  return chars.length <= TITLE_MAX ? title : `${chars.slice(0, TITLE_MAX - 1).join("").trimEnd()}…`;
}

export function demoGapWho(gap: DemoGap): string {
  const first = gap.steps[0];
  if (!first) return "";
  const more = gap.steps.length - 1;
  const kind = gap.review ? "review" : "doing";
  const x = shortTitle(first.title);
  return more > 0 ? tx(`gap.${kind}.other`, { x, n: more }) : tx(`gap.${kind}.one`, { x });
}

export function demoGapClear(gap: DemoGap): string {
  return gap.review ? tx("gap.clear.review") : tx("gap.clear.deliver");
}

export function demoGapHint(gap: DemoGap): string | undefined {
  return gap.review ? undefined : tx("gap.hint", { cmd: DELIVER_COMMAND });
}

export function demoGapLine(gap: DemoGap): string {
  const who = demoGapWho(gap);
  const clear = demoGapClear(gap);
  return who ? tx("gap.line", { what: demoGapWhat(gap), who, clear }) : `${demoGapWhat(gap)}. ${clear}`;
}
