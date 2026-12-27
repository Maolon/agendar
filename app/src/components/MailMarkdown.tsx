import { createContext, Fragment, memo, useContext, useMemo, type ReactNode } from "react";
import type { ProjectState, Snapshot } from "../api/types";
import { tx } from "../i18n";
import { buildTagIndex, parseTagsWith, type TagIndex } from "../state/mentions";
import { DeepLinkPill, MarkdownView } from "./MarkdownView";

interface MailMarkdownProps {
  text: string;
  project: ProjectState;
  snapshot?: Snapshot | undefined;
  onOpenProject?: ((project: string) => void) | undefined;
  onOpenStep: (project: string, node: string) => void;
}

interface Ctx {
  index: TagIndex;
  onOpenProject?: ((project: string) => void) | undefined;
  onOpenStep: (project: string, node: string) => void;
}

export interface SharedTagIndex {
  state: Snapshot["state"];
  indexFor: (project: ProjectState) => TagIndex;
}

export const TagIndexContext = createContext<SharedTagIndex | null>(null);

export function TagIndexProvider({ snapshot, children }: { snapshot: Snapshot; children: ReactNode }) {
  const { state } = snapshot;
  const shared = useMemo<SharedTagIndex>(() => {
    const source = snapshot;
    const built = new Map<ProjectState, TagIndex>();
    return {
      state,
      indexFor(project) {
        let index = built.get(project);
        if (!index) {
          index = buildTagIndex(project, source);
          built.set(project, index);
        }
        return index;
      },
    };
  }, [state]);
  return <TagIndexContext.Provider value={shared}>{children}</TagIndexContext.Provider>;
}

export function useTagIndex(project: ProjectState, snapshot: Snapshot | undefined): TagIndex {
  const shared = useContext(TagIndexContext);
  return useMemo(
    () =>
      shared && snapshot && snapshot.state === shared.state
        ? shared.indexFor(project)
        : buildTagIndex(project, snapshot),
    [shared, project, snapshot],
  );
}

export function sameMailSnapshot(a: Snapshot | undefined, b: Snapshot | undefined): boolean {
  return a === b || (a !== undefined && b !== undefined && a.state === b.state && a.needs === b.needs);
}

export function sameMailProps<P extends { snapshot?: Snapshot | undefined }>(prev: P, next: P): boolean {
  const keys = new Set([...Object.keys(prev), ...Object.keys(next)]) as Set<keyof P>;
  for (const key of keys) {
    if (key === "snapshot") {
      if (!sameMailSnapshot(prev.snapshot, next.snapshot)) return false;
    } else if (!Object.is(prev[key], next[key])) {
      return false;
    }
  }
  return true;
}

export const MailMarkdown = memo(function MailMarkdown({
  text,
  project,
  snapshot,
  onOpenProject,
  onOpenStep,
}: MailMarkdownProps) {
  const index = useTagIndex(project, snapshot);
  const ctx: Ctx = { index, onOpenProject, onOpenStep };
  return (
    <MarkdownView
      text={text}
      className="sm-body"
      links={index}
      renderText={(run) => renderTags(run, ctx)}
    />
  );
}, sameMailProps);

function renderTags(text: string, ctx: Ctx): ReactNode[] {
  return parseTagsWith(text, ctx.index).map((segment, key) => {
    if (segment.kind === "text") return <Fragment key={key}>{segment.text}</Fragment>;
    if (segment.kind === "link") {
      return <DeepLinkPill key={key} target={segment.target} raw={segment.raw} label={segment.label} links={ctx.index} />;
    }
    if (segment.kind === "project") {
      return ctx.onOpenProject ? (
        <button
          key={key}
          type="button"
          className="mb-tag proj"
          aria-label={tx("mb.open_channel", { project: segment.label })}
          title={`#${segment.slug}`}
          onClick={() => ctx.onOpenProject?.(segment.slug)}
        >
          {`# ${segment.label}`}
        </button>
      ) : (
        <span key={key} className="mb-tag proj" title={`#${segment.slug}`}>
          {`# ${segment.label}`}
        </span>
      );
    }
    return (
      <button
        key={key}
        type="button"
        className="mb-tag step"
        aria-label={tx("mb.open_step", { step: segment.label })}
        title={segment.node}
        onClick={() => ctx.onOpenStep(segment.project, segment.node)}
      >
        {`@${segment.label}`}
      </button>
    );
  });
}
