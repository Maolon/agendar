import { correctionReason } from "../state/claim";
import { tx } from "../i18n";
import { useEffect, useMemo, useRef, useState } from "react";
import type { FeatureState, Graph as GraphDto, ProjectState } from "../api/types";
import { buildLanes, focusWindow, frontierOrder, type Lane } from "../graph/lanes";
import { layoutLane } from "../graph/layout";
import type { MotionPulse } from "../graph/motion";
import { highlightSets, indexGraph } from "../graph/traversal";
import { Graph, type GraphPlay } from "./Graph";
import { Icon } from "./Icon";
import { useElementWidth } from "../hooks/useElementWidth";
import { isWatching } from "../state/moving";
import { reviewWaiting, waitsForReview } from "../state/project";
import { Untouched } from "./Untouched";
import "../styles/plan-frontier.css";

interface PlanMapProps {
  graph: GraphDto;
  outline?: boolean;
  project: ProjectState;
  selected: string | null;
  onSelect: (node: string | null) => void;
  onOpenNeed: (needId: string) => void;
  motion: boolean;
  pulses: MotionPulse[];
  pulseToken: number;
  play: GraphPlay | null;
  onPlayed: (answerId: string) => void;
  canMutate?: boolean;
  onRefresh?: (() => void) | undefined;
  untouchedSignal?: number;
}

type SquareState = "verified" | "done" | "review" | "doing" | "watching" | "you" | "stopped" | "todo" | "dropped";

export function squareState(feature: FeatureState, waiting?: ReadonlySet<string>): SquareState {
  if (feature.progress === "dropped") return "dropped";
  if (feature.phase === "in_review" || (waiting && waitsForReview(feature, waiting))) return "review";
  if (feature.progress === "verified") return "verified";
  if (feature.progress === "done") return "done";
  if (feature.gate === "awaiting_decision") return "you";
  if (isWatching(feature)) return "watching";
  if (feature.claim ? feature.claim.state === "free" : feature.liveness === "lost") return "stopped";
  if (feature.progress === "doing") return "doing";
  return "todo";
}

function freeRank(project: ProjectState) {
  const order: Record<SquareState, number> = {
    you: 0,
    stopped: 1,
    doing: 2,
    watching: 2,
    todo: 3,
    review: 4,
    done: 5,
    verified: 5,
    dropped: 6,
  };
  const waiting = reviewWaiting(project);
  return (id: string): number => {
    const feature = id.startsWith("feature:") ? project.features[id.slice(8)] : undefined;
    return feature ? order[squareState(feature, waiting)] : 0;
  };
}

export function laneStatus(lane: Lane): string {
  const dropped = lane.dropped ? tx("plan.completed_dropped", { n: lane.dropped }) : "";
  if (lane.complete) return [tx("plan.all_done"), dropped].filter(Boolean).join(" · ");
  const watching = lane.watching ?? 0;
  const boundedActive = Math.max(0, lane.active - watching);
  const rest = Math.max(0, lane.total - lane.finished - boundedActive);
  const held = Math.max(0, lane.active - lane.working - watching - lane.stale);
  return [
    lane.working ? tx("plan.lane_working", { n: lane.working }) : "",
    watching ? tx("plan.lane_watching", { n: watching }) : "",
    held ? tx("plan.in_progress", { n: held }) : "",
    lane.stale ? tx("plan.lane_stale", { n: lane.stale }) : "",
    rest ? tx("plan.to_go", { n: rest }) : "",
    dropped,
  ]
    .filter(Boolean)
    .join(" · ");
}

const plural = (n: number) => (n === 1 ? tx("plan.steps.one") : tx("plan.steps.other", { n }));

export function showFinishedLabel(finished: number, dropped: number): string {
  if (dropped > 0 && finished > 0) return tx("plan.show_finished_dropped", { n: finished, d: dropped });
  if (dropped > 0) return tx("plan.show_dropped", { d: dropped });
  return tx("plan.show_finished", { n: finished });
}

