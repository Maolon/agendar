import { LOCAL_KEYS, readJson, writeJson } from "./localStore";
import type { InboxSelection, ProjectTab, Selection } from "./ui";

export interface ProjectPage {
  tab: ProjectTab;
  threadId?: string;
  tag?: string;
}

const TABS: readonly ProjectTab[] = ["radar", "threads", "agents", "resources"];

const text = (value: unknown): string | undefined => (typeof value === "string" && value ? value : undefined);

export function durableSelection(selection: Selection | null): Selection | null {
  if (!selection) return null;
  if (selection.kind === "project") {
    return { kind: "project", id: selection.id, ...(selection.tab ? { tab: selection.tab } : {}) };
  }
  if (selection.kind === "inbox") {
    const { project, threadId, tag } = selection;
    return { kind: "inbox", ...(project ? { project } : {}), ...(threadId ? { threadId } : {}), ...(tag ? { tag } : {}) };
  }
  return { kind: selection.kind, id: selection.id };
}

function parseSelection(value: unknown): Selection | null {
  if (!value || typeof value !== "object") return null;
  const raw = value as Record<string, unknown>;
  const id = text(raw.id);
  switch (raw.kind) {
    case "project": {
      if (!id) return null;
      const tab = TABS.find((candidate) => candidate === raw.tab);
      return { kind: "project", id, ...(tab ? { tab } : {}) };
    }
    case "inbox": {
      const project = text(raw.project);
      const threadId = text(raw.threadId);
      const tag = text(raw.tag);
      return { kind: "inbox", ...(project ? { project } : {}), ...(threadId ? { threadId } : {}), ...(tag ? { tag } : {}) };
    }
    case "resources": return {kind:"resources",id:"resources"};
    case "need":
    case "settings":
      return id ? { kind: raw.kind, id } : null;
    default:
      return null;
  }
}

export function loadLastPage(): Selection | null {
  return parseSelection(readJson(LOCAL_KEYS.lastPage));
}

export function saveLastPage(selection: Selection | null): void {
  writeJson(LOCAL_KEYS.lastPage, durableSelection(selection));
}

function loadProjectPages(): Record<string, ProjectPage> {
  const value = readJson(LOCAL_KEYS.projectPages);
  if (!value || typeof value !== "object" || Array.isArray(value)) return {};
  const pages: Record<string, ProjectPage> = {};
  for (const [slug, entry] of Object.entries(value as Record<string, unknown>)) {
    if (!entry || typeof entry !== "object") continue;
    const raw = entry as Record<string, unknown>;
    const tab = TABS.find((candidate) => candidate === raw.tab);
    if (!tab) continue;
    const threadId = text(raw.threadId);
    const tag = text(raw.tag);
    pages[slug] = { tab, ...(threadId ? { threadId } : {}), ...(tag ? { tag } : {}) };
  }
  return pages;
}

export function loadProjectPage(slug: string): ProjectPage | undefined {
  return loadProjectPages()[slug];
}

export function saveProjectPage(slug: string, page: Partial<ProjectPage>): void {
  const pages = loadProjectPages();
  const before: ProjectPage = pages[slug] ?? { tab: "radar" };
  const next: ProjectPage = { ...before, ...page };
  if (!next.threadId) delete next.threadId;
  if (!next.tag) delete next.tag;
  pages[slug] = next;
  writeJson(LOCAL_KEYS.projectPages, pages);
}

export function rememberedThreads(slug: string): InboxSelection {
  const page = loadProjectPage(slug);
  return {
    kind: "inbox",
    project: slug,
    ...(page?.threadId ? { threadId: page.threadId } : {}),
    ...(page?.tag ? { tag: page.tag } : {}),
  };
}

export function withRememberedTab(next: Selection | null, current: Selection | null): Selection | null {
  if (!next || next.kind !== "project" || next.tab || next.point) return next;
  if (current?.kind === "project" && current.id === next.id) return next;
  const tab = loadProjectPage(next.id)?.tab;
  return tab && tab !== "radar" ? { ...next, tab } : next;
}
