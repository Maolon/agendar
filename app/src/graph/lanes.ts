import { tx } from "../i18n";
import type { FeatureState, Graph, GraphEdge, GraphNode, NodePath } from "../api/types";
import { isMoving, isWatch, isWatching } from "../state/moving";
import type { NodeId } from "./traversal";

export const UNSCHEDULED = "";

export interface Lane {
  key: string;
  label: string;
  graph: Graph;
  features: FeatureState[];
  total: number;
  finished: number;
  dropped: number;
  active: number;
  working: number;
  watching: number;
  stale: number;
  complete: boolean;
}

interface Tally {
  total: number;
  finished: number;
  dropped: number;
  complete: boolean;
}

function tally(steps: readonly (FeatureState | undefined)[]): Tally {
  const known = steps.filter((feature): feature is FeatureState => feature !== undefined);
  const kept = known.filter((feature) => feature.progress !== "dropped" && !isWatch(feature));
  const watches = known.filter((feature) => feature.progress !== "dropped" && isWatch(feature));
  const openWatches = watches.filter((feature) => !isFinished(feature)).length;
  const finished = kept.filter(isFinished).length;
  const dropped = known.filter((feature) => feature.progress === "dropped").length;
  const hasAny = kept.length > 0 || watches.length > 0;
  return {
    total: kept.length,
    finished,
    dropped,
    complete: hasAny ? finished === kept.length && openWatches === 0 : dropped > 0,
  };
}

export interface LanePlan {
  lanes: Lane[];
  laneOf: ReadonlyMap<NodeId, string>;
  after: ReadonlyMap<NodeId, string>;
}

function isFinished(feature: FeatureState | undefined): boolean {
  return feature?.progress === "done" || feature?.progress === "verified";
}

function isWorking(feature: FeatureState): boolean {
  return !feature.paused && isMoving(feature);
}

function isLaneStale(feature: FeatureState): boolean {
  if (isWatching(feature)) return false;
  if (!isActive(feature) || isWorking(feature) || feature.paused) return false;
  if (feature.phase === "in_review" || feature.gate === "awaiting_decision" || feature.claim?.waiting_on || feature.claim?.waiting_on_handoff) return false;
  return true;
}

function isActive(feature: FeatureState): boolean {
  return (
    feature.progress === "doing" ||
    feature.gate === "awaiting_decision" ||
    (feature.liveness === "lost" && !isFinished(feature) && feature.progress !== "dropped")
  );
}

function drawn(node: GraphNode): boolean {
  return node.kind === "feature" || Boolean(node.need_id) || node.assumed;
}

export function planOutline(features: Readonly<Record<NodePath, FeatureState>>): Graph {
  const steps = Object.values(features);
  return {
    nodes: steps.map((feature) => ({
      id: `feature:${feature.node}`,
      kind: "feature",
      label: feature.title,
      feature: feature.node,
      state: feature.progress,
      assumed: false,
    })),
    edges: steps.flatMap((feature) =>
      feature.depends_on
        .filter((upstream) => upstream !== feature.node && features[upstream] !== undefined)
        .map((upstream) => ({
          from: `feature:${upstream}`,
          to: `feature:${feature.node}`,
          source_event: feature.field_sources.depends_on ?? "",
        })),
    ),
  };
}

