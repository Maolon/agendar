import { useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { needQuestion } from "../i18n/msg";
import { tx } from "../i18n";
import type { ActivityItem, FeatureState, NeedsYouItem, PresenceRow, ProjectState } from "../api/types";
import { renderMsg } from "../i18n/msg";
import { formatAge, formatAgo, formatHostTag } from "../api/format";
import { isRadarCandidate } from "../graph/display";
import { isWatching } from "../state/moving";
import { byFreshness, isActive, isOverdue, isStale, unblockLabels } from "../state/project";
import { latestNote } from "../state/now";
import { Icon } from "./Icon";
import { harnessName, orderedPresence, presenceText } from "./PresenceRows";
import { StaleSteps } from "./StaleSteps";
import { evidenceLabel } from "./PulseEvidenceView";

const HARNESS: Record<string, string> = {
  claude_code: "Claude Code",
  codex: "Codex",
  pi: "pi",
  herdr: "Herdr",
  opencode: "opencode",
  cursor: "Cursor",
  dsh: "dsh",
  agy: "Antigravity",
  gemini: "Gemini CLI",
  generic: "Agent",
};

export function harnessLabel(harness: string | undefined): string {
  return harness ? (HARNESS[harness] ?? harness.replace("_", " ")) : "Agent";
}

export function isNow(feature: FeatureState): boolean {
  if (feature.progress === "doing") return true;
  return (
    feature.liveness === "lost" &&
    feature.progress !== "done" &&
    feature.progress !== "verified" &&
    feature.progress !== "dropped"
  );
}

function clock(ts: string): string {
  const date = new Date(ts);
  return Number.isNaN(date.getTime())
    ? ""
    : date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
}

function minutes(ms: number): string {
  const total = Math.max(1, Math.round(ms / 60000));
  return total >= 60
    ? tx("time.hour_min", { h: Math.floor(total / 60), m: total % 60 })
    : tx("now.minutes", { n: total });
}

export function attemptItems(items: ActivityItem[] | undefined, feature: FeatureState): ActivityItem[] {
  const since = Date.parse(feature.eta?.anchor ?? "");
  return (items ?? []).filter((item) => {
    if (item.node !== feature.node) return false;
    if (item.attempt && feature.attempt) return item.attempt === feature.attempt;
    return !Number.isNaN(since) && Date.parse(item.ts) >= since;
  });
}

export type MarkTone = "working" | "done" | "warn" | "error";
export type MarkGlyph = "dot" | "start" | "check" | "pause" | "ask" | "error";

export interface MarkVisual {
  tone: MarkTone;
  glyph: MarkGlyph;
  status: string;
}

export function markVisual(
  item: ActivityItem,
  feature: FeatureState,
  isLatest: boolean,
  isFirst = false,
): MarkVisual {
  const key = item.msg?.key;
  const evidence = item.evidence ?? [];
  const hasFailedCheck = evidence.some((ev) => ev.kind === "check" && !ev.passed);
  const hasEvidence = evidence.length > 0;

  if (
    hasFailedCheck ||
    item.review_verdict === "send_back" ||
    key === "act.sent_back" ||
    key === "act.session_ended" ||
    key === "act.dropped" ||
    key === "act.superseded" ||
    key === "act.superseded_by"
  ) {
    return { tone: "error", glyph: "error", status: "Issue / stopped" };
  }

  if (
    item.review_verdict === "accept" ||
    key === "act.accepted" ||
    key === "act.finished" ||
    key === "act.closed_done" ||
    key === "act.answered" ||
    key === "act.applied" ||
    key === "act.report" ||
    hasEvidence
  ) {
    return { tone: "done", glyph: "check", status: hasEvidence ? "Verified checkpoint" : "Completed" };
  }

  if (key === "act.asked" || key === "act.delivered") {
    return { tone: "warn", glyph: "ask", status: key === "act.delivered" ? "Awaiting review" : "Waiting on you" };
  }

  if (isLatest) {
    const stale =
      feature.dormant === true ||
      feature.liveness === "lost" ||
      feature.claim?.state === "free";
    if (stale) {
      return { tone: "error", glyph: "error", status: "Stale / stopped" };
    }
    if (feature.paused || feature.eta?.paused) {
      return { tone: "warn", glyph: "pause", status: "Paused" };
    }
    if (feature.claim?.state === "stalled") {
      return { tone: "warn", glyph: "pause", status: "Quiet / overdue" };
    }
  }

  if (
    key === "act.started" ||
    key === "act.reopened" ||
    (isFirst && (key === "act.burst" || key === "act.burst_in" || item.icon === "clock"))
  ) {
    return { tone: "working", glyph: "start", status: "Started" };
  }

  return { tone: "working", glyph: "dot", status: "Working" };
}

function MarkIcon({ glyph }: { glyph: MarkGlyph }) {
  if (glyph === "check") {
    return (
      <svg className="ntl-mark-ic" viewBox="0 0 12 12" aria-hidden="true">
        <path d="M2.7 6.3 5 8.6 9.4 3.6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    );
  }
  if (glyph === "error") {
    return (
      <svg className="ntl-mark-ic" viewBox="0 0 12 12" aria-hidden="true">
        <path d="M3.5 3.5 8.5 8.5M8.5 3.5 3.5 8.5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
      </svg>
    );
  }
  if (glyph === "pause") {
    return (
      <svg className="ntl-mark-ic" viewBox="0 0 12 12" aria-hidden="true">
        <path d="M4.4 3.2v5.6M7.6 3.2v5.6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
      </svg>
    );
  }
  if (glyph === "ask") {
    return (
      <svg className="ntl-mark-ic" viewBox="0 0 12 12" aria-hidden="true">
        <path d="M4.4 4.3a1.7 1.7 0 0 1 3.2.7c0 1-1.6 1.2-1.6 2.2M6 9.3h.01" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
      </svg>
    );
  }
  if (glyph === "start") {
    return (
      <svg className="ntl-mark-ic" viewBox="0 0 12 12" aria-hidden="true">
        <path d="M4.4 3.1 8.8 6 4.4 8.9Z" fill="currentColor" />
      </svg>
    );
  }
  return null;
}

export function markTip(item: ActivityItem, status?: string): string {
  const message = item.msg?.key === "act.pulse" ? item.msg.args?.message : undefined;
  const text = message?.t === "text" && message.v.trim() ? message.v.trim() : renderMsg(item.msg, item.text);
  return [clock(item.ts), status, text, ...(item.evidence ?? []).map(evidenceLabel)].filter(Boolean).join(" · ");
}

const MARK_CLUSTER_PCT = 4;

export interface MarkCluster<T> {
  at: number;
  items: T[];
}

export function clusterTimelineMarks<T>(marks: { item: T; at: number }[], within = MARK_CLUSTER_PCT): MarkCluster<T>[] {
  const clusters: MarkCluster<T>[] = [];
  for (const { item, at } of marks) {
    const last = clusters[clusters.length - 1];
    if (last && Math.abs(at - last.at) < within) {
      last.items.push(item);
      last.at = at;
    } else {
      clusters.push({ at, items: [item] });
    }
  }
  return clusters;
}

export type NowLabelMode = "near-start" | "near-end" | "mid";

export function nowLabelMode(
  pct: number,
  measured?: { width: number; started: number; label: number },
): NowLabelMode {
  const gap = 8;
  if (pct < 32) return "near-start";
  if (!measured?.width) return pct > 86 ? "near-end" : "mid";
  const { width, started, label } = measured;
  if (width - label < started + gap) return "near-start";
  const center = (pct / 100) * width;
  if (center - label / 2 < started + gap) return "near-start";
  if (pct > 86 || center + label / 2 > width) return "near-end";
  return "mid";
}

export type TimelinePhase = "ahead" | "inside" | "late" | "paused" | "stopped";

const MARK_DOT_R = 4;
const MARK_GLYPH_R = 7;
const NOW_CARET_R = 4.5;
const FLUSH_PCT = 2;

function flushSide(at: number): "start" | "end" | undefined {
  return at < FLUSH_PCT ? "start" : at > 100 - FLUSH_PCT ? "end" : undefined;
}

export function nowDock(
  nowPct: number,
  marks: { at: number; glyph: boolean }[],
  width?: number,
): "glyph" | "dot" | undefined {
  const center = (at: number, radius: number) => {
    const side = flushSide(at);
    return (at / 100) * (width ?? 0) + (side === "start" ? radius : side === "end" ? -radius : 0);
  };
  const caret = center(nowPct, NOW_CARET_R);
  const near = marks.filter((mark) => {
    if (!width) return Math.abs(mark.at - nowPct) < MARK_CLUSTER_PCT;
    const radius = mark.glyph ? MARK_GLYPH_R : MARK_DOT_R;
    return Math.abs(center(mark.at, radius) - caret) < radius + NOW_CARET_R + 2;
  });
  return near.some((mark) => mark.glyph) ? "glyph" : near.length ? "dot" : undefined;
}

export function Timeline({
  feature,
  anchor,
  items,
  onMark,
  interactive = false,
}: {
  feature: FeatureState;
  anchor: string;
  items?: ActivityItem[] | undefined;
  onMark?: ((item: ActivityItem) => void) | undefined;
  interactive?: boolean;
}) {
  const endsRef = useRef<HTMLSpanElement>(null);
  const [ends, setEnds] = useState<{ width: number; started: number; label: number }>();
  useLayoutEffect(() => {
    const row = endsRef.current;
    if (!row) return;
    const measure = () => {
      const started = row.firstElementChild as HTMLElement | null;
      const label = row.querySelector<HTMLElement>(".ntl-now-label");
      const next = { width: row.clientWidth, started: started?.offsetWidth ?? 0, label: label?.offsetWidth ?? 0 };
      setEnds((prev) =>
        prev && prev.width === next.width && prev.started === next.started && prev.label === next.label ? prev : next,
      );
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(row);
    return () => observer.disconnect();
  });
  const eta = feature.eta;
  if (!eta) return null;
  const calibrated = eta.likely_finish !== undefined;
  const window = eta.likely_finish ?? eta.agent_finish;
  const start = Date.parse(eta.anchor);
  const lo = Date.parse(window.earliest);
  const hi = Date.parse(window.latest);
  const now = Date.parse(anchor);
  if ([start, lo, hi, now].some(Number.isNaN)) return null;
  const end = Math.max(hi, now);
  const span = end - start || 1;
  const pct = (value: number) => Math.max(0, Math.min(100, ((value - start) / span) * 100));
  const marks = attemptItems(items, feature)
    .filter((item) => {
      const at = Date.parse(item.ts);
      return !Number.isNaN(at) && at >= start && at <= end;
    })
    .reverse();
  const clusters = clusterTimelineMarks(marks.map((item) => ({ item, at: pct(Date.parse(item.ts)) })));
  const nodes = clusters.map((cluster, index) => {
    const item = cluster.items[cluster.items.length - 1]!;
    const earlier = cluster.items.slice(0, -1).reverse();
    const visual = markVisual(item, feature, index === clusters.length - 1, index === 0 && !earlier.length);
    return { cluster, item, earlier, visual };
  });
  const nowPct = pct(now);
  const loPct = pct(lo);
  const hiPct = pct(hi);
  const nowMode = nowLabelMode(nowPct, ends);
  const mid = (loPct + hiPct) / 2;
  const stopped = feature.liveness === "lost";
  const late = !stopped && now > hi;
  const phase: TimelinePhase = stopped
    ? "stopped"
    : eta.paused
      ? "paused"
      : late
        ? "late"
        : now >= lo
          ? "inside"
          : "ahead";
  const spentPct = late ? hiPct : nowPct;
  const nowSide = flushSide(nowPct);
  const dock = nowDock(
    nowPct,
    nodes.map((node) => ({ at: node.cluster.at, glyph: node.visual.glyph !== "dot" })),
    ends?.width,
  );
  const status = stopped
    ? tx("now.unattended")
    : eta.paused
    ? tx("now.on_hold")
    : late
      ? tx("now.late", { d: minutes(now - hi) })
      : now >= lo
        ? tx("now.inside", { d: minutes(hi - now) })
        : tx("now.on_track", { lo: minutes(lo - now), hi: minutes(hi - now) });
  return (
    <span className="ntl" data-phase={phase}>
      <span
        className="ntl-win-label"
        style={
          mid < 35
            ? { left: `${loPct}%`, transform: "none" }
            : mid > 65
              ? { right: `${100 - hiPct}%`, transform: "none" }
              : { left: `${mid}%` }
        }
      >
        {now >= lo && now < hi
          ? tx(calibrated ? "now.win.likely_by" : "now.win.agent_by", { t: clock(window.latest) })
          : tx(calibrated ? "now.win.likely" : "now.win.agent", {
              a: clock(window.earliest),
              b: clock(window.latest),
            })}
      </span>
      <span className="ntl-rail">
        <span
          className="ntl-track"
          role="img"
          aria-label={tx("now.track", {
            start: clock(eta.anchor),
            a: clock(window.earliest),
            b: clock(window.latest),
            now: clock(anchor),
            status,
          })}
        >
          <span className="ntl-win" style={{ left: `${loPct}%`, width: `${hiPct - loPct}%` }} />
          <span className="ntl-elapsed" style={{ width: `${spentPct}%` }} />
          {spentPct > loPct ? (
            <span className="ntl-elapsed-win" style={{ left: `${loPct}%`, width: `${spentPct - loPct}%` }} />
          ) : null}
          {late ? <span className="ntl-over" style={{ left: `${hiPct}%`, width: `${nowPct - hiPct}%` }} /> : null}
        </span>
        <span className="ntl-bracket" aria-hidden="true" style={{ left: `${loPct}%`, width: `${hiPct - loPct}%` }} />
        <span
          className={`ntl-now${late ? " late" : ""}${dock ? ` docked${dock === "dot" ? " dot" : ""}` : ""}${nowSide ? ` flush-${nowSide}` : ""}`}
          aria-hidden="true"
          style={{ left: `${nowPct}%` }}
        />
        {nodes.length ? (
          <span className="ntl-marks" {...(interactive ? {} : { "aria-hidden": true })}>
            {nodes.map(({ cluster, item, earlier, visual }, index) => {
              const tip = markTip(item, visual.status);
              const earlierTips = earlier.map((older) => markTip(older, markVisual(older, feature, false).status));
              const at = cluster.at;
              const hasGlyph = visual.glyph !== "dot";
              const hasEvidence = cluster.items.some((one) => one.evidence?.length);
              const label = earlier.length
                ? [tip, tx("now.marks_earlier", { n: earlier.length }), ...earlierTips].join("; ")
                : tip;
              const props = {
                className:
                  `ntl-mark tone-${visual.tone}${hasGlyph ? " icon" : ""}${hasEvidence ? " ev" : ""}` +
                  `${at < 30 ? " start" : at > 70 ? " end" : ""}${flushSide(at) ? ` flush-${flushSide(at)}` : ""}`,
                style: { left: `${at}%`, "--ntl-at": Math.round(at * 100) / 100 } as CSSProperties,
                "data-mark": item.ts,
                "data-tone": visual.tone,
                "data-glyph": visual.glyph,
                ...(earlier.length ? { "data-cluster-count": cluster.items.length } : {}),
                onClick: (event: { stopPropagation: () => void }) => {
                  if (!onMark) return;
                  event.stopPropagation();
                  onMark(item);
                },
              };
              const tipNode = (
                <span className="ntl-tip">
                  {tip}
                  {earlier.length ? (
                    <span className="ntl-tip-more">
                      <span className="ntl-tip-count">{tx("now.marks_earlier", { n: earlier.length })}</span>
                      {earlierTips.map((line, n) => (
                        <span key={n} className="ntl-tip-line">
                          {line}
                        </span>
                      ))}
                    </span>
                  ) : null}
                </span>
              );
              return interactive ? (
                <button key={`${item.ts}-${index}`} type="button" aria-label={label} {...props}>
                  <MarkIcon glyph={visual.glyph} />
                  {tipNode}
                </button>
              ) : (
                <span key={`${item.ts}-${index}`} {...props}>
                  <MarkIcon glyph={visual.glyph} />
                  {tipNode}
                </span>
              );
            })}
          </span>
        ) : null}
      </span>
      <span className="ntl-ends" ref={endsRef}>
        <span>{tx("now.started", { time: clock(eta.anchor) })}</span>
        <span
          className={`ntl-now-label${nowMode === "mid" ? "" : ` ${nowMode}`}`}
          style={nowMode === "mid" ? { left: `${nowPct}%` } : undefined}
        >
          {tx("now.now", { time: clock(anchor) })}
        </span>
      </span>
      <span className={`ntl-status${late ? " late" : ""}`}>
        <Icon name="clock" />
        {status}
      </span>
    </span>
  );
}

function calibratedLine(feature: FeatureState, project: ProjectState): string {
  const eta = feature.eta;
  if (!eta?.likely_finish || !eta.ratio_milli) return "";
  const session = feature.session ? project.sessions[feature.session] : undefined;
  const samples = project.summary.calibration.find((item) => item.harness === session?.harness)?.samples;
  const ratio = (eta.ratio_milli / 1000).toFixed(2).replace(/0+$/, "").replace(/\.$/, "");
  return (
    tx("now.adjusted", { a: clock(eta.agent_finish.earliest), b: clock(eta.agent_finish.latest), ratio }) +
    (samples ? (samples === 1 ? tx("now.adjusted_from_one") : tx("now.adjusted_from", { n: samples })) : "")
  );
}

function formatHeartbeat(seconds: number): string {
  if (seconds < 60) return `${seconds}s`;
  const mins = Math.round(seconds / 60);
  if (mins < 60) return tx("now.minutes", { n: mins });
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  return m > 0 ? tx("time.hour_min", { h, m }) : `${h}h`;
}

export function WatchSummary({ feature, anchor }: { feature: FeatureState; anchor: string }) {
  if (feature.kind !== "watch") return null;
  const armedAt = feature.watching_since ?? feature.claim?.since;
  const lastWord = feature.claim?.last_word;
  const cond = feature.watch_for?.trim();
  const showCond = Boolean(cond && cond !== feature.title.trim());
  const meta: string[] = [];
  if (armedAt) {
    const time = clock(armedAt);
    if (time) meta.push(tx("now.watch_armed", { time }));
  }
  if (lastWord) {
    meta.push(tx("now.watch_checkin", { ago: formatAgo(lastWord, anchor) }));
  }
  if (feature.heartbeat_s) {
    meta.push(tx("now.watch_heartbeat", { d: formatHeartbeat(feature.heartbeat_s) }));
  }
  if (!showCond && !meta.length) return null;
  return (
    <span className="nwatch" data-watch-summary>
      {showCond ? (
        <span className="nwatch-cond">
          <Icon name="eye" />
          {tx("now.watch_condition", { cond: cond! })}
        </span>
      ) : null}
      {meta.length ? <span className="nwatch-meta">{meta.join(" · ")}</span> : null}
    </span>
  );
}

export function NowCards({
  project,
  anchor,
  needs,
  selected,
  onSelect,
  onOpenNeed,
  stoppedRows = {},
  pulseAges = {},
  motion = false,
  observed = [],
  canMutate = false,
  onRefresh,
  staleActions,
  onMark,
}: {
  observed?: PresenceRow[];
  motion?: boolean;
  project: ProjectState;
  anchor: string;
  pulseAges?: Readonly<Record<string, string>>;
  needs: NeedsYouItem[];
  selected: string | null;
  onSelect: (node: string | null) => void;
  onOpenNeed?: (needId: string) => void;
  stoppedRows?: Readonly<Record<string, string>>;
  canMutate?: boolean;
  onRefresh?: (() => void) | undefined;
  staleActions?: (feature: FeatureState) => ReactNode;
  onMark?: (feature: FeatureState, item: ActivityItem) => void;
}) {
  const slug = project.summary.slug;
  const pulseOf = (feature: FeatureState) => pulseAges[`${slug}/${feature.node}`];
  const fresh = byFreshness(pulseOf);
  const features = Object.values(project.features);
  const active = features.filter(isActive).sort(fresh);
  const watching = features.filter((feature) => isWatching(feature) && !isStale(feature)).sort(fresh);
  const held = features
    .filter((feature) => isNow(feature) && !isActive(feature) && !isWatching(feature) && !isStale(feature))
    .sort((a, b) => Number(isOverdue(b)) - Number(isOverdue(a)) || fresh(a, b));
  const stale = features.filter(isStale).sort(fresh);
  const hosts = new Set(Object.values(project.sessions).map((session) => session.host));
  const details = (feature: FeatureState): string | undefined =>
    onOpenNeed ? stoppedRows[feature.node] : undefined;
  const staleList = (
    <StaleSteps
      project={project}
      steps={stale}
      anchor={anchor}
      canMutate={canMutate}
      onRefresh={onRefresh}
      onDetails={(feature) => {
        const row = details(feature);
        if (row) onOpenNeed?.(row);
        else onSelect(`feature:${feature.node}`);
      }}
      {...(staleActions ? { actions: staleActions } : {})}
    />
  );
  if (!active.length && !watching.length && !held.length && !needs.length && !observed.length) {
    return (
      <>
        <div className="muted-note">{tx("now.nothing_moving")}</div>
        {staleList}
      </>
    );
  }
  const card = (feature: FeatureState) => {
    const session = feature.session ? project.sessions[feature.session] : undefined;
    const isStandingWatch = isWatching(feature);
    const moving = isActive(feature);
    const overdue = isOverdue(feature);
    const paused = feature.paused || feature.eta?.paused === true;
    const peerHandoff = feature.claim?.waiting_on_handoff;
    const calm = moving && feature.liveness === "quiet" && !paused && feature.gate === "open";
    const quiet =
      !isStandingWatch &&
      !moving &&
      !overdue &&
      !peerHandoff &&
      feature.liveness === "quiet" &&
      !paused &&
      feature.gate === "open";
    const lastWord = feature.claim?.last_word ?? session?.last_event_ts;
    const watchAge = isStandingWatch
      ? formatAge(feature.watching_since ?? feature.claim?.since ?? lastWord, anchor)
      : "";
    const silentFor = calm || quiet || overdue ? formatAge(lastWord, anchor) : "";
    const state = isStandingWatch
      ? watchAge
        ? tx("now.watching_for", { d: watchAge })
        : tx("now.watching")
      : peerHandoff
        ? tx("now.waiting_handoff", { project: `#${peerHandoff.project}` })
        : overdue
          ? silentFor
            ? tx("now.overdue_for", { d: silentFor })
            : tx("now.overdue")
          : calm && silentFor
            ? tx("now.quiet_window", { d: silentFor })
            : quiet && silentFor
              ? tx("now.no_word", { d: silentFor })
              : tx("now.doing");
    const unblocks = unblockLabels(feature, project);
    const id = `feature:${feature.node}`;
    const pulsed = pulseOf(feature);
    const note = moving || isStandingWatch ? latestNote(project, feature) : undefined;
    const latestPulse =
      moving || isStandingWatch
        ? attemptItems(project.activity, feature).find((item) => item.msg?.key === "act.pulse")
        : undefined;
    const proof = latestPulse?.evidence?.[0];
    const syncLag = feature.claim?.sync_lag === true;
    const adjusted = isStandingWatch ? "" : calibratedLine(feature, project);
    return (
      <button
        type="button"
        key={feature.node}
        className={`ncard${overdue ? " overdue" : ""}${isStandingWatch ? " watching" : ""}`}
        data-feat={feature.node}
        data-now={isStandingWatch ? "watching" : moving ? "active" : overdue ? "overdue" : "held"}
        aria-pressed={selected === id}
        onClick={() => onSelect(selected === id ? null : id)}
      >
        <span className="ntop">
          <span
            className={`gd ${isStandingWatch ? "watching" : overdue || quiet ? "quiet" : "doing"}${
              motion && !isStandingWatch && isRadarCandidate(feature) ? " live" : ""
            }`}
            aria-hidden="true"
          />
          <span className="chip">
            <Icon name={isStandingWatch ? "eye" : "bot"} />
            {harnessLabel(session?.harness)}
          </span>
          {session && hosts.size > 1 ? (
            <span className="nhost" title={session.host}>
              {formatHostTag(session.host)}
            </span>
          ) : null}
          {syncLag ? (
            <span className="nsync" title={tx("now.sync_lag_title")}>
              {tx("now.sync_lag")}
            </span>
          ) : null}
          <span
            className={`nstate${isStandingWatch ? " watching" : ""}${quiet ? " silent" : ""}${overdue ? " overdue" : ""}${calm ? " calm" : ""}`}
          >
            {state}
          </span>
        </span>
        <span className="nt">{feature.title}</span>
        {note || proof ? (
          <span className="nnote-row">
            {proof ? (
              <span
                className={`nev-badge${proof.kind === "check" && !proof.passed ? " fail" : ""}`}
                title={latestPulse!.evidence!.map(evidenceLabel).join(" · ")}
                aria-label={`${tx("tl.latest_evidence")}: ${evidenceLabel(proof)}`}
              >
                {evidenceLabel(proof)}
              </span>
            ) : null}
            {note ? (
              <span className="nnote" title={note} aria-label={`${tx("now.latest_note")}: ${note}`}>
                {note}
              </span>
            ) : null}
          </span>
        ) : null}
        {feature.kind === "watch" ? (
          <WatchSummary feature={feature} anchor={anchor} />
        ) : (
          <Timeline
            feature={feature}
            anchor={anchor}
            items={project.activity}
            onMark={(item) => (onMark ? onMark(feature, item) : onSelect(id))}
          />
        )}
        {unblocks.length ? (
          <span className="ndeps">
            <Icon name="arrow-right" />
            {tx("now.unblocks", { list: unblocks.join(", ") })}
          </span>
        ) : null}
        {pulsed || adjusted ? (
          <span className="nfoot">
            {pulsed ? (
              <span className="nline npulse">{tx("now.last_pulse", { ago: formatAgo(pulsed, anchor) })}</span>
            ) : null}
            {adjusted ? <span className="nline ncal">{adjusted}</span> : null}
          </span>
        ) : null}
      </button>
    );
  };
  const shownPresence = orderedPresence(observed);
  const busyPresence = shownPresence.filter((row) => row.state !== "waiting");
  const idlePresence = shownPresence.filter((row) => row.state === "waiting");
  const observedCard = (row: PresenceRow) => {
    const idle = row.state === "waiting";
    const tone = idle ? " idle" : row.state === "permission" ? " you" : "";
    return (
      <div key={row.key} className={`ncard observed${tone}`} data-observed={row.state}>
        <span className="ntop">
          <span className="chip">
            <Icon name="bot" />
            {harnessName(row.harness)}
          </span>
          {row.context ? (
            <span className="nctx" title={row.context}>
              {row.context}
            </span>
          ) : null}
          {row.host ? (
            <span className="nhost" title={row.host}>
              {formatHostTag(row.host)}
            </span>
          ) : null}
          <span className="nstate">{tx("pres.untracked")}</span>
        </span>
        <span className="nt">{presenceText(row).replace(/^./, (first) => first.toUpperCase())}</span>
        <span className="nline">
          in {row.folder} · {formatAgo(row.since, anchor)}
        </span>
      </div>
    );
  };
  return (
    <>
      <div className="now">
        {busyPresence.map(observedCard)}
        <NeedButtons needs={needs} onOpenNeed={onOpenNeed} anchor={anchor} />
        {active.map(card)}
        {watching.map(card)}
        {held.map(card)}
        {idlePresence.map(observedCard)}
      </div>
      {staleList}
    </>
  );
}


export function NeedButtons({needs, onOpenNeed, anchor}: {
  needs: NeedsYouItem[];
  onOpenNeed: ((id: string) => void) | undefined;
  anchor: string;
}) {
  return <>
        {needs.map((need) => (
          <button
            type="button"
            key={need.id}
            className="ncard you"
            data-need={need.id}
            onClick={() => onOpenNeed?.(need.id)}
          >
            <span className="ntop">
              <span className="gd you" aria-hidden="true">
                <Icon name="hand" />
              </span>
              <span className="nwaits">{tx("now.waits")}</span>
            </span>
            <span className="nt">{needQuestion(need)}</span>
            <span className="nline">
              {need.stalled_agents
                ? need.stalled_agents === 1
                  ? tx("now.agents_waiting.one", { ago: formatAgo(need.since, anchor) })
                  : tx("now.agents_waiting.other", { n: need.stalled_agents, ago: formatAgo(need.since, anchor) })
                : tx("now.asked", { ago: formatAgo(need.since, anchor) })}
            </span>
            <span className="ndeps nopen">
              {tx("now.open_answer")}
              <Icon name="arrow-right" />
            </span>
          </button>
        ))}
  </>;
}
