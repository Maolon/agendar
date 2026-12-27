import { useEffect, useState } from "react";
import type { AgendarClient } from "../api/client";
import type { Graph, ProjectSlug, Snapshot, UtcTime } from "../api/types";
import { isMotionEligible, type MotionPulse } from "../graph/motion";

export type GraphRecord = Record<ProjectSlug, Graph | null | undefined>;

const kept = new WeakMap<AgendarClient, Map<ProjectSlug, Graph>>();

function keptGraphs(client: AgendarClient, slugs: readonly ProjectSlug[]): GraphRecord {
  const graphs: GraphRecord = {};
  for (const slug of slugs) {
    const graph = kept.get(client)?.get(slug);
    if (graph) graphs[slug] = graph;
  }
  return graphs;
}

export function useProjectGraphs(
  client: AgendarClient,
  slugs: readonly ProjectSlug[],
  anchor: UtcTime,
): GraphRecord {
  const [graphs, setGraphs] = useState<GraphRecord>(() => keptGraphs(client, slugs));
  const key = [...new Set(slugs.filter(Boolean))].sort().join("|");

  useEffect(() => {
    if (!key) return;
    let cancelled = false;
    for (const slug of key.split("|")) {
      void client.getProject({ project: slug }).then(
        (data) => {
          if (!kept.has(client)) kept.set(client, new Map());
          kept.get(client)!.set(slug, data.graph);
          if (!cancelled) setGraphs((current) => ({ ...current, [slug]: data.graph }));
        },
        () => {
          if (!cancelled) setGraphs((current) => ({ ...current, [slug]: null }));
        },
      );
    }
    return () => {
      cancelled = true;
    };
  }, [client, key, anchor]);

  return graphs;
}

export function pulseEligible(snapshot: Snapshot, pulse: MotionPulse): boolean {
  const project = snapshot.state.projects[pulse.project];
  if (!project) return false;
  const feature = project.features[pulse.node];
  const session = feature?.session ? project.sessions[feature.session] : undefined;
  return isMotionEligible(feature, snapshot.state.evaluated_at, session?.last_event_ts);
}