export function buildLanes(graph: Graph, features: Readonly<Record<NodePath, FeatureState>>): LanePlan {
  const nodes = graph.nodes.filter(drawn);
  const ids = new Set(nodes.map((node) => node.id));
  const edges = graph.edges.filter((edge) => ids.has(edge.from) && ids.has(edge.to));
  const laneOf = new Map<NodeId, string>();
  for (const node of nodes) {
    if (node.kind === "feature" && node.feature) {
      laneOf.set(node.id, features[node.feature]?.milestone ?? UNSCHEDULED);
    }
  }
  for (const node of nodes) {
    if (laneOf.has(node.id)) continue;
    const target = edges.find((edge) => edge.from === node.id && laneOf.has(edge.to));
    laneOf.set(node.id, target ? laneOf.get(target.to)! : UNSCHEDULED);
  }

  const keys = [...new Set(nodes.map((node) => laneOf.get(node.id)!))];
  const order = orderLanes(keys, edges, laneOf, nodes, features);

  const after = new Map<NodeId, string>();
  const featureTitle = (id: NodeId) => nodes.find((node) => node.id === id)?.label ?? id;
  const laneComplete = new Map<string, boolean>();
  for (const key of keys) {
    const inLane = nodes.filter((node) => laneOf.get(node.id) === key && node.feature);
    laneComplete.set(key, tally(inLane.map((node) => features[node.feature!])).complete);
  }
  for (const node of nodes) {
    const upstream = edges
      .filter((edge) => edge.to === node.id && laneOf.get(edge.from) !== laneOf.get(node.id))
      .map((edge) => edge.from);
    if (!upstream.length) continue;
    const lanes = [...new Set(upstream.map((id) => laneOf.get(id)!))];
    const whole = lanes.length === 1 && laneComplete.get(lanes[0]!) === true;
    after.set(node.id, whole ? laneLabel(lanes[0]!) : upstream.map(featureTitle).join(", "));
  }

  const lanes = order.map((key): Lane => {
    const laneNodes = nodes.filter((node) => laneOf.get(node.id) === key);
    const laneIds = new Set(laneNodes.map((node) => node.id));
    const laneFeatures = laneNodes
      .map((node) => (node.feature ? features[node.feature] : undefined))
      .filter((feature): feature is FeatureState => feature !== undefined);
    return {
      key,
      label: laneLabel(key),
      graph: {
        nodes: laneNodes,
        edges: edges.filter((edge) => laneIds.has(edge.from) && laneIds.has(edge.to)),
      },
      features: laneFeatures,
      ...tally(laneFeatures),
      active: laneFeatures.filter(isActive).length,
      working: laneFeatures.filter(isWorking).length,
      watching: laneFeatures.filter(isWatching).length,
      stale: laneFeatures.filter(isLaneStale).length,
    };
  });
  return { lanes, laneOf, after };
}

export function laneLabel(key: string): string {
  return key === UNSCHEDULED ? tx("gr.other") : key;
}

function orderLanes(
  keys: string[],
  edges: GraphEdge[],
  laneOf: ReadonlyMap<NodeId, string>,
  nodes: GraphNode[],
  features: Readonly<Record<NodePath, FeatureState>>,
): string[] {
  const deps = new Map<string, Set<string>>(keys.map((key) => [key, new Set<string>()]));
  for (const edge of edges) {
    const from = laneOf.get(edge.from);
    const to = laneOf.get(edge.to);
    if (from !== undefined && to !== undefined && from !== to) deps.get(to)!.add(from);
  }
  const listOf = (key: string) =>
    nodes
      .filter((node) => laneOf.get(node.id) === key && node.feature)
      .map((node) => features[node.feature!]);
  const stage = (key: string): number => {
    if (key === UNSCHEDULED) return 3;
    const list = listOf(key);
    if (tally(list).complete) return 0;
    if (list.some((feature) => feature && (feature.progress === "doing" || isFinished(feature)))) {
      return 1;
    }
    return 2;
  };
  const rank = (a: string, b: string) => stage(a) - stage(b) || a.localeCompare(b);
  const placed: string[] = [];
  const remaining = new Set(keys);
  while (remaining.size) {
    const ready = [...remaining]
      .filter((key) => [...deps.get(key)!].every((dep) => !remaining.has(dep) || dep === key))
      .sort(rank);
    const next = ready[0] ?? [...remaining].sort(rank)[0]!;
    placed.push(next);
    remaining.delete(next);
  }
  const moving = listOf(UNSCHEDULED).some((feature) => feature !== undefined && isActive(feature));
  if (moving) return placed;
  return [...placed.filter((key) => key !== UNSCHEDULED), ...placed.filter((key) => key === UNSCHEDULED)];
}

export function isFrontier(lane: Lane): boolean {
  return lane.active > 0 || lane.graph.nodes.some((node) => node.kind !== "feature");
}

export interface FrontierOrder {
  open: Lane[];
  completed: Lane[];
}

function isLive(lane: Lane): boolean {
  return (
    lane.working > 0 ||
    lane.watching > 0 ||
    lane.active > lane.stale ||
    lane.graph.nodes.some((node) => node.kind !== "feature")
  );
}

export function frontierOrder(lanes: readonly Lane[]): FrontierOrder {
  const completed = lanes.filter((lane) => lane.complete && !isFrontier(lane));
  const rest = lanes.filter((lane) => !completed.includes(lane));
  return {
    open: [
      ...rest.filter(isLive),
      ...rest.filter((lane) => isFrontier(lane) && !isLive(lane)),
      ...rest.filter((lane) => !isFrontier(lane)),
    ],
    completed,
  };
}

export const FOCUS_BEFORE = 1;
export const FOCUS_AFTER = 2;
export const FOCUS_MIN_COLUMNS = 4;
export const FOCUS_MAX_FINISHED = 4;

export interface LaneWindow {
  graph: Graph;
  hiddenBefore: number;
  hiddenAfter: number;
  hiddenFinished: number;
  hiddenDropped: number;
  after: ReadonlyMap<NodeId, string>;
}

