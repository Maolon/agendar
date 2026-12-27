import { useRef, type CSSProperties, type ReactNode } from "react";
import { tx, type MessageKey } from "../i18n";
import { formatFinishWindow, formatWorkRange } from "../api/format";
import type { FeatureState, ProjectState } from "../api/types";
import { forecastBasis, reviewWaiting, watchingCount } from "../state/project";
import { isWatch } from "../state/moving";
import { isRadarCandidate } from "../graph/display";
import { squareState } from "./PlanMap";
import { useElementWidth } from "../hooks/useElementWidth";

const ORDER = ["verified", "done", "review", "doing", "stopped", "you", "todo"] as const;
const LABEL: Record<(typeof ORDER)[number], MessageKey> = {
  verified: "ov.verified",
  done: "ov.done",
  review: "ov.review",
  doing: "ov.doing",
  stopped: "ov.stopped",
  you: "ov.you",
  todo: "ov.todo",
};

export function stepsByState(features: FeatureState[], waiting?: ReadonlySet<string>): FeatureState[] {
  const rank = (feature: FeatureState) => {
    const state = squareState(feature, waiting);
    return state === "dropped" || state === "watching" ? ORDER.length : ORDER.indexOf(state);
  };
  return [...features]
    .filter((feature) => feature.progress !== "dropped" && !isWatch(feature))
    .sort((a, b) => rank(a) - rank(b) || a.title.localeCompare(b.title));
}

const SQUARE_MIN = 8;
const SQUARE_MAX = 12;
const GAP = 2;
const KEEP_FINISHED = 6;

export interface OverviewBar {
  folded: FeatureState[];
  squares: FeatureState[];
  square?: number;
}

const isFinished = (feature: FeatureState, waiting?: ReadonlySet<string>) => {
  const state = squareState(feature, waiting);
  return state === "verified" || state === "done";
};

function lastTouched(feature: FeatureState): string {
  const attempt = feature.attempt ?? "";
  const pulse = feature.last_pulse ?? "";
  return attempt > pulse ? attempt : pulse;
}

export function overviewBar(steps: FeatureState[], width: number, waiting?: ReadonlySet<string>): OverviewBar {
  const finishedOf = (feature: FeatureState) => isFinished(feature, waiting);
  const finished = steps.filter(finishedOf);
  const byTime = () =>
    [...finished].sort((a, b) => lastTouched(a).localeCompare(lastTouched(b)) || a.title.localeCompare(b.title));
  if (steps.length > 0 && finished.length === steps.length) return { folded: byTime(), squares: [] };
  const fits = (width + GAP) / steps.length - GAP >= SQUARE_MIN;
  if (fits || finished.length <= KEEP_FINISHED) return { folded: [], squares: steps };
  const sorted = byTime();
  const squares = [...sorted.slice(-KEEP_FINISHED), ...steps.filter((feature) => !finishedOf(feature))];
  const square = Math.max(2, Math.min(SQUARE_MAX, (width * 0.8 + GAP) / squares.length - GAP));
  return { folded: sorted.slice(0, -KEEP_FINISHED), squares, square };
}

export function ProjectOverview({
  project,
  motion = false,
  onOpenUntouched,
  extra,
}: {
  project: ProjectState;
  motion?: boolean;
  onOpenUntouched?: () => void;
  extra?: ReactNode;
}) {
  const waiting = reviewWaiting(project);
  const all = stepsByState(Object.values(project.features), waiting);
  const watching = watchingCount(project);
  if (!all.length && !watching) return null;
  const untouched = all.filter((feature) => feature.untouched === true);
  const steps = all.filter((feature) => feature.untouched !== true);
  const counts = new Map<string, number>();
  for (const feature of steps) {
    const state = squareState(feature, waiting);
    counts.set(state, (counts.get(state) ?? 0) + 1);
  }
  const finished = (counts.get("verified") ?? 0) + (counts.get("done") ?? 0);
  const summary = tx("ov.summary", { f: finished, n: steps.length });
  const forecast = project.stats?.forecast;
  const forecastLine = forecast?.finish
    ? tx("ov.done_at", { when: formatFinishWindow(forecast.finish) })
    : forecast && forecast.work_ms[1] > 0
      ? tx("ov.left", { work: formatWorkRange(forecast.work_ms) })
      : "";
  return (
    <div className="overview">
      {steps.length ? <Segments steps={steps} summary={summary} motion={motion} waiting={waiting} /> : null}
      <div className="olegend">
        {ORDER.filter((state) => counts.get(state)).map((state) => (
          <span key={state}>
            <i className={`osw ${state}`} aria-hidden="true" />
            <b>{counts.get(state)}</b> {tx(LABEL[state])}
          </span>
        ))}
        {watching > 0 ? (
          <span data-testid="overview-watching">
            <i className="osw watching" aria-hidden="true" />
            <b>{watching}</b> {tx("ov.watching")}
          </span>
        ) : null}
        {untouched.length ? (
          <button
            type="button"
            className="ountouched"
            data-testid="overview-untouched"
            title={tx("ov.untouched_title")}
            disabled={!onOpenUntouched}
            onClick={onOpenUntouched}
          >
            {tx("ov.untouched", { n: untouched.length })}
          </button>
        ) : null}
        {extra}
        {steps.length ? (
          <span className="ototal">
            {summary}
            {watching > 0 ? (
              <span className="owatching">{tx("ov.watching_suffix", { n: watching })}</span>
            ) : null}
            {forecast && forecastLine ? (
              <span className="oforecast" title={forecastBasis(forecast)}>
                {forecastLine}
              </span>
            ) : null}
          </span>
        ) : null}
      </div>
    </div>
  );
}

function Segments({
  steps,
  summary,
  motion,
  waiting,
}: {
  steps: FeatureState[];
  summary: string;
  motion: boolean;
  waiting: ReadonlySet<string>;
}) {
  const barRef = useRef<HTMLSpanElement>(null);
  const bar = overviewBar(steps, useElementWidth(barRef, 720), waiting);
  const folded = bar.folded.length;
  const complete = folded > 0 && bar.squares.length === 0;
  const foldTitle = complete
    ? summary
    : folded === 1
      ? tx("ov.folded.one")
      : tx("ov.folded.other", { n: folded });
  return (
    <span
      ref={barRef}
      className={complete ? "osegs folded complete" : folded ? "osegs folded" : "osegs"}
      role="img"
      aria-label={summary}
      style={bar.square ? ({ "--osq": `${bar.square}px` } as CSSProperties) : undefined}
    >
      {folded ? (
        <span className="ofold" title={foldTitle}>
          {(["verified", "done"] as const).map((state) => {
            const n = bar.folded.filter((feature) => squareState(feature, waiting) === state).length;
            return n ? <i key={state} className={state} style={{ flexGrow: n }} /> : null;
          })}
        </span>
      ) : null}
      {bar.squares.map((feature) => (
        <i
          key={feature.node}
          className={`${squareState(feature, waiting)}${motion && isRadarCandidate(feature) ? " live" : ""}`}
          title={feature.title}
        />
      ))}
    </span>
  );
}
