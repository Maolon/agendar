import { createContext, useContext } from "react";
import type { ProjectState, Snapshot } from "../api/types";
import type { IconName } from "../components/Icon";
import { threadTitle } from "./mailbox";

export type AppDeepLink =
  | { kind: "decision"; project: string; id: string }
  | { kind: "delivery"; project: string; id: string }
  | { kind: "report"; project: string; id: string }
  | { kind: "step"; project: string; node: string }
  | { kind: "thread"; project: string; id: string };

export type OpenDeepLink = (target: AppDeepLink) => void;

export const DeepLinkContext = createContext<OpenDeepLink | null>(null);
export function useOpenDeepLink(): OpenDeepLink | null {
  return useContext(DeepLinkContext);
}

export const DEEP_LINK_PATTERN = /agendar:\/\/(ask|delivery|report|step|thread)\/([A-Za-z0-9_\-/]+(?:\.[A-Za-z0-9_\-/]+)*)/g;

const KIND: Record<string, AppDeepLink["kind"]> = {
  ask: "decision",
  delivery: "delivery",
  report: "report",
  step: "step",
  thread: "thread",
};

export const DEEP_LINK_ICON: Record<AppDeepLink["kind"], IconName> = {
  decision: "help-circle",
  delivery: "package",
  report: "file-text",
  step: "circle-dot",
  thread: "message-square",
};

function has(project: ProjectState, kind: AppDeepLink["kind"], id: string): boolean {
  switch (kind) {
    case "decision":
      return Boolean(project.decisions[id]);
    case "delivery":
      return Boolean(project.deliveries[id]);
    case "report":
      return Boolean(project.reports?.some((report) => report.id === id));
    case "step":
      return Boolean(project.features[id]);
    case "thread":
      return Boolean(project.mail?.[id]);
  }
}

function searchOrder(snapshot?: Snapshot, active?: ProjectState): ProjectState[] {
  const all = snapshot ? Object.values(snapshot.state.projects) : [];
  if (!active) return all;
  return [active, ...all.filter((project) => project.summary.slug !== active.summary.slug)];
}

function make(kind: AppDeepLink["kind"], project: string, id: string): AppDeepLink {
  return kind === "step" ? { kind, project, node: id } : { kind, project, id };
}

export function parseDeepLink(url: string, snapshot?: Snapshot, active?: ProjectState): AppDeepLink | null {
  const match = /^agendar:\/\/([a-z]+)\/(.+)$/.exec(url.trim());
  if (!match) return null;
  const kind = KIND[match[1]!];
  if (!kind) return null;
  const parts = match[2]!.split("/").filter(Boolean);
  if (!parts.length) return null;
  const projects = searchOrder(snapshot, active);

  if (parts.length > 1) {
    const named = projects.find((project) => project.summary.slug === parts[0]);
    if (named) return make(kind, named.summary.slug, parts.slice(1).join("/"));
  }
  const id = parts.join("/");
  const owner = projects.find((project) => has(project, kind, id));
  if (owner) return make(kind, owner.summary.slug, id);
  return active ? make(kind, active.summary.slug, id) : null;
}

export function deepLinkLabel(target: AppDeepLink, snapshot?: Snapshot, active?: ProjectState): string {
  const project =
    active?.summary.slug === target.project ? active : snapshot?.state.projects[target.project];
  switch (target.kind) {
    case "decision":
      return project?.decisions[target.id]?.card.question ?? target.id;
    case "delivery":
      return project?.deliveries[target.id]?.name ?? target.id;
    case "report":
      return project?.reports?.find((report) => report.id === target.id)?.title ?? target.id;
    case "step":
      return project?.features[target.node]?.title ?? target.node;
    case "thread": {
      const thread = project?.mail?.[target.id];
      return thread ? threadTitle(thread) : target.id;
    }
  }
}