export function focusWindow(
  lane: Lane,
  features: Readonly<Record<NodePath, FeatureState>>,
): LaneWindow {
  const doneChains = finishedChains(lane, features);
  const open: Lane = doneChains.size
    ? {
        ...lane,
        graph: {
          nodes: lane.graph.nodes.filter((node) => !doneChains.has(node.id)),
          edges: lane.graph.edges.filter((edge) => !doneChains.has(edge.from) && !doneChains.has(edge.to)),
        },
      }
    : lane;
  const chain = chainWindow(open, features);
  const linked = new Set<NodeId>(open.graph.edges.flatMap((edge) => [edge.from, edge.to]));
  const settled = (node: Graph["nodes"][number]): boolean => {
    if (linked.has(node.id) || !node.feature) return false;
    const feature = features[node.feature];
    return isFinished(feature) || feature?.progress === "dropped";
  };
  const kept: LaneWindow = {
    ...chain,
    graph: { nodes: chain.graph.nodes.filter((node) => !settled(node)), edges: chain.graph.edges },
  };
  const siblings = foldSiblings(kept, open.graph.edges, features);
  const hiddenFinished = chain.graph.nodes.filter(settled).length + doneChains.size + siblings.folded;
  if (!hiddenFinished) return chain;
  const shown = new Set(siblings.window.graph.nodes.map((node) => node.id));
  const hidden = [
    ...chain.graph.nodes.filter(settled).map((node) => node.id),
    ...kept.graph.nodes.filter((node) => !shown.has(node.id)).map((node) => node.id),
    ...doneChains,
  ];
  const byId = new Map(lane.graph.nodes.map((node) => [node.id, node]));
  const hiddenDropped = hidden.filter((id) => {
    const feature = byId.get(id)?.feature;
    return feature !== undefined && features[feature]?.progress === "dropped";
  }).length;
  return { ...siblings.window, hiddenFinished, hiddenDropped };
}

function isSettled(feature: FeatureState | undefined): boolean {
  return isFinished(feature) || feature?.progress === "dropped";
}

function foldSiblings(
  window: LaneWindow,
  laneEdges: readonly GraphEdge[],
  features: Readonly<Record<NodePath, FeatureState>>,
): { window: LaneWindow; folded: number } {
  const { nodes, edges } = window.graph;
  const featureOf = (node: GraphNode) => (node.feature ? features[node.feature] : undefined);
  const settledIds = new Set(nodes.filter((node) => node.kind === "feature" && isSettled(featureOf(node))).map((node) => node.id));
  if (settledIds.size <= FOCUS_MAX_FINISHED) return { window, folded: 0 };
  const openNodes = nodes.filter((node) => !settledIds.has(node.id));
  if (!openNodes.length) return { window, folded: 0 };
  const moving = openNodes.filter((node) => {
    const feature = featureOf(node);
    return node.kind !== "feature" || (feature !== undefined && isActive(feature));
  });
  const anchors = new Set((moving.length ? moving : openNodes).map((node) => node.id));
  const keep = new Set(openNodes.map((node) => node.id));
  for (const edge of edges) {
    if (anchors.has(edge.to)) keep.add(edge.from);
    if (anchors.has(edge.from)) keep.add(edge.to);
  }
  const shown = nodes.filter((node) => keep.has(node.id));
  if (shown.length === nodes.length) return { window, folded: 0 };
  const ids = new Set(shown.map((node) => node.id));
  const parents = new Map<NodeId, NodeId[]>();
  for (const edge of laneEdges) parents.set(edge.to, [...(parents.get(edge.to) ?? []), edge.from]);
  const hiddenAncestors = (id: NodeId): number => {
    const seen = new Set<NodeId>();
    const stack = [...(parents.get(id) ?? [])];
    while (stack.length) {
      const at = stack.pop()!;
      if (seen.has(at)) continue;
      seen.add(at);
      stack.push(...(parents.get(at) ?? []));
    }
    return [...seen].filter((at) => !ids.has(at)).length;
  };
  const after = new Map(window.after);
  for (const node of shown) {
    if (after.has(node.id) || !(parents.get(node.id) ?? []).some((parent) => !ids.has(parent))) continue;
    const n = hiddenAncestors(node.id);
    after.set(node.id, `${n} earlier step${n === 1 ? "" : "s"}`);
  }
  return {
    window: {
      ...window,
      graph: { nodes: shown, edges: edges.filter((edge) => ids.has(edge.from) && ids.has(edge.to)) },
      after,
    },
    folded: nodes.length - shown.length,
  };
}

