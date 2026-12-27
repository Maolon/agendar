import type { FeatureState, ProjectState, Snapshot } from "../api/types";
import { shortProjectTitle } from "../components/TrayPopover";
import { DEEP_LINK_PATTERN, deepLinkLabel, parseDeepLink, type AppDeepLink } from "./deepLinks";
import { inboxProjects } from "./mailbox";
import { isActive, isOverdue, isStale } from "./project";

export type MentionKind = "#" | "@";

export interface MentionTrigger {
  kind: MentionKind;
  start: number;
  end: number;
  query: string;
}

export type MentionTone = "working" | "done" | "warn" | "error";

export interface MentionItem {
  kind: MentionKind;
  id: string;
  token: string;
  label: string;
  meta: string;
  tone?: MentionTone;
}

export interface MentionCatalog {
  projects: MentionItem[];
  steps: MentionItem[];
}

export type BodySegment =
  | { kind: "text"; text: string }
  | { kind: "project"; raw: string; slug: string; label: string; start: number; end: number }
  | { kind: "step"; raw: string; project: string; node: string; label: string; start: number; end: number }
  | { kind: "link"; raw: string; target: AppDeepLink; label: string; start: number; end: number };

const BEFORE_REJECT = /[A-Za-z0-9_/:]/;
const AFTER_REJECT = /[A-Za-z0-9_]/;
const MAX_QUERY = 48;

function isBeforeBoundary(char: string | undefined): boolean {
  return char === undefined || !BEFORE_REJECT.test(char);
}

function isAfterBoundary(char: string | undefined): boolean {
  return char === undefined || !AFTER_REJECT.test(char);
}

export function detectMentionTrigger(text: string, caret: number): MentionTrigger | null {
  if (caret <= 0 || caret > text.length) return null;
  let index = caret - 1;
  while (index >= 0 && caret - index <= MAX_QUERY + 1) {
    const ch = text[index]!;
    if (ch === "#" || ch === "@") {
      if (!isBeforeBoundary(text[index - 1])) return null;
      return {
        kind: ch,
        start: index,
        end: caret,
        query: text.slice(index + 1, caret),
      };
    }
    if (/\s/.test(ch)) return null;
    index -= 1;
  }
  return null;
}

function stepTone(feature: FeatureState): MentionTone | undefined {
  if (isStale(feature)) return "error";
  if (isActive(feature)) return "working";
  if (feature.progress === "done" || feature.progress === "verified") return "done";
  if (feature.paused || feature.eta?.paused || isOverdue(feature)) return "warn";
  return undefined;
}

function stepRank(feature: FeatureState): number {
  if (isActive(feature)) return 0;
  if (isOverdue(feature) || feature.paused || feature.eta?.paused) return 1;
  if (isStale(feature)) return 2;
  if (feature.progress === "doing") return 3;
  if (feature.progress === "planned") return 4;
  return 5;
}

export function buildMentionCatalog(snapshot?: Snapshot, activeProject?: ProjectState): MentionCatalog {
  const seen = new Set<string>();
  const projectList: ProjectState[] = [];
  if (snapshot) {
    for (const item of inboxProjects(snapshot)) {
      if (seen.has(item.summary.slug)) continue;
      seen.add(item.summary.slug);
      projectList.push(item);
    }
  }
  if (activeProject && !seen.has(activeProject.summary.slug)) {
    seen.add(activeProject.summary.slug);
    projectList.push(activeProject);
  }

  const projects: MentionItem[] = projectList.map((item) => {
    const slug = item.summary.slug;
    const label = shortProjectTitle(item.summary.title);
    const tone: MentionTone | undefined = Object.values(item.features).some(isActive) ? "working" : undefined;
    return {
      kind: "#",
      id: slug,
      token: `#${slug}`,
      label,
      meta: slug.toLowerCase() === label.toLowerCase() ? "" : slug,
      ...(tone ? { tone } : {}),
    };
  });

  const steps: MentionItem[] = activeProject
    ? Object.values(activeProject.features)
        .filter((feature) => feature.progress !== "dropped")
        .sort((a, b) => stepRank(a) - stepRank(b) || a.title.localeCompare(b.title))
        .map((feature) => {
          const tone = stepTone(feature);
          return {
            kind: "@",
            id: feature.node,
            token: `@${feature.node}`,
            label: feature.title,
            meta: feature.node,
            ...(tone ? { tone } : {}),
          };
        })
    : [];

  return { projects, steps };
}

function scoreMatch(item: MentionItem, query: string): number {
  if (!query) return 1;
  const label = item.label.toLowerCase();
  const id = item.id.toLowerCase();
  if (id === query || label === query) return 4;
  if (label.startsWith(query) || id.startsWith(query)) return 3;
  if (label.split(/[\s\-_/]+/).some((part) => part.startsWith(query))) return 2;
  if (label.includes(query) || id.includes(query)) return 1;
  return 0;
}