export function PlanMap({
  graph,
  outline = false,
  project,
  selected,
  onSelect,
  onOpenNeed,
  motion,
  pulses,
  pulseToken,
  play,
  onPlayed,
  canMutate = false,
  onRefresh,
  untouchedSignal,
}: PlanMapProps) {
  const whole = useMemo(() => buildLanes(graph, project.features), [graph, project.features]);
  const untouched = useMemo(
    () => whole.lanes.flatMap((lane) => lane.features.filter((feature) => feature.untouched)),
    [whole.lanes],
  );
  const plan = useMemo(() => {
    if (!untouched.length) return whole;
    const gone = new Set(untouched.map((feature) => `feature:${feature.node}`));
    return {
      ...whole,
      lanes: whole.lanes.map((lane) => ({
        ...lane,
        graph: {
          nodes: lane.graph.nodes.filter((node) => !gone.has(node.id)),
          edges: lane.graph.edges.filter((edge) => !gone.has(edge.from) && !gone.has(edge.to)),
        },
      })),
    };
  }, [untouched, whole]);
  const traced = useMemo(() => {
    if (!selected) return null;
    return highlightSets(indexGraph(graph), selected).nodes;
  }, [graph, selected]);
  const [toggled, setToggled] = useState<Record<string, boolean>>({});
  const [showAll, setShowAll] = useState<Record<string, boolean>>({});
  const windows = useMemo(
    () => new Map(plan.lanes.map((lane) => [lane.key, focusWindow(lane, project.features)])),
    [plan.lanes, project.features],
  );
  const wrapRef = useRef<HTMLDivElement | null>(null);
  const width = useElementWidth(wrapRef, 720);
  const rank = useMemo(() => freeRank(project), [project]);
  const order = useMemo(() => frontierOrder(plan.lanes), [plan.lanes]);
  const [completedOpen, setCompletedOpen] = useState(false);
  const waiting = useMemo(() => reviewWaiting(project), [project]);

  const isOpen = (lane: Lane): boolean => lane.graph.nodes.length > 0 && (toggled[lane.key] ?? !lane.complete);
  const selectedLane = selected ? plan.laneOf.get(selected) : undefined;
  const playLane = play ? plan.laneOf.get(play.from) : undefined;

  useEffect(() => {
    for (const key of [selectedLane, playLane]) {
      if (key === undefined) continue;
      const lane = plan.lanes.find((item) => item.key === key);
      if (lane && lane.graph.nodes.some((node) => node.id === selected || node.id === play?.from) && !(toggled[lane.key] ?? !lane.complete)) {
        setToggled((current) => ({ ...current, [key]: true }));
      }
    }
  }, [plan.lanes, playLane, selectedLane, toggled]);

  useEffect(() => {
    if (order.completed.some((lane) => lane.key === selectedLane || lane.key === playLane)) setCompletedOpen(true);
  }, [order.completed, playLane, selectedLane]);

  useEffect(() => {
    if (!selectedLane || showAll[selectedLane] || !selected) return;
    if (!plan.lanes.some((lane) => lane.graph.nodes.some((node) => node.id === selected))) return;
    const window = windows.get(selectedLane);
    if (window && !window.graph.nodes.some((node) => node.id === selected)) {
      setShowAll((current) => ({ ...current, [selectedLane]: true }));
    }
  }, [plan.lanes, selected, selectedLane, showAll, windows]);

  useEffect(() => {
    if (!outline && play && !play.played && playLane === undefined) onPlayed(play.answerId);
  }, [onPlayed, outline, play, playLane]);

  if (!plan.lanes.length) return <div className="muted-note">{tx("plan.none")}</div>;

  const emptyWindow = (lane: Lane): boolean => {
    const window = windows.get(lane.key)!;
    return window.graph.nodes.length === 0 && window.hiddenFinished > 0;
  };

  const laneSection = (lane: Lane) => {
    const open = isOpen(lane);
    const watching = lane.watching ?? 0;
    const staleOnly = !lane.complete && lane.working === 0 && watching === 0 && lane.stale > 0 && lane.active === lane.stale;
    const watchingOnly = !lane.complete && lane.working === 0 && lane.stale === 0 && watching > 0 && lane.active === watching;
    const state = lane.complete
      ? "verified"
      : staleOnly
        ? "stale"
        : watchingOnly
          ? "watching"
          : lane.active || lane.finished
            ? "doing"
            : "todo";
    return (
      <section className="plane" key={lane.key} data-lane={lane.key} aria-label={lane.label}>
        <span className={`plane-dot gd ${state}`} aria-hidden="true">
          {lane.complete ? (
            <Icon name="check" />
          ) : staleOnly ? (
            <Icon name="alert-triangle" />
          ) : watchingOnly ? (
            <Icon name="radio" />
          ) : null}
        </span>
        <button
          type="button"
          className="plane-h"
          aria-expanded={open}
          onClick={() => setToggled((current) => ({ ...current, [lane.key]: !open }))}
        >
          <Icon name="chevron-right" className="plane-chev" />
          <span className="plane-name">{lane.label}</span>
          {lane.total > 0 ? (
            <span className="plane-count">
              {lane.finished}/{lane.total}
            </span>
          ) : null}
          <span className={`plane-status${watchingOnly ? " watching" : ""}`}>{laneStatus(lane)}</span>
        </button>
        {open ? (
          <div className="plane-body">
            {(() => {
              const window = windows.get(lane.key)!;
              const windowed =
                window.hiddenBefore > 0 || window.hiddenAfter > 0 || window.hiddenFinished > 0;
              if (!windowed) return null;
              const all = showAll[lane.key] === true;
              return (
                <div className="plane-window">
                  {!all && emptyWindow(lane) ? (
                    <span className="pfront-only">{tx("plan.completed_only")}</span>
                  ) : null}
                  {all ? (
                    <button
                      type="button"
                      className="link"
                      onClick={() => setShowAll((current) => ({ ...current, [lane.key]: false }))}
                    >
                      {window.hiddenFinished && !window.hiddenBefore && !window.hiddenAfter
                        ? tx("plan.hide_finished")
                        : tx("plan.focus")}
                    </button>
                  ) : (
                    <>
                      {window.hiddenBefore ? (
                        <button
                          type="button"
                          className="link"
                          onClick={() => setShowAll((current) => ({ ...current, [lane.key]: true }))}
                        >
                          {tx("plan.show_before", { what: plural(window.hiddenBefore) })}
                        </button>
                      ) : null}
                      {window.hiddenAfter ? (
                        <button
                          type="button"
                          className="link"
                          onClick={() => setShowAll((current) => ({ ...current, [lane.key]: true }))}
                        >
                          {tx("plan.show_after", { what: plural(window.hiddenAfter) })}
                        </button>
                      ) : null}
                      {window.hiddenFinished ? (
                        <button
                          type="button"
                          className="link"
                          onClick={() => setShowAll((current) => ({ ...current, [lane.key]: true }))}
                        >
                          {showFinishedLabel(window.hiddenFinished - window.hiddenDropped, window.hiddenDropped)}
                        </button>
                      ) : null}
                    </>
                  )}
                </div>
              );
            })()}
            {(() => {
              const window = windows.get(lane.key)!;
              const shown = showAll[lane.key] ? lane.graph : window.graph;
              if (!showAll[lane.key] && emptyWindow(lane)) return null;
              const layout = layoutLane(shown, Math.max(240, width - 40), rank);
              if (outline) {
                return (
                  <div className="gwrap" aria-hidden="true">
                    <div className="gstage" style={{ width: layout.width, height: layout.height }} />
                  </div>
                );
              }
              const after =
                !showAll[lane.key] && window.after.size
                  ? new Map([...plan.after, ...window.after])
                  : plan.after;
              return (
                <Graph
                  graph={shown}
                  layout={layout}
                  after={after}
                  traceGraph={graph}
                  project={project}
                  selected={selected}
                  onSelect={onSelect}
                  onOpenNeed={onOpenNeed}
                  motion={motion}
                  pulses={pulses}
                  pulseToken={pulseToken}
                  play={playLane === lane.key ? play : null}
                  onPlayed={onPlayed}
                />
              );
            })()}
          </div>
        ) : (
          <div className="plane-squares" aria-hidden="true">
            {lane.features.map((feature) => (
              <i
                key={feature.node}
                className={`${squareState(feature, waiting)}${
                  traced && !traced.has(`feature:${feature.node}`) ? " dim" : ""
                }`}
                title={feature.correction ? `${feature.title} · ${correctionReason(feature.correction)}` : feature.title}
              />
            ))}
          </div>
        )}
      </section>
    );
  };

  return (
    <div className="pmap" ref={wrapRef} aria-busy={outline || undefined}>
      {order.open.map(laneSection)}
      {order.completed.length ? (
        <section className="plane pfront-done" data-completed aria-label={tx("plan.completed_label")}>
          <span className="plane-dot gd verified" aria-hidden="true">
            <Icon name="check" />
          </span>
          <button
            type="button"
            className="plane-h"
            aria-expanded={completedOpen}
            onClick={() => setCompletedOpen((current) => !current)}
          >
            <Icon name="chevron-right" className="plane-chev" />
            <span className="plane-name">
              {order.completed.length === 1
                ? tx("plan.completed_one")
                : tx("plan.completed_other", { n: order.completed.length })}
            </span>
            <span className="plane-count">{plural(order.completed.reduce((sum, lane) => sum + lane.total, 0))}</span>
            <span className="plane-status pfront-done-strip" aria-hidden="true">
              {order.completed.map((lane) => (
                <i key={lane.key} title={`${lane.label} · ${lane.finished}/${lane.total}`} />
              ))}
            </span>
          </button>
          {completedOpen ? <div className="pfront-done-list">{order.completed.map(laneSection)}</div> : null}
        </section>
      ) : null}
      <Untouched
        project={project}
        steps={untouched}
        selected={selected}
        onSelect={onSelect}
        canMutate={canMutate}
        onRefresh={onRefresh}
        openSignal={untouchedSignal}
      />
    </div>
  );
}
