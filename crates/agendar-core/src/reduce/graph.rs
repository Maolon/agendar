use std::collections::{BTreeMap, BTreeSet, VecDeque};

use crate::model::ids::{EventId, NodePath};
use crate::model::state::{
    DecisionLifecycle, DecisionState, Graph, GraphEdge, GraphNode, GraphNodeId, GraphNodeKind,
    NeedsKind, ProjectState,
};
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedEdge {
    pub upstream: NodePath,
    pub downstream: NodePath,
    pub source_event: EventId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedEdge {
    pub upstream: NodePath,
    pub downstream: NodePath,
    pub source_event: EventId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclaredDeps {
    pub node: NodePath,
    pub depends_on: Vec<NodePath>,
    pub source: EventId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingEdge {
    pub upstream: NodePath,
    pub downstream: NodePath,
    pub source_event: EventId,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlanEdges {
    pub accepted: Vec<AcceptedEdge>,
    pub rejected: Vec<RejectedEdge>,
    pub missing: Vec<MissingEdge>,
}

impl PlanEdges {
    pub fn accepted_by_downstream(&self) -> BTreeMap<NodePath, Vec<NodePath>> {
        let mut map: BTreeMap<NodePath, Vec<NodePath>> = BTreeMap::new();
        for edge in &self.accepted {
            map.entry(edge.downstream.clone())
                .or_default()
                .push(edge.upstream.clone());
        }
        for values in map.values_mut() {
            values.sort();
            values.dedup();
        }
        map
    }
}

pub fn plan_edges(
    declared: &[DeclaredDeps],
    features: &BTreeSet<NodePath>,
    order_index: &BTreeMap<EventId, usize>,
) -> PlanEdges {
    struct Candidate {
        order: usize,
        source: EventId,
        upstream: NodePath,
        downstream: NodePath,
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    for feature in declared {
        for upstream in &feature.depends_on {
            candidates.push(Candidate {
                order: order_index
                    .get(&feature.source)
                    .copied()
                    .unwrap_or(usize::MAX),
                source: feature.source.clone(),
                upstream: upstream.clone(),
                downstream: feature.node.clone(),
            });
        }
    }
    candidates.sort_by(|left, right| {
        (left.order, left.downstream.as_str(), left.upstream.as_str()).cmp(&(
            right.order,
            right.downstream.as_str(),
            right.upstream.as_str(),
        ))
    });

    let mut plan = PlanEdges::default();
    let mut adjacency: BTreeMap<NodePath, BTreeSet<NodePath>> = BTreeMap::new();
    for candidate in candidates {
        if !features.contains(&candidate.upstream) {
            plan.missing.push(MissingEdge {
                upstream: candidate.upstream,
                downstream: candidate.downstream,
                source_event: candidate.source,
            });
            continue;
        }
        let closes_cycle = candidate.upstream == candidate.downstream
            || reachable(&adjacency, &candidate.downstream, &candidate.upstream);
        if closes_cycle {
            plan.rejected.push(RejectedEdge {
                upstream: candidate.upstream,
                downstream: candidate.downstream,
                source_event: candidate.source,
            });
        } else {
            adjacency
                .entry(candidate.upstream.clone())
                .or_default()
                .insert(candidate.downstream.clone());
            plan.accepted.push(AcceptedEdge {
                upstream: candidate.upstream,
                downstream: candidate.downstream,
                source_event: candidate.source,
            });
        }
    }
    plan
}

pub fn reachable(
    adjacency: &BTreeMap<NodePath, BTreeSet<NodePath>>,
    from: &NodePath,
    to: &NodePath,
) -> bool {
    if from == to {
        return true;
    }
    let mut seen: BTreeSet<NodePath> = BTreeSet::new();
    let mut queue: VecDeque<NodePath> = VecDeque::new();
    queue.push_back(from.clone());
    while let Some(node) = queue.pop_front() {
        if !seen.insert(node.clone()) {
            continue;
        }
        if let Some(next) = adjacency.get(&node) {
            for candidate in next {
                if candidate == to {
                    return true;
                }
                queue.push_back(candidate.clone());
            }
        }
    }
    false
}

pub fn descendants(
    adjacency: &BTreeMap<NodePath, BTreeSet<NodePath>>,
    start: &NodePath,
) -> Vec<NodePath> {
    let mut seen: BTreeSet<NodePath> = BTreeSet::new();
    let mut queue: VecDeque<NodePath> = VecDeque::new();
    if let Some(next) = adjacency.get(start) {
        for node in next {
            queue.push_back(node.clone());
        }
    }
    while let Some(node) = queue.pop_front() {
        if !seen.insert(node.clone()) {
            continue;
        }
        if let Some(next) = adjacency.get(&node) {
            for candidate in next {
                if candidate != start {
                    queue.push_back(candidate.clone());
                }
            }
        }
    }
    seen.into_iter().collect()
}

pub fn all_descendants(
    nodes: &BTreeSet<NodePath>,
    accepted: &[AcceptedEdge],
) -> BTreeMap<NodePath, Vec<NodePath>> {
    let paths: Vec<&NodePath> = nodes.iter().collect();
    let id_of: BTreeMap<&NodePath, usize> = paths
        .iter()
        .enumerate()
        .map(|(id, path)| (*path, id))
        .collect();
    let mut adjacency: Vec<Vec<usize>> = vec![Vec::new(); paths.len()];
    for edge in accepted {
        if let (Some(&from), Some(&to)) = (id_of.get(&edge.upstream), id_of.get(&edge.downstream)) {
            adjacency[from].push(to);
        }
    }
    let mut seen_by = vec![usize::MAX; paths.len()];
    let mut result = BTreeMap::new();
    for (start, path) in paths.iter().enumerate() {
        seen_by[start] = start;
        let mut found: Vec<usize> = Vec::new();
        let mut queue = VecDeque::from([start]);
        while let Some(node) = queue.pop_front() {
            for &next in &adjacency[node] {
                if seen_by[next] != start {
                    seen_by[next] = start;
                    found.push(next);
                    queue.push_back(next);
                }
            }
        }
        found.sort_unstable();
        result.insert(
            (*path).clone(),
            found.into_iter().map(|id| paths[id].clone()).collect(),
        );
    }
    result
}

pub fn ancestors(
    adjacency: &BTreeMap<NodePath, BTreeSet<NodePath>>,
    start: &NodePath,
) -> Vec<NodePath> {
    let reverse = reverse_adjacency(adjacency);
    descendants(&reverse, start)
}

fn reverse_adjacency(
    adjacency: &BTreeMap<NodePath, BTreeSet<NodePath>>,
) -> BTreeMap<NodePath, BTreeSet<NodePath>> {
    let mut reverse: BTreeMap<NodePath, BTreeSet<NodePath>> = BTreeMap::new();
    for (upstream, downstreams) in adjacency {
        for downstream in downstreams {
            reverse
                .entry(downstream.clone())
                .or_default()
                .insert(upstream.clone());
        }
    }
    reverse
}

pub fn build_graph(project: &ProjectState) -> Graph {
    let mut nodes: Vec<GraphNode> = Vec::new();
    let mut edges: Vec<GraphEdge> = Vec::new();
    let need_for = |source: &EventId, kind: NeedsKind| -> Option<String> {
        project
            .needs_you
            .iter()
            .find(|need| &need.source == source && need.kind == kind)
            .map(|need| need.id.clone())
    };
    for (node, feature) in &project.features {
        nodes.push(GraphNode {
            id: GraphNodeId::feature(node),
            kind: GraphNodeKind::Feature,
            label: feature.title.clone(),
            feature: Some(node.clone()),
            need_id: None,
            state: feature.progress.as_str().to_owned(),
            assumed: feature.basis != crate::model::state::Basis::Firm,
        });
        let source = feature.field_sources.get("depends_on").cloned();
        if let Some(source) = source {
            for upstream in &feature.accepted_depends_on {
                edges.push(GraphEdge {
                    from: GraphNodeId::feature(upstream),
                    to: GraphNodeId::feature(node),
                    source_event: source.clone(),
                });
            }
        }
    }
    for (ask, decision) in &project.decisions {
        let need_id =
            need_for(ask, NeedsKind::Decide).or_else(|| need_for(ask, NeedsKind::Confirm));
        nodes.push(GraphNode {
            id: GraphNodeId::decision(ask),
            kind: GraphNodeKind::Decision,
            label: decision.card.question.clone(),
            feature: Some(decision.node.clone()),
            need_id,
            state: decision.lifecycle.as_str().to_owned(),
            assumed: decision.mode == crate::model::ids::Mode::Assume,
        });
        edges.push(GraphEdge {
            from: GraphNodeId::decision(ask),
            to: GraphNodeId::feature(&decision.node),
            source_event: ask.clone(),
        });
    }
    for (delivery, state) in &project.deliveries {
        nodes.push(GraphNode {
            id: GraphNodeId::review(delivery),
            kind: GraphNodeKind::Review,
            label: state.name.clone(),
            feature: Some(state.node.clone()),
            need_id: need_for(delivery, NeedsKind::Review),
            state: review_state(state.review).to_owned(),
            assumed: false,
        });
        edges.push(GraphEdge {
            from: GraphNodeId::review(delivery),
            to: GraphNodeId::feature(&state.node),
            source_event: delivery.clone(),
        });
    }
    nodes.sort_by(|left, right| left.id.cmp(&right.id));
    edges.sort_by(|left, right| {
        (
            left.from.as_str(),
            left.to.as_str(),
            left.source_event.as_str(),
        )
            .cmp(&(
                right.from.as_str(),
                right.to.as_str(),
                right.source_event.as_str(),
            ))
    });
    Graph { nodes, edges }
}

fn review_state(review: crate::model::state::ReviewStatus) -> &'static str {
    match review {
        crate::model::state::ReviewStatus::Pending => "pending",
        crate::model::state::ReviewStatus::Accepted => "accepted",
        crate::model::state::ReviewStatus::SentBack => "sent_back",
    }
}

pub fn pending_decisions(
    decisions: &BTreeMap<EventId, DecisionState>,
    node: &NodePath,
) -> Vec<EventId> {
    decisions
        .iter()
        .filter(|(_, decision)| {
            &decision.node == node
                && decision.lifecycle == DecisionLifecycle::Open
                && decision.mode == crate::model::ids::Mode::Ask
        })
        .map(|(ask, _)| ask.clone())
        .collect()
}
