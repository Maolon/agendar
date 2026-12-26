import { tx } from "../i18n";
import type { Graph, GraphEdge, GraphNode, NodePath, ProjectState } from "../api/types";

export type NodeId = string;

export interface GraphIndex {
  nodes: ReadonlyMap<NodeId, GraphNode>;
  order: NodeId[];
  children: ReadonlyMap<NodeId, NodeId[]>;
  parents: ReadonlyMap<NodeId, NodeId[]>;
  edges: GraphEdge[];
}

function push(map: Map<NodeId, NodeId[]>, key: NodeId, value: NodeId): void {
  const list = map.get(key);
  if (!list || list.includes(value)) return;
  list.push(value);
}

export function indexGraph(graph: Graph): GraphIndex {
  const nodes = new Map<NodeId, GraphNode>();
  const order: NodeId[] = [];
  for (const node of graph.nodes) {
    if (nodes.has(node.id)) continue;
    nodes.set(node.id, node);
    order.push(node.id);
  }
  const children = new Map<NodeId, NodeId[]>(order.map((id) => [id, []]));
  const parents = new Map<NodeId, NodeId[]>(order.map((id) => [id, []]));
  const edges: GraphEdge[] = [];
  const seen = new Set<string>();
  for (const edge of graph.edges) {
    if (!nodes.has(edge.from) || !nodes.has(edge.to)) continue;
    if (edge.from === edge.to) continue;
    push(children, edge.from, edge.to);
    push(parents, edge.to, edge.from);
    const key = `${edge.from}\u0000${edge.to}`;
    if (seen.has(key)) continue;
    seen.add(key);
    edges.push(edge);
  }
  return { nodes, order, children, parents, edges };
}

function walk(start: NodeId, adjacency: ReadonlyMap<NodeId, NodeId[]>): Set<NodeId> {
  const seen = new Set<NodeId>();
  const queue: NodeId[] = [...(adjacency.get(start) ?? [])];
  while (queue.length) {
    const id = queue.shift();
    if (id === undefined || seen.has(id)) continue;
    seen.add(id);
    for (const next of adjacency.get(id) ?? []) {
      if (!seen.has(next)) queue.push(next);
    }
  }
  return seen;
}

export function ancestorsOf(index: GraphIndex, id: NodeId): Set<NodeId> {
  return walk(id, index.parents);
}

export function descendantsOf(index: GraphIndex, id: NodeId): Set<NodeId> {
  return walk(id, index.children);
}

export interface Highlight {
  nodes: Set<NodeId>;
  edges: Set<string>;
}

export function highlightSets(index: GraphIndex, selected: NodeId | null): Highlight {
  const nodes = new Set<NodeId>();
  const edges = new Set<NodeId>();
  if (!selected || !index.nodes.has(selected)) return { nodes, edges };
  const upstream = ancestorsOf(index, selected);
  const downstream = descendantsOf(index, selected);
  nodes.add(selected);
  for (const id of upstream) nodes.add(id);
  for (const id of downstream) nodes.add(id);
  for (const edge of index.edges) {
    const inbound =
      (edge.to === selected || upstream.has(edge.to)) && upstream.has(edge.from);
    const outbound =
      (edge.from === selected || downstream.has(edge.from)) && downstream.has(edge.to);
    if (inbound || outbound) edges.add(edgeKey(edge));
  }
  return { nodes, edges };
}

export function edgeKey(edge: { from: NodeId; to: NodeId }): NodeId {
  return `${edge.from}\u0000${edge.to}`;
}

export function isHighlighted(highlight: Highlight, edge: { from: NodeId; to: NodeId }): boolean {
  return highlight.edges.has(edgeKey(edge));
}

export function nodeLabel(
  index: GraphIndex,
  project: ProjectState | null | undefined,
  id: NodeId,
): string {
  const node = index.nodes.get(id);
  const feature: NodePath | undefined = node?.feature;
  if (feature && project?.features[feature]) return project.features[feature].title;
  return node?.label ?? id;
}

export function orderedDescendants(
  index: GraphIndex,
  id: NodeId,
  position?: (node: NodeId) => { x: number; y: number } | undefined,
): NodeId[] {
  const distance = new Map<NodeId, number>();
  const queue: NodeId[] = [];
  for (const child of index.children.get(id) ?? []) {
    if (distance.has(child)) continue;
    distance.set(child, 1);
    queue.push(child);
  }
  while (queue.length) {
    const current = queue.shift()!;
    for (const child of index.children.get(current) ?? []) {
      if (distance.has(child)) continue;
      distance.set(child, (distance.get(current) ?? 0) + 1);
      queue.push(child);
    }
  }
  const ordinal = new Map<NodeId, number>(index.order.map((node, at) => [node, at]));
  const ids = [...distance.keys()];
  return ids.sort((a, b) => {
    const pa = position?.(a);
    const pb = position?.(b);
    if (pa && pb) {
      if (pa.x !== pb.x) return pa.x - pb.x;
      if (pa.y !== pb.y) return pa.y - pb.y;
    } else if (pa) {
      return -1;
    } else if (pb) {
      return 1;
    }
    const da = distance.get(a) ?? 0;
    const db = distance.get(b) ?? 0;
    if (da !== db) return da - db;
    const oa = ordinal.get(a) ?? 0;
    const ob = ordinal.get(b) ?? 0;
    if (oa !== ob) return oa - ob;
    return a.localeCompare(b);
  });
}

export interface UnblockText {
  labels: string[];
  text: string;
}

export function unblockText(
  index: GraphIndex,
  project: ProjectState | null | undefined,
  id: NodeId,
  position?: (node: NodeId) => { x: number; y: number } | undefined,
): UnblockText | null {
  return textFor(index, project, orderedDescendants(index, id, position));
}

function textFor(
  index: GraphIndex,
  project: ProjectState | null | undefined,
  ids: NodeId[],
): UnblockText | null {
  if (!ids.length) return null;
  const labels = ids.map((node) => nodeLabel(index, project, node));
  const [first, ...rest] = labels;
  const text = rest.length
    ? tx("tr.unblocks_then", { first: first ?? "", rest: rest.join(tx("tr.and")) })
    : tx("tr.unblocks", { first: first ?? "" });
  return { labels, text };
}

export function reviewUnblockText(
  index: GraphIndex,
  project: ProjectState | null | undefined,
  reviewId: NodeId,
  featureId: NodeId,
  position?: (node: NodeId) => { x: number; y: number } | undefined,
): UnblockText | null {
  const direct = orderedDescendants(index, reviewId, position).filter((id) => id !== featureId);
  if (direct.length) return textFor(index, project, direct);
  const throughFeature = orderedDescendants(index, featureId, position).filter(
    (id) => id !== reviewId,
  );
  return textFor(index, project, throughFeature);
}

export function decisionNodeId(askId: string): NodeId {
  return `decision:${askId}`;
}

export function reviewNodeId(deliveryId: string): NodeId {
  return `review:${deliveryId}`;
}

export function featureNodeId(node: NodePath): NodeId {
  return `feature:${node}`;
}
