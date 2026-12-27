import { tx } from "../i18n";
import { formatClockTime } from "../api/format";
import type { HarnessTokenUsage, ProjectState, ProjectStats, TokenUsage } from "../api/types";
import { agentCounts, workingBreakdown } from "../state/project";

function duration(ms: number): string {
  const minutes = Math.round(ms / 60000);
  if (minutes < 60) return `${minutes} min`;
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return rest ? `${hours}h ${rest}m` : `${hours}h`;
}

function compact(value: number): string {
  if (value < 1_000) return String(value);
  const units: [number, string][] = [
    [1e9, "B"],
    [1e6, "M"],
    [1e3, "K"],
  ];
  const [size, unit] = units.find(([size]) => value >= size)!;
  const scaled = value / size;
  return `${scaled >= 100 ? Math.round(scaled) : scaled.toFixed(1).replace(/\.0$/, "")}${unit}`;
}

const EMPTY = "—";

export type StatKey = "agents" | "finished" | "time" | "median" | "tokens";

interface Stat {
  key: StatKey;
  value: string;
  label: string;
  note?: string;
  detail?: string;
}

function tokenCounts(tokens: TokenUsage | HarnessTokenUsage) {
  return {
    input: tokens.input ?? 0,
    cacheWrite: tokens.cache_write ?? 0,
    cacheRead: tokens.cache_read ?? 0,
    output: tokens.output ?? 0,
    reasoning: tokens.reasoning ?? 0,
  };
}

function newTokens(counts: { input: number; cacheWrite: number; output: number }): number {
  return counts.input + counts.cacheWrite + counts.output;
}

function tokensStat(tokens: TokenUsage | undefined): Omit<Stat, "key" | "label"> {
  if (!tokens) return { value: EMPTY, note: tx("stat.no_logs") };
  const counts = tokenCounts(tokens);
  const fresh = newTokens(counts);
  if (tokens.coverage === "unavailable" && fresh + counts.cacheRead === 0) {
    return { value: EMPTY, note: tx("stat.no_logs") };
  }
  const partial = tokens.coverage === "partial";
  const through = formatClockTime(tokens.through);
  const detail = [
    tx("stat.tokens_breakdown", {
      in: compact(counts.input),
      cw: compact(counts.cacheWrite),
      out: compact(counts.output),
      reasoning: counts.reasoning > 0 ? tx("stat.tokens_reasoning", { reason: compact(counts.reasoning) }) : "",
      cr: compact(counts.cacheRead),
    }),
    (tokens.by_harness ?? [])
      .map((usage) => `${usage.harness} ${compact(newTokens(tokenCounts(usage)))}`)
      .join(", "),
    partial
      ? tokens.partial_reasons?.length
        ? tx("stat.tokens_partial_reasons", { reasons: tokens.partial_reasons.join(", ") })
        : tx("stat.tokens_partial")
      : "",
    through ? tx("stat.tokens_through", { time: through }) : "",
  ]
    .filter(Boolean)
    .join(" · ");
  return {
    value: `${partial ? "≥" : ""}${compact(fresh)}`,
    ...(counts.cacheRead > 0 ? { note: tx("stat.tokens_cached", { cached: compact(counts.cacheRead) }) } : {}),
    detail,
  };
}

export function ProjectStatsRow({
  stats,
  project,
  onSelectStat,
  activeStat,
  compactRail = false,
}: {
  stats: ProjectStats | undefined;
  project?: ProjectState;
  onSelectStat?: (key: StatKey) => void;
  compactRail?: boolean;
  activeStat?: StatKey | null;
}) {
  if (!stats) return null;
  const counts = project
    ? agentCounts(project)
    : { working: stats.agents_running, waiting: stats.agents_stalled, stalled: 0, idle: stats.agents_idle };
  const breakdown = project ? workingBreakdown(project) : null;
  const workerDetail =
    breakdown && breakdown.observed > 0
      ? breakdown.tracked > 0
        ? tx("stat.tracked_workers", { t: breakdown.tracked, w: breakdown.observed })
        : tx("stat.untracked_workers", { w: breakdown.observed })
      : breakdown && breakdown.movingSteps > breakdown.tracked && breakdown.movingSteps > 1
        ? tx("stat.parallel_steps", { n: breakdown.movingSteps })
        : "";
  const agentNote = [
    workerDetail,
    counts.waiting ? tx("stat.waiting_you", { n: counts.waiting }) : "",
    counts.stalled ? tx("stat.stalled", { n: counts.stalled }) : "",
    counts.idle ? tx("stat.idle", { n: counts.idle }) : "",
  ]
    .filter(Boolean)
    .join(" · ");
  const items: Stat[] = [
    {
      key: "agents",
      value: String(counts.working),
      label: counts.working === 1 ? tx("stat.agent_working") : tx("stat.agents_working"),
      ...(agentNote ? { note: agentNote } : {}),
    },
    { key: "finished", value: String(stats.finished_24h), label: tx("stat.finished") },
    {
      key: "time",
      value: stats.finished_24h ? duration(stats.agent_ms_24h) : EMPTY,
      label: tx("stat.time"),
    },
    {
      key: "median",
      value: stats.median_step_ms !== undefined ? duration(stats.median_step_ms) : EMPTY,
      label: tx("stat.median"),
      note: stats.timed_steps === 1 ? tx("stat.of_step") : tx("stat.of_steps", { n: stats.timed_steps }),
    },
    { key: "tokens", label: tx("stat.tokens"), ...tokensStat(stats.tokens) },
  ];
  return (
    <dl className="pstats">
      {(compactRail ? items.slice(0, 1) : items).map((item) => (
        <div
          key={item.key}
          className="pstat"
          data-stat={item.key}
          {...(item.value === EMPTY ? { "data-empty": "true" } : {})}
          {...(onSelectStat ? { "data-clickable": "true", role: "button", tabIndex: 0 } : {})}
          {...(activeStat === item.key ? { "data-active": "true", "aria-current": "location" as const } : {})}
          title={item.detail ?? item.note ? `${item.label}: ${item.detail ?? item.note}` : item.label}
          onClick={onSelectStat ? () => onSelectStat(item.key) : undefined}
          onKeyDown={
            onSelectStat
              ? (event) => {
                  if (event.key === "Enter" || event.key === " ") {
                    event.preventDefault();
                    onSelectStat(item.key);
                  }
                }
              : undefined
          }
        >
          <dt>{item.label}</dt>
          <dd>
            <span className="pstat-v">{item.value}</span>
            {item.note ? <span className="pstat-n">{item.note}</span> : null}
          </dd>
        </div>
      ))}
    </dl>
  );
}