function finishedChains(lane: Lane, features: Readonly<Record<NodePath, FeatureState>>): Set<NodeId> {
  const root = new Map<NodeId, NodeId>();
  const find = (id: NodeId): NodeId => {
    let at = id;
    while (root.get(at) !== at) at = root.get(at)!;
    return at;
  };
  for (const edge of lane.graph.edges) {
    for (const id of [edge.from, edge.to]) if (!root.has(id)) root.set(id, id);
  }
  for (const edge of lane.graph.edges) root.set(find(edge.from), find(edge.to));
  const chains = new Map<NodeId, NodeId[]>();
  for (const id of root.keys()) chains.set(find(id), [...(chains.get(find(id)) ?? []), id]);
  const byId = new Map(lane.graph.nodes.map((node) => [node.id, node]));
  const settled = (id: NodeId) => {
    const feature = byId.get(id)?.feature ? features[byId.get(id)!.feature!] : undefined;
    return feature !== undefined && isSettled(feature);
  };
  if (lane.complete) return new Set();
  const done = [...chains.values()].filter((ids) => ids.every(settled));
  return new Set(done.flat());
}

function chainWindow(
  lane: Lane,
  features: Readonly<Record<NodePath, FeatureState>>,
): LaneWindow {
  const whole: LaneWindow = {
    graph: lane.graph,
    hiddenBefore: 0,
    hiddenAfter: 0,
    hiddenFinished: 0,
    hiddenDropped: 0,
    after: new Map(),
  };
  const edges = lane.graph.edges;
  const linked = new Set<NodeId>(edges.flatMap((edge) => [edge.from, edge.to]));
  if (!linked.size) return whole;
  const parents = new Map<NodeId, NodeId[]>();
  for (const edge of edges) parents.set(edge.to, [...(parents.get(edge.to) ?? []), edge.from]);
  const depth = new Map<NodeId, number>();
  const visiting = new Set<NodeId>();
  const depthOf = (id: NodeId): number => {
    const known = depth.get(id);
    if (known !== undefined) return known;
    if (visiting.has(id)) return 0;
    visiting.add(id);
    const value = Math.max(0, ...(parents.get(id) ?? []).map((parent) => depthOf(parent) + 1));
    visiting.delete(id);
    depth.set(id, value);
    return value;
  };
  for (const id of linked) depthOf(id);
  const maxDepth = Math.max(...depth.values());
  if (maxDepth + 1 <= FOCUS_MIN_COLUMNS) return whole;

  const featureOf = (id: NodeId) => {
    const node = lane.graph.nodes.find((item) => item.id === id);
    return node?.feature ? features[node.feature] : undefined;
  };
  const activeDepths = [...linked]
    .filter((id) => {
      const node = lane.graph.nodes.find((item) => item.id === id);
      if (node && node.kind !== "feature") return true;
      const feature = featureOf(id);
      return feature !== undefined && (isActive(feature) || feature.gate === "awaiting_decision");
    })
    .map((id) => depth.get(id)!);
  let focusLo: number;
  let focusHi: number;
  if (activeDepths.length) {
    focusLo = Math.min(...activeDepths);
    focusHi = Math.max(...activeDepths);
  } else {
    const finishedDepths = [...linked].filter((id) => isFinished(featureOf(id))).map((id) => depth.get(id)!);
    focusLo = focusHi = finishedDepths.length ? Math.max(...finishedDepths) : 0;
  }
  let lo = Math.max(0, focusLo - FOCUS_BEFORE);
  let hi = Math.min(maxDepth, focusHi + FOCUS_AFTER);
  while (hi - lo < 2 && (lo > 0 || hi < maxDepth)) {
    if (lo > 0) lo -= 1;
    else hi += 1;
  }
  const hidden = (id: NodeId) => linked.has(id) && (depth.get(id)! < lo || depth.get(id)! > hi);
  const nodes = lane.graph.nodes.filter((node) => !hidden(node.id));
  const ids = new Set(nodes.map((node) => node.id));
  const hiddenBefore = [...linked].filter((id) => depth.get(id)! < lo).length;
  const hiddenAfter = [...linked].filter((id) => depth.get(id)! > hi).length;
  const after = new Map<NodeId, string>();
  for (const node of nodes) {
    if ((parents.get(node.id) ?? []).some((parent) => !ids.has(parent))) {
      after.set(node.id, `${hiddenBefore} earlier step${hiddenBefore === 1 ? "" : "s"}`);
    }
  }
  return {
    graph: { nodes, edges: edges.filter((edge) => ids.has(edge.from) && ids.has(edge.to)) },
    hiddenBefore,
    hiddenAfter,
    hiddenFinished: 0,
    hiddenDropped: 0,
    after,
  };
}