export function matchMentionCandidates(catalog: MentionCatalog, trigger: MentionTrigger, limit = 8): MentionItem[] {
  const source = trigger.kind === "#" ? catalog.projects : catalog.steps;
  const query = trigger.query.trim().toLowerCase();
  if (!query) return source.slice(0, limit);
  return source
    .map((item, index) => ({ item, score: scoreMatch(item, query), index }))
    .filter((entry) => entry.score > 0)
    .sort((a, b) => b.score - a.score || a.index - b.index)
    .slice(0, limit)
    .map((entry) => entry.item);
}

export interface TagIndex {
  snapshot?: Snapshot | undefined;
  active?: ProjectState | undefined;
  projects: Map<string, { slug: string; label: string }>;
  steps: Map<string, { project: string; node: string; label: string }>;
}

export function buildTagIndex(activeProject?: ProjectState, snapshot?: Snapshot): TagIndex {
  const projects = new Map<string, { slug: string; label: string }>();
  const allProjects: ProjectState[] = [];
  if (snapshot) {
    for (const item of Object.values(snapshot.state.projects)) {
      allProjects.push(item);
      projects.set(item.summary.slug.toLowerCase(), {
        slug: item.summary.slug,
        label: shortProjectTitle(item.summary.title),
      });
    }
  }
  if (activeProject && !projects.has(activeProject.summary.slug.toLowerCase())) {
    allProjects.push(activeProject);
    projects.set(activeProject.summary.slug.toLowerCase(), {
      slug: activeProject.summary.slug,
      label: shortProjectTitle(activeProject.summary.title),
    });
  }

  const steps = new Map<string, { project: string; node: string; label: string }>();
  const orderedProjects = activeProject
    ? [activeProject, ...allProjects.filter((item) => item.summary.slug !== activeProject.summary.slug)]
    : allProjects;
  for (const item of orderedProjects) {
    for (const feature of Object.values(item.features)) {
      const key = feature.node.toLowerCase();
      if (!steps.has(key)) {
        steps.set(key, {
          project: item.summary.slug,
          node: feature.node,
          label: feature.title,
        });
      }
    }
  }
  return { snapshot, active: activeProject, projects, steps };
}

export function parseBodyTags(text: string, activeProject?: ProjectState, snapshot?: Snapshot): BodySegment[] {
  return parseTagsWith(text, buildTagIndex(activeProject, snapshot));
}

export function parseTagsWith(text: string, index: TagIndex): BodySegment[] {
  if (!text) return [];
  const segments: BodySegment[] = [];
  let last = 0;
  for (const match of text.matchAll(DEEP_LINK_PATTERN)) {
    const start = match.index;
    const raw = match[0];
    const target = parseDeepLink(raw, index.snapshot, index.active);
    if (!target) continue;
    if (start > last) segments.push(...parseMentions(text.slice(last, start), index, last));
    segments.push({
      kind: "link",
      raw,
      target,
      label: deepLinkLabel(target, index.snapshot, index.active),
      start,
      end: start + raw.length,
    });
    last = start + raw.length;
  }
  if (last < text.length) segments.push(...parseMentions(text.slice(last), index, last));
  return segments;
}

function parseMentions(text: string, index: TagIndex, offset: number): BodySegment[] {
  if (index.projects.size === 0 && index.steps.size === 0) {
    return [{ kind: "text", text }];
  }

  const segments: BodySegment[] = [];
  const pattern = /([#@])([A-Za-z0-9][A-Za-z0-9._/-]*)/g;
  let last = 0;
  let match: RegExpExecArray | null;

  while ((match = pattern.exec(text)) !== null) {
    const start = match.index;
    const raw = match[0]!;
    const end = start + raw.length;
    const symbol = match[1] as MentionKind;
    const key = match[2]!.toLowerCase();
    if (!isBeforeBoundary(text[start - 1]) || !isAfterBoundary(text[end])) continue;

    if (symbol === "#") {
      const found = index.projects.get(key);
      if (!found) continue;
      if (start > last) segments.push({ kind: "text", text: text.slice(last, start) });
      segments.push({ kind: "project", raw, slug: found.slug, label: found.label, start: offset + start, end: offset + end });
      last = end;
    } else {
      const found = index.steps.get(key);
      if (!found) continue;
      if (start > last) segments.push({ kind: "text", text: text.slice(last, start) });
      segments.push({
        kind: "step",
        raw,
        project: found.project,
        node: found.node,
        label: found.label,
        start: offset + start,
        end: offset + end,
      });
      last = end;
    }
  }

  if (last < text.length) segments.push({ kind: "text", text: text.slice(last) });
  return segments;
}

export function atomicBackspaceRange(
  text: string,
  caret: number,
  activeProject?: ProjectState,
  snapshot?: Snapshot,
): [number, number] | null {
  if (caret <= 0) return null;
  const segments = parseBodyTags(text, activeProject, snapshot);
  for (const segment of segments) {
    if (segment.kind !== "project" && segment.kind !== "step") continue;
    if (segment.end === caret) return [segment.start, segment.end];
  }
  return null;
}
