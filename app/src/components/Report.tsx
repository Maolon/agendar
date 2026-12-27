import { Skeleton } from "./Skeleton";
import { tx, useI18n } from "../i18n";
import { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { OverlayPortal, PresenceSurface } from "../motion";
import { StoreContext, useClient } from "../api/store";
import type { BlobRef, ReportAnnotationsView, ReportAsset, TextQuoteAnchor } from "../api/types";
import { useBlob } from "../hooks/useBlob";
import {
  blockMetaMap,
  clearDrafts,
  createBlockAnchor,
  extractAnchorFromSelection,
  formatAnnotationsMarkdown,
  groupMarks,
  indexBlocks,
  loadDrafts,
  locateAnchors,
  MAX_ANNOTATIONS,
  saveDrafts,
  type AnnotationDraft,
  type BlockMeta,
  type LocatedMark,
  type ReportAnchor,
} from "../state/annotations";
import { isHtmlBlob } from "../state/delivery";
import { parseMarkdown } from "../state/markdown";
import { htmlToText } from "../state/reportText";
import { AnnotationRail, type RailEntry } from "./AnnotationRail";
import { Icon } from "./Icon";
import { CopyButton, MarkdownView, type LinkScope } from "./MarkdownView";
import { MediaViewer, useReturnFocus, type ViewerItem } from "./MediaViewer";
import { BlobImage } from "./OptionImages";
import { ReportFrame } from "./ReportFrame";
import { retriedRequests } from "../state/requests";
import { isVideoBlob, VideoPlayer } from "./VideoPlayer";

export function isMarkdownBlob(blob: BlobRef | undefined, mime?: string | undefined): boolean {
  const ext = blob?.ext.toLowerCase();
  return ext === "md" || ext === "markdown" || Boolean(mime?.toLowerCase().includes("markdown"));
}

const FULL_KEY = "agendar.reportFull";

function readFull(): boolean {
  try {
    return window.localStorage.getItem(FULL_KEY) === "1";
  } catch {
    return false;
  }
}

function writeFull(full: boolean): void {
  try {
    window.localStorage.setItem(FULL_KEY, full ? "1" : "0");
  } catch {
  }
}

function isTyping(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  if (target instanceof HTMLElement && target.isContentEditable) return true;
  return Boolean(target.closest("input, textarea, select, [contenteditable]:not([contenteditable='false'])"));
}

export interface ReportAnnotateTarget {
  threadId?: string | undefined;
  reportId?: string | undefined;
  session?: string | undefined;
}

interface ReportPanelProps {
  project: string;
  blob: BlobRef;
  title: string;
  onClose: () => void;
  annotate?: ReportAnnotateTarget | undefined;
  openRail?: boolean | undefined;
  assets?: ReportAsset[] | undefined;
}

function wireAnchor(doc: string, anchor: TextQuoteAnchor): ReportAnchor {
  return {
    doc,
    block: anchor.block,
    line: anchor.line,
    quote: anchor.quote,
    prefix: anchor.prefix ?? "",
    suffix: anchor.suffix ?? "",
    start: 0,
    end: 0,
    section: anchor.section ?? [],
  };
}

const MAX_SECTIONS = 6;
const MAX_SECTION = 80;

function toWire(anchor: ReportAnchor): TextQuoteAnchor {
  const section = anchor.section
    .map((heading) => [...heading.replace(/\s+/gu, " ").trim()].slice(0, MAX_SECTION).join("").trim())
    .filter(Boolean)
    .slice(-MAX_SECTIONS);
  return {
    block: anchor.block,
    line: anchor.line,
    quote: anchor.quote,
    prefix: anchor.prefix,
    suffix: anchor.suffix,
    section,
  };
}

let draftSeq = 0;
function draftId(): string {
  draftSeq += 1;
  return `${Date.now().toString(36)}-${draftSeq.toString(36)}`;
}

function selectionPoint(selection: Selection | null): { x: number; y: number } {
  try {
    const range = selection?.getRangeAt(0);
    const rects = range?.getClientRects?.();
    const last = rects && rects.length ? rects[rects.length - 1] : range?.getBoundingClientRect?.();
    if (!last) return { x: 0, y: 0 };
    const width = typeof window === "undefined" ? 1024 : window.innerWidth;
    return { x: Math.max(8, Math.min(last.right, width - 120)), y: last.bottom + 6 };
  } catch {
    return { x: 0, y: 0 };
  }
}

function startWindowDragging(): void {
  const internals = (
    window as unknown as { __TAURI_INTERNALS__?: { invoke?: (cmd: string) => Promise<unknown> } }
  ).__TAURI_INTERNALS__;
  void internals?.invoke?.("plugin:window|start_dragging");
}

export function ReportPanel({ project, blob, title, onClose, annotate, openRail, assets }: ReportPanelProps) {
  const client = useClient();
  const store = useContext(StoreContext);
  const { language } = useI18n();
  const view = useBlob(project, blob);
  const [viewingAsset, setViewingAsset] = useState<number | null>(null);
  const reportAssets = assets ?? [];
  const assetViewerItems: ViewerItem[] = useMemo(
    () =>
      reportAssets.map((asset) =>
        isVideoBlob(asset.blob)
          ? {
              kind: "video",
              blob: asset.blob,
              poster: asset.poster,
              title: asset.caption ?? asset.name,
              durationMs: asset.duration_ms,
            }
          : {
              kind: "image",
              blob: asset.blob,
              title: asset.caption ?? asset.name,
            },
      ),
    [reportAssets],
  );
  const openAsset = useCallback(
    (asset: ReportAsset) => {
      const idx = reportAssets.findIndex((item) => item.name === asset.name);
      if (idx >= 0) setViewingAsset(idx);
    },
    [reportAssets],
  );
  const html = isHtmlBlob(blob);
  const markdown = !html && isMarkdownBlob(blob, view.mime);
  const [source, setSource] = useState(false);
  const frameToken = html && view.phase === "ready" ? view.token : undefined;
  const showFrame = frameToken !== undefined && !source;
  const [opening, setOpening] = useState(false);
  const [openFailure, setOpenFailure] = useState<string | null>(null);
  const openExternal = async () => {
    setOpening(true);
    setOpenFailure(null);
    try {
      await client.openReport({ project, blob });
    } catch (cause) {
      setOpenFailure(cause instanceof Error && cause.message ? cause.message : tx("rep.failed"));
    } finally {
      setOpening(false);
    }
  };
  const [full, setFull] = useState(() => Boolean(openRail) || readFull());
  const [rail, setRail] = useState(Boolean(openRail));
  const toggleFull = () => {
    const next = !full;
    writeFull(next);
    setFull(next);
    if (!next) setRail(false);
  };
  const showRail = () => {
    setRail(true);
    setFull(true);
  };

  const sha = blob.sha256;
  const editable = Boolean(annotate) && markdown;
  const [persisted, setPersisted] = useState<ReportAnnotationsView | null>(null);
  const [reload, setReload] = useState(0);
  const [drafts, setDrafts] = useState<AnnotationDraft[]>(() => loadDrafts(project, sha));
  const [composing, setComposing] = useState<ReportAnchor | null>(null);
  const [floating, setFloating] = useState<{ anchor: ReportAnchor; x: number; y: number } | null>(null);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [flashId, setFlashId] = useState<string | null>(null);
  const [posting, setPosting] = useState(false);
  const [notice, setNotice] = useState<{ tone: "ok" | "error"; text: string } | null>(null);
  const requests = useRef(retriedRequests());
  const mainRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    setDrafts(loadDrafts(project, sha));
  }, [project, sha]);

  useEffect(() => {
    if (!markdown) return;
    let cancelled = false;
    client
      .reportAnnotations(project, sha)
      .then((data) => {
        if (!cancelled) setPersisted(data);
      })
      .catch(() => {
        if (!cancelled) setPersisted(null);
      });
    return () => {
      cancelled = true;
    };
  }, [client, project, sha, markdown, reload]);

  useEffect(() => {
    if (!flashId) return;
    const timer = window.setTimeout(() => setFlashId(null), 900);
    return () => window.clearTimeout(timer);
  }, [flashId]);

  const updateDrafts = (next: AnnotationDraft[]) => {
    setDrafts(next);
    saveDrafts(project, sha, next);
  };

  const metas = useMemo(
    () => (markdown && view.text !== undefined ? indexBlocks(parseMarkdown(view.text)) : []),
    [markdown, view.text],
  );
  const metaMap = useMemo(() => blockMetaMap(metas), [metas]);

  const entries = useMemo((): RailEntry[] => {
    const batches = persisted?.batches ?? [];
    const sources: Omit<RailEntry, "unlocated">[] = [];
    batches.forEach((batch, index) => {
      for (const item of batch.items) {
        sources.push({
          id: `p:${batch.message_id}:${item.n}`,
          label: batches.length > 1 ? `${index + 1}.${item.n}` : String(item.n),
          anchor: wireAnchor(sha, item.anchor),
          text: item.text,
          status: item.status,
          item,
          batch,
        });
      }
    });
    (editable ? drafts : []).forEach((draft, index) => {
      sources.push({
        id: `d:${draft.id}`,
        label: `D${index + 1}`,
        anchor: draft.anchor,
        text: draft.text,
        status: "open",
        draft,
      });
    });
    const located = locateAnchors(
      metas,
      sources.map((entry) => entry.anchor),
    );
    const order = new Map(metas.map((meta, index) => [meta.path, index]));
    return sources
      .map((entry, index) => {
        const at = located[index]!;
        return {
          entry: { ...entry, unlocated: Boolean(at.unlocated) },
          at,
          rank: at.unlocated ? Number.MAX_SAFE_INTEGER : (order.get(at.block) ?? Number.MAX_SAFE_INTEGER),
        };
      })
      .sort((a, b) => a.rank - b.rank || a.at.start - b.at.start)
      .map(({ entry }) => entry);
  }, [persisted, drafts, metas, sha, editable]);

  const marksByBlock = useMemo(() => {
    if (!entries.length) return undefined;
    const located = locateAnchors(
      metas,
      entries.map((entry) => entry.anchor),
    );
    const marks: { block: string; mark: LocatedMark }[] = [];
    entries.forEach((entry, index) => {
      const at = located[index]!;
      if (at.unlocated) return;
      marks.push({
        block: at.block,
        mark: {
          id: entry.id,
          label: entry.label,
          start: at.start,
          end: at.end,
          status: entry.status,
          ...(entry.draft ? { draft: true } : {}),
          ...(entry.id === activeId ? { active: true } : {}),
          ...(entry.id === flashId ? { flash: true } : {}),
        },
      });
    });
    return groupMarks(marks);
  }, [entries, metas, activeId, flashId]);

  const openCount =
    (editable ? drafts.length : 0) +
    (persisted?.batches ?? []).reduce((sum, batch) => sum + batch.items.filter((item) => item.status === "open").length, 0);
  const hasSent = Boolean(persisted?.batches.length);
  const railButton = markdown && view.text !== undefined && (editable || hasSent);

  const startComposer = (anchor: ReportAnchor) => {
    if (!editable) return;
    setFloating(null);
    if (drafts.length >= MAX_ANNOTATIONS) {
      showRail();
      setNotice({ tone: "error", text: tx("an.limit", { n: MAX_ANNOTATIONS }) });
      return;
    }
    setNotice(null);
    setComposing(anchor);
    showRail();
  };

  const selectionAnchor = useCallback((): ReportAnchor | null => {
    const root = mainRef.current?.querySelector(".report-md");
    if (!root) return null;
    return extractAnchorFromSelection(root, window.getSelection(), sha, metaMap);
  }, [sha, metaMap]);

  const onSelectionEnd = () => {
    if (!editable || source) return;
    const anchor = selectionAnchor();
    if (!anchor) {
      setFloating(null);
      return;
    }
    setFloating({ anchor, ...selectionPoint(window.getSelection()) });
  };

  useEffect(() => {
    if (!floating) return;
    const onChange = () => {
      if (window.getSelection()?.isCollapsed !== false) setFloating(null);
    };
    document.addEventListener("selectionchange", onChange);
    return () => document.removeEventListener("selectionchange", onChange);
  }, [floating]);

  const onBlockAnnotate = (meta: BlockMeta) =>
    startComposer(createBlockAnchor(sha, meta.path, meta.text, meta.line, meta.section));

  const saveNew = (text: string) => {
    if (!composing) return;
    const draft: AnnotationDraft = { id: draftId(), anchor: composing, text, createdAt: Date.now() };
    updateDrafts([...drafts, draft]);
    setComposing(null);
    setActiveId(`d:${draft.id}`);
  };

  const selectEntry = (id: string, fromReport: boolean) => {
    setActiveId(id);
    if (fromReport) {
      showRail();
      return;
    }
    setFlashId(id);
    const mark = mainRef.current?.querySelector(`[data-mark-id="${id}"]`);
    mark?.scrollIntoView?.({ behavior: "smooth", block: "center" });
  };

  const send = async () => {
    if (!annotate || !drafts.length || posting) return;
    setPosting(true);
    setNotice(null);
    const sent = drafts;
    const bodies = formatAnnotationsMarkdown(title, sha, sent, language);
    const threadId = annotate.threadId;
    try {
      const result = await requests.current({
          project,
          ...(threadId
            ? { thread_id: threadId }
            : {
                subject: tx("an.subject", { title }),
                ...(annotate.reportId ? { report_ids: [annotate.reportId] } : {}),
                ...(annotate.session ? { target_session: annotate.session } : {}),
              }),
          body: bodies[0] ?? "",
          annotations: {
            doc: blob,
            ...(annotate.reportId ? { report_id: annotate.reportId } : {}),
            items: sent.map((draft) => ({ anchor: toWire(draft.anchor), text: draft.text })),
          },
        }, (request) => client.mailPost(request));
      clearDrafts(project, sha);
      setDrafts([]);
      setActiveId(null);
      for (const body of bodies.slice(1)) {
        try {
          await client.mailPost({ project, thread_id: result.thread_id, body });
        } catch {
        }
      }
      setNotice({ tone: "ok", text: tx("an.sent_notice") });
      setReload((n) => n + 1);
      void store?.refresh();
    } catch (cause) {
      setNotice({
        tone: "error",
        text: cause instanceof Error && cause.message ? cause.message : tx("an.send_failed"),
      });
    } finally {
      setPosting(false);
    }
  };
  const links = useMemo((): LinkScope => {
    const snapshot = store?.getState().snapshot ?? undefined;
    return { snapshot, active: snapshot?.state.projects[project] };
  }, [store, project]);
  const prose = useMemo(
    () => (html && view.text !== undefined ? htmlToText(view.text) : undefined),
    [html, view.text],
  );
  const closeRef = useRef<HTMLButtonElement | null>(null);
  useReturnFocus();

  useEffect(() => {
    closeRef.current?.focus();
  }, []);

  return (
    <OverlayPortal>
    <div
      className="report-backdrop"
      data-full={full ? "" : undefined}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.stopPropagation();
          event.preventDefault();
          if (composing) {
            setComposing(null);
            return;
          }
          onClose();
          return;
        }
        if (
          editable &&
          !source &&
          (event.metaKey || event.ctrlKey) &&
          event.altKey &&
          (event.code === "KeyM" || event.key.toLowerCase() === "m")
        ) {
          const anchor = selectionAnchor();
          if (anchor) {
            event.stopPropagation();
            event.preventDefault();
            startComposer(anchor);
          }
          return;
        }
        if (
          (event.key === "f" || event.key === "F") &&
          !event.metaKey &&
          !event.ctrlKey &&
          !event.altKey &&
          !event.nativeEvent.isComposing &&
          !isTyping(event.target)
        ) {
          event.stopPropagation();
          event.preventDefault();
          toggleFull();
          return;
        }
        if (event.key === "ArrowDown" || event.key === "ArrowUp" || event.key === " ") {
          event.stopPropagation();
          return;
        }
        if (event.key !== "Tab") return;
        const panel = event.currentTarget.querySelector<HTMLElement>(".report");
        if (!panel) return;
        const stops = [
          ...panel.querySelectorAll<HTMLElement>("button:not(:disabled), input:not(:disabled), a[href], [tabindex='0']"),
        ];
        if (!stops.length) return;
        const first = stops[0];
        const last = stops[stops.length - 1];
        if (!first || !last) return;
        if (event.shiftKey && document.activeElement === first) {
          event.preventDefault();
          last.focus();
        } else if (!event.shiftKey && document.activeElement === last) {
          event.preventDefault();
          first.focus();
        }
      }}
    >
      <div className="overlay-drag" data-tauri-drag-region="deep" aria-hidden="true" />
      <section
        className="report"
        role="dialog"
        aria-modal="true"
        aria-label={tx("rp.label", { x: title })}
        tabIndex={-1}
        data-full={full ? "" : undefined}
        data-rail={full && rail ? "" : undefined}
      >
        <div
          className="report-h"
          onMouseDown={(event) => {
            if (event.button !== 0 || event.detail !== 1) return;
            if ((event.target as Element).closest("button, a, input, .rp-seg")) return;
            event.preventDefault();
            startWindowDragging();
          }}
          onDoubleClick={(event) => {
            if ((event.target as Element).closest("button, a, input, .rp-seg")) return;
            toggleFull();
          }}
        >
          <h3>{title}</h3>
          {markdown && view.text !== undefined ? (
            <>
              <span className="rp-seg" role="group" aria-label={tx("rp.view")}>
                <button type="button" aria-pressed={!source} onClick={() => setSource(false)}>
                  {tx("rp.preview")}
                </button>
                <button type="button" aria-pressed={source} onClick={() => setSource(true)}>
                  {tx("rp.source_view")}
                </button>
              </span>
              <CopyButton text={view.text} label={tx("rp.copy_label")} className="rp-copy" />
            </>
          ) : null}
          {frameToken !== undefined && view.text !== undefined ? (
            <span className="rp-seg" role="group" aria-label={tx("rp.view")}>
              <button type="button" aria-pressed={!source} onClick={() => setSource(false)}>
                {tx("rp.preview")}
              </button>
              <button type="button" aria-pressed={source} onClick={() => setSource(true)}>
                {tx("rp.text_view")}
              </button>
            </span>
          ) : null}
          {html ? (
            <button
              type="button"
              className="btn rp-open"
              disabled={opening}
              onClick={() => void openExternal()}
            >
              {tx("rep.open")}
              <Icon name="arrow-up-right" size={14} />
            </button>
          ) : null}
          <button
            type="button"
            className="btn rp-full"
            onClick={toggleFull}
            aria-label={tx(full ? "rp.exit_full" : "rp.full")}
            title={tx(full ? "rp.exit_full_title" : "rp.full_title")}
          >
            <Icon name={full ? "minimize-2" : "maximize-2"} size={15} />
          </button>
          {railButton ? (
            <button
              type="button"
              className="btn rp-annot"
              aria-pressed={full && rail}
              aria-label={openCount ? tx("an.toggle_n", { n: openCount }) : tx("an.toggle")}
              title={tx("an.toggle_title")}
              onClick={() => (full && rail ? setRail(false) : showRail())}
            >
              <Icon name="message-square" size={14} />
              {tx("an.toggle")}
              {openCount ? <span className="rp-annot-n">{openCount}</span> : null}
            </button>
          ) : null}
          <button
            type="button"
            className="btn"
            ref={closeRef}
            onClick={onClose}
            aria-label={tx("rp.close_label")}
          >
            <Icon name="x" />
            {tx("rp.close")}
          </button>
        </div>
        <p className="ghint">
          {html ? tx(showFrame ? "rp.html_sandbox" : "rp.html") : markdown ? tx("rp.md") : tx("rp.source")}
          {openFailure ? (
            <span className="c-red" role="alert">
              {" "}
              {openFailure}
            </span>
          ) : null}
        </p>
        <div
          className={showFrame ? "report-main report-main-frame" : "report-main"}
          ref={mainRef}
          onMouseUp={onSelectionEnd}
          onKeyUp={(event) => {
            if (event.shiftKey || event.key === "Shift") onSelectionEnd();
          }}
          onScroll={() => setFloating(null)}
        >
          {view.phase === "loading" ? (
            <Skeleton shape="text" label={tx("rp.reading")} />
          ) : view.phase === "error" ? (
            <p className="alert" role="alert">
              <Icon name="alert-triangle" />
              <span className="body">
                <span>{view.message ?? tx("rp.failed")}</span>
                <span className="hint">{tx("rp.failed_hint")}</span>
              </span>
            </p>
          ) : frameToken !== undefined ? (
            <>
              <ReportFrame token={frameToken} title={title} hidden={source} />
              {source ? <div className="report-body report-prose">{prose ?? ""}</div> : null}
            </>
          ) : view.text === undefined ? (
            <p className="muted-note">{tx("rp.no_text")}</p>
          ) : markdown && !source ? (
            <MarkdownView
              text={view.text}
              className="report-body report-md"
              links={links}
              headingOffset={3}
              annotatable={editable}
              onBlockAnnotate={editable ? onBlockAnnotate : undefined}
              marksByBlock={marksByBlock}
              onSelectMark={(id) => selectEntry(id, true)}
              reportAssets={
                reportAssets.length ? { project, assets: reportAssets, onOpenAsset: openAsset } : undefined
              }
            />
          ) : prose !== undefined ? (
            <div className="report-body report-prose">{prose}</div>
          ) : (
            <pre className="report-body">{view.text}</pre>
          )}
          {reportAssets.length > 0 ? (
            <section className="ag-report-assets" aria-label="Attached media">
              <div className="ag-report-assets-head">
                <Icon name="paperclip" size={13} />
                <span>Attached media ({reportAssets.length})</span>
              </div>
              <div className="ag-report-assets-grid">
                {reportAssets.map((asset, index) => (
                  <div key={asset.name} className="ag-report-asset-item">
                    {isVideoBlob(asset.blob) ? (
                      <VideoPlayer
                        project={project}
                        blob={asset.blob}
                        poster={asset.poster}
                        caption={asset.caption ?? asset.name}
                        durationMs={asset.duration_ms}
                        onExpand={() => setViewingAsset(index)}
                      />
                    ) : (
                      <button
                        type="button"
                        className="ag-report-asset-img"
                        onClick={() => setViewingAsset(index)}
                        title={asset.caption ?? asset.name}
                      >
                        <BlobImage project={project} blob={asset.blob} alt={asset.caption ?? asset.name} lazy />
                        <span className="ag-report-asset-name">{asset.caption ?? asset.name}</span>
                      </button>
                    )}
                  </div>
                ))}
              </div>
            </section>
          ) : null}
          {full && rail && markdown && view.text !== undefined ? (
            <AnnotationRail
              entries={entries}
              editable={editable}
              activeId={activeId}
              composing={composing}
              posting={posting}
              notice={notice}
              onSelect={(id) => selectEntry(id, false)}
              onSaveNew={saveNew}
              onCancelNew={() => setComposing(null)}
              onEdit={(id, text) =>
                updateDrafts(drafts.map((draft) => (`d:${draft.id}` === id ? { ...draft, text } : draft)))
              }
              onDelete={(id) => {
                updateDrafts(drafts.filter((draft) => `d:${draft.id}` !== id));
                if (activeId === id) setActiveId(null);
              }}
              onSend={() => void send()}
            />
          ) : null}
        </div>
        {floating && !composing ? (
          <button
            type="button"
            className="btn an-float"
            style={{ left: floating.x, top: floating.y }}
            title={tx("an.float_title")}
            onMouseDown={(event) => event.preventDefault()}
            onClick={() => startComposer(floating.anchor)}
          >
            <Icon name="message-square" size={13} />
            {tx("an.float")}
          </button>
        ) : null}
      </section>
      <PresenceSurface open={viewingAsset !== null && assetViewerItems.length > 0} preset="modal" panelSelector=".mv-body" portal>
        {viewingAsset !== null && assetViewerItems.length > 0 ? (
          <MediaViewer
            project={project}
            items={assetViewerItems}
            start={viewingAsset}
            onClose={() => setViewingAsset(null)}
          />
        ) : null}
      </PresenceSurface>
    </div>
    </OverlayPortal>
  );
}
