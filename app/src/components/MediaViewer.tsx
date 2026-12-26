import { Skeleton } from "./Skeleton";
import { tx } from "../i18n";
import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type MutableRefObject,
  type ReactNode,
  type RefObject,
} from "react";
import { OverlayPortal } from "../motion";
import type { BlobRef, Demo } from "../api/types";
import { useBlob, useMediaBlob } from "../hooks/useBlob";
import { useSwipeNav, useWheelSwipe } from "../hooks/useWheelSwipe";
import { MAX_COMMENTS } from "../state/comments";
import { isHtmlBlob, mediaUrl } from "../state/delivery";
import { htmlToText } from "../state/reportText";
import type { SwipeNav } from "../state/swipeNav";
import { DiffDemoView } from "./DiffDemo";
import { Icon } from "./Icon";
import { ImageViewport, useViewport, ZoomPercent, type Tool, type Viewport, type ImageFrame } from "./ImageViewport";
import { CopyButton, MarkdownView } from "./MarkdownView";
import { MarkLayer, pinAt, WHOLE_IMAGE, type ImageMarks, type Region } from "./MarkStage";
import { isMarkdownBlob } from "./Report";
import { ReportFrame } from "./ReportFrame";
import { VideoPlayer } from "./VideoPlayer";
import { CommentRail, ViewerToolbar } from "./ViewerTools";

export type ViewerItem =
  | { kind: "image"; blob: BlobRef | undefined; title: string; marks?: ImageMarks }
  | { kind: "video"; blob: BlobRef | undefined; poster?: BlobRef | undefined; title: string; durationMs?: number | undefined }
  | { kind: "text"; blob: BlobRef | undefined; title: string }
  | { kind: "diff"; demo: Demo; title: string };

interface MediaViewerProps {
  project: string;
  items: ViewerItem[];
  start?: number;
  initialMark?: Region;
  initialPin?: number;
  returnFocus?: RefObject<HTMLElement | null>;
  onClose: () => void;
}

const SCROLL_KEYS = new Set(["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End"]);

export function useReturnFocus(target?: RefObject<HTMLElement | null>): void {
  const [opener] = useState(() => (document.activeElement instanceof HTMLElement ? document.activeElement : null));
  useEffect(() => {
    return () => {
      const back = target?.current ?? opener;
      if (back?.isConnected) back.focus();
    };
  }, [opener, target]);
}

interface Added {
  region: Region;
  text?: string;
}

const sameRegion = (a: Region, b: Region) => a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h;

const ARROW_PX = 60;

export function MediaViewer({
  project,
  items,
  start = 0,
  initialMark,
  initialPin,
  returnFocus,
  onClose,
}: MediaViewerProps) {
  const count = items.length;
  const [at, setAt] = useState(() => Math.min(Math.max(start, 0), Math.max(count - 1, 0)));
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const dialogRef = useRef<HTMLElement | null>(null);
  const [dir, setDir] = useState<"next" | "prev" | null>(null);
  const textRef = useRef<HTMLElement | null>(null);
  const [draft, setDraft] = useState<Region | null>(initialMark ?? null);
  const [selected, setSelected] = useState<number | null>(initialPin ?? null);
  const [editing, setEditing] = useState(false);
  const [hot, setHot] = useState<number | null>(null);
  const [railChoice, setRailChoice] = useState<boolean | null>(null);
  const [chosen, setChosen] = useState<Tool | null>(null);
  const [space, setSpace] = useState(false);
  const [history, setHistory] = useState<{ added: Added[]; undone: Added[] }>({ added: [], undone: [] });
  const swallowClick = useRef(false);
  const viewport = useViewport();
  const [frame, setFrame] = useState(0);
  const [previous, setPrevious] = useState<ImageFrame | null>(null);
  const swipeNav = useSwipeNav();
  useReturnFocus(returnFocus);

  const current = items[at];
  const image = current?.kind === "image";
  const marks = current?.kind === "image" ? current.marks : undefined;
  const editable = Boolean(marks?.editable);
  const canMark = Boolean(marks?.enabled);
  const openDraft = canMark ? draft : null;
  const base = chosen ?? (canMark ? "mark" : "hand");
  const tool: Tool = !space && base === "mark" && canMark ? "mark" : "hand";
  const pick = selected !== null && marks?.pins.some((pin) => pin.n === selected) ? selected : null;
  const stageOrClose = useRef(() => viewport.stage() ?? closeRef.current);
  stageOrClose.current = () => viewport.stage() ?? closeRef.current;

  useEffect(() => {
    if (!initialMark) stageOrClose.current()?.focus();
  }, [initialMark]);

  useEffect(() => {
    const active = document.activeElement;
    if (!active || active === document.body) stageOrClose.current()?.focus();
  }, [at]);

  const measured = viewport.view !== null;
  const zoomed = useRef(false);
  useEffect(() => {
    if (!measured || zoomed.current || initialPin === undefined) return;
    zoomed.current = true;
    const anchor = marks?.pins.find((pin) => pin.n === initialPin)?.comment.anchor;
    if (anchor?.kind === "region") viewport.focus(anchor);
  }, [measured]);

  useWheelSwipe(dialogRef, swipeNav, {
    enabled: count > 1 && current !== undefined && current.kind !== "image",
    canStep: (step) => at + step >= 0 && at + step < count,
    onStep: (step) => stepTo(at + step),
    accepts: (event) => {
      const target = event.target instanceof Element ? event.target : null;
      const reader = target?.closest<HTMLElement>(".mv-reader");
      if (!target || !reader) return false;
      return swipeNav.locked(event.timeStamp) || readerAtEdge(target, reader, event.deltaX);
    },
  });

  useEffect(() => {
    const release = () => setSpace(false);
    window.addEventListener("blur", release);
    return () => window.removeEventListener("blur", release);
  }, []);

  if (!current) return null;

  const focusStage = () => stageOrClose.current()?.focus();

  function stepTo(next: number, way: "next" | "prev" = next > at ? "next" : "prev"): void {
    if (next === at || next < 0 || next >= count) return;
    if (image && items[next]?.kind === "image") {
      const pictures = viewport.stage()?.querySelectorAll<HTMLImageElement>('.mv-image[data-ready="true"]');
      const visible = pictures && [...pictures].sort((a, b) =>
        Number(getComputedStyle(b).opacity) - Number(getComputedStyle(a).opacity))[0];
      if (visible && !visible.hasAttribute("aria-hidden")) {
        setPrevious({ id: frame, src: visible.getAttribute("src") ?? visible.src, percent: viewport.livePercent() });
      }
    } else {
      setPrevious(null);
    }
    setFrame((value) => value + 1);
    viewport.reset();
    setDraft(null);
    setSelected(null);
    setEditing(false);
    setHistory({ added: [], undone: [] });
    setDir(way);
    setAt(next);
  }

  const go = (step: number) => stepTo((at + step + count) % count, step > 0 ? "next" : "prev");

  function closeDraft(): void {
    setDraft(null);
    focusStage();
  }

  function dismiss(): void {
    if (openDraft) closeDraft();
    else if (editing) {
      setEditing(false);
      focusStage();
    } else if (pick !== null) setSelected(null);
    else onClose();
  }

  function select(n: number | null): void {
    setSelected(n);
    setEditing(false);
  }

  function saveDraft(text: string): void {
    if (!marks || !openDraft) return;
    marks.onAdd(openDraft, text);
    const region = openDraft;
    setHistory((value) => ({ added: [...value.added, { region }], undone: [] }));
    closeDraft();
  }

  function remove(n: number): void {
    if (!marks || !editable) return;
    marks.onRemove(n);
    select(null);
    setHot(null);
    focusStage();
  }

  function undo(): void {
    if (!marks || !editable) return;
    const added = [...history.added];
    while (added.length) {
      const entry = added.pop()!;
      const pin = [...marks.pins]
        .reverse()
        .find(({ comment: { anchor } }) => anchor.kind === "region" && sameRegion(anchor, entry.region));
      if (!pin) continue;
      marks.onRemove(pin.n);
      select(null);
      setHistory({ added, undone: [...history.undone, { region: entry.region, text: pin.comment.text }] });
      return;
    }
    setHistory({ added: [], undone: history.undone });
  }

  function redo(): void {
    const entry = history.undone[history.undone.length - 1];
    if (!marks || !canMark || !entry?.text) return;
    marks.onAdd(entry.region, entry.text);
    setHistory({ added: [...history.added, { region: entry.region }], undone: history.undone.slice(0, -1) });
  }

  function onTap(point: { x: number; y: number }): void {
    if (openDraft) setDraft(null);
    select(marks ? pinAt(marks.pins, point.x * 1000, point.y * 1000) : null);
  }

  function onPick(n: number): void {
    const anchor = marks?.pins.find((pin) => pin.n === n)?.comment.anchor;
    setDraft(null);
    select(n);
    if (anchor?.kind === "region") viewport.reveal(anchor);
    focusStage();
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
    const key = event.key;
    if (key === "Tab") {
      trapTab(event);
      return;
    }
    event.stopPropagation();
    if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement) return;
    if (key === "Escape") {
      event.preventDefault();
      dismiss();
      return;
    }
    if (image && imageKey(event)) {
      event.preventDefault();
      return;
    }
    if ((key === "ArrowLeft" || key === "ArrowRight") && count > 1) {
      event.preventDefault();
      go(key === "ArrowRight" ? 1 : -1);
      return;
    }
    if (!image && SCROLL_KEYS.has(key) && event.target instanceof HTMLButtonElement) {
      event.preventDefault();
      const scroller = textRef.current ?? event.currentTarget.querySelector<HTMLElement>(".mv-diff");
      scroller?.focus();
    }
  }

  function imageKey(event: KeyboardEvent<HTMLDivElement>): boolean {
    const key = event.key;
    const lower = key.toLowerCase();
    if (event.altKey) return false;
    if (event.metaKey || event.ctrlKey) {
      if (key === "=" || key === "+") viewport.zoomIn();
      else if (key === "-" || key === "_") viewport.zoomOut();
      else if (key === "0") viewport.fit();
      else if (key === "1") viewport.actual();
      else if (lower === "z" && marks && editable) (event.shiftKey ? redo : undo)();
      else return false;
      return true;
    }
    if (key === " ") {
      if (event.target instanceof HTMLButtonElement) return false;
      setSpace(true);
      return true;
    }
    if (lower === "m" && marks && editable) {
      if (canMark) setChosen("mark");
      return true;
    }
    if (lower === "h") {
      setChosen("hand");
      return true;
    }
    if ((key === "Backspace" || key === "Delete") && pick !== null && editable) {
      remove(pick);
      return true;
    }
    const pan: Record<string, [number, number]> = {
      ArrowUp: [0, ARROW_PX],
      ArrowDown: [0, -ARROW_PX],
      ...(count > 1 ? {} : { ArrowLeft: [ARROW_PX, 0], ArrowRight: [-ARROW_PX, 0] }),
    };
    const step = pan[key];
    if (!step || event.target instanceof HTMLButtonElement) return false;
    viewport.panBy(step[0], step[1]);
    return true;
  }

  function onClick(event: MouseEvent<HTMLDivElement>): void {
    if (swallowClick.current) {
      swallowClick.current = false;
      return;
    }
    if (event.target instanceof HTMLElement && event.target.dataset.dismiss !== undefined) dismiss();
  }

  const layer = marks ? (
    <MarkLayer
      marks={marks}
      draft={openDraft}
      selected={pick}
      editing={editing}
      hot={hot}
      onSelect={(n) => {
        setDraft(null);
        select(pick === n ? null : n);
      }}
      onSaveDraft={saveDraft}
      onCancelDraft={closeDraft}
      onEdit={() => setEditing(true)}
      onEditDone={(text) => {
        if (text !== null && pick !== null) marks.onEdit(pick, text);
        setEditing(false);
        focusStage();
      }}
      onDelete={remove}
    />
  ) : null;

  const viewer = (
    <div
      className="mv-backdrop"
      data-dismiss=""
      onKeyDown={onKeyDown}
      onKeyUp={(event) => {
        if (event.key === " ") setSpace(false);
      }}
      onClick={onClick}
    >
      <section
        className={image ? "mv has-tools" : "mv"}
        ref={dialogRef}
        data-dir={dir ?? undefined}
        role="dialog"
        aria-modal="true"
        aria-label={current.title}
        data-dismiss=""
      >
        <header className="mv-h" data-tauri-drag-region="deep">
          <h3>{current.title}</h3>
          {count > 1 ? (
            <span className="mv-count">
              {at + 1} / {count}
            </span>
          ) : null}
          <button
            type="button"
            className="mv-btn"
            ref={closeRef}
            onClick={dismiss}
            aria-label={tx("mv.close")}
            title={tx("mv.close")}
          >
            <Icon name="x" />
          </button>
        </header>
        {current.kind === "image" ? (
          <div className="mv-body">
            <ViewerToolbar
              tool={tool}
              onTool={setChosen}
              mark={marks && editable ? { disabled: !canMark, reason: tx("vt.full", { n: MAX_COMMENTS }) } : null}
              percent={viewport.percent}
              zoomLabel={<ZoomPercent viewport={viewport} fallback={previous?.percent ?? null} />}
              fitted={viewport.fitted}
              onZoomIn={viewport.zoomIn}
              onZoomOut={viewport.zoomOut}
              onActual={viewport.actual}
              onFit={viewport.fit}
              history={
                marks && editable
                  ? {
                      canUndo: history.added.length > 0,
                      canRedo: canMark && history.undone.length > 0,
                      onUndo: undo,
                      onRedo: redo,
                    }
                  : null
              }
              whole={
                marks && editable
                  ? {
                      disabled: !canMark,
                      onClick: () => {
                        select(null);
                        setDraft(WHOLE_IMAGE);
                      },
                    }
                  : null
              }
            />
            <ImageStage
              frame={frame}
              previous={previous}
              clearPrevious={setPrevious}
              project={project}
              item={current}
              viewport={viewport}
              tool={tool}
              onDraw={
                canMark
                  ? (region) => {
                      select(null);
                      setDraft(region);
                    }
                  : undefined
              }
              onTap={onTap}
              swallowClick={swallowClick}
              layer={layer}
              onSwipe={count > 1 && openDraft === null && !editing ? (step) => stepTo(at + step) : undefined}
              swipeNav={swipeNav}
            />
            {marks ? (
              <CommentRail
                pins={marks.pins}
                editable={editable}
                open={railChoice ?? marks.pins.length > 0}
                selected={pick}
                onToggle={() => setRailChoice((value) => !(value ?? marks.pins.length > 0))}
                onHot={setHot}
                onPick={onPick}
                onRemove={remove}
              />
            ) : null}
          </div>
        ) : current.kind === "video" ? (
          <div className="mv-video-stage" key={at} data-dismiss="">
            {current.blob ? (
              <VideoPlayer
                project={project}
                blob={current.blob}
                poster={current.poster}
                durationMs={current.durationMs}
                lazy={false}
                compact={false}
                autoPlay
              />
            ) : (
              <div className="muted-note">{tx("ev.shot_unreadable")}</div>
            )}
          </div>
        ) : current.kind === "diff" ? (
          <DiffStage key={at} project={project} demo={current.demo} />
        ) : (
          <TextStage key={at} project={project} item={current} textRef={textRef} />
        )}
        {count > 1 ? (
          <>
            <button type="button" className="mv-nav prev" onClick={() => go(-1)} aria-label={tx("mv.prev")}>
              <Icon name="chevron-left" size={22} />
            </button>
            <button type="button" className="mv-nav next" onClick={() => go(1)} aria-label={tx("mv.next")}>
              <Icon name="chevron-right" size={22} />
            </button>
          </>
        ) : null}
      </section>
    </div>
  );
  return <OverlayPortal>{viewer}</OverlayPortal>;
}

const READER_SCROLLERS = ".mv-text, .mv-diff, .diff-lines, .mv-md-sheet, .md-table-wrap, .md-pre, .md-mermaid-stage";

function readerAtEdge(target: Element, reader: HTMLElement, deltaX: number): boolean {
  if (!deltaX) return true;
  for (let node: Element | null = target; node && node !== reader; node = node.parentElement) {
    if (!(node instanceof HTMLElement) || !node.matches(READER_SCROLLERS)) continue;
    if (node.scrollWidth <= node.clientWidth + 2) continue;
    return deltaX > 0 ? node.scrollLeft + node.clientWidth >= node.scrollWidth - 2 : node.scrollLeft <= 2;
  }
  return true;
}

function trapTab(event: KeyboardEvent<HTMLDivElement>): void {
  event.stopPropagation();
  const stops = [
    ...event.currentTarget.querySelectorAll<HTMLElement>(
      "button:not([tabindex='-1']):not(:disabled), input, a[href], [tabindex='0']",
    ),
  ];
  const first = stops[0];
  const last = stops[stops.length - 1];
  if (!first || !last) return;
  const active = document.activeElement;
  if (event.shiftKey && (active === first || !stops.includes(active as HTMLElement))) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && (active === last || !stops.includes(active as HTMLElement))) {
    event.preventDefault();
    first.focus();
  }
}

function ImageStage({
  frame,
  previous,
  clearPrevious,
  project,
  item,
  viewport,
  tool,
  onDraw,
  onTap,
  swallowClick,
  layer,
  onSwipe,
  swipeNav,
}: {
  project: string;
  item: Extract<ViewerItem, { kind: "image" }>;
  frame: number;
  previous: ImageFrame | null;
  clearPrevious: (value: null) => void;
  viewport: Viewport;
  tool: Tool;
  onDraw?: (region: Region) => void;
  onTap: (point: { x: number; y: number }) => void;
  swallowClick: MutableRefObject<boolean>;
  layer: ReactNode;
  onSwipe?: ((step: 1 | -1) => void) | undefined;
  swipeNav: SwipeNav;
}) {
  const { view, broken, onLoad, onError } = useMediaBlob(project, item.blob);
  const note =
    broken ? (
      <p className="mv-note" role="alert">
        {tx("mv.failed")}
      </p>
    ) : view.phase === "loading" ? (
      <Skeleton shape="text" label={tx("mv.reading")} />
    ) : view.phase === "error" || !view.token ? (
      <p className="mv-note" role="alert">
        {view.message ?? tx("mv.failed")}
      </p>
    ) : null;
  return (
    <ImageViewport
      frame={frame}
      previous={previous}
      clearPrevious={clearPrevious}
      failed={broken || view.phase === "error" || (view.phase === "ready" && !view.token)}
      src={view.token ? mediaUrl(view.token) : ""}
      title={item.title}
      note={note}
      viewport={viewport}
      tool={tool}
      onDraw={onDraw}
      onTap={onTap}
      onLoad={onLoad}
      onError={onError}
      swallowClick={swallowClick}
      onSwipe={onSwipe}
      swipeNav={swipeNav}
    >
      {layer}
    </ImageViewport>
  );
}

function TextStage({
  project,
  item,
  textRef,
}: {
  project: string;
  item: Extract<ViewerItem, { kind: "text" }>;
  textRef: RefObject<HTMLElement | null>;
}) {
  const view = useBlob(project, item.blob);
  const [source, setSource] = useState(false);
  const html = isHtmlBlob(item.blob);
  const markdown = !html && isMarkdownBlob(item.blob, view.mime);
  const frameToken = html && view.phase === "ready" ? view.token : undefined;
  const prose = html && view.text !== undefined ? htmlToText(view.text) : undefined;
  const scroller = (node: HTMLElement | null) => {
    textRef.current = node;
  };
  return (
    <div className="mv-stage mv-reader" data-dismiss="">
      {view.phase === "loading" ? (
        <Skeleton shape="text" label={tx("mv.reading")} />
      ) : view.phase === "error" ? (
        <p className="mv-note" role="alert">
          {view.message ?? tx("mv.failed")}
        </p>
      ) : view.text === undefined && !frameToken ? (
        <p className="mv-note">{tx("mv.no_text")}</p>
      ) : html ? (
        <div className="mv-md-sheet mv-html-sheet" ref={scroller} role="region" tabIndex={0} aria-label={item.title}>
          <div className="mv-md-bar">
            <span className="rp-seg" role="group" aria-label={tx("rp.view")}>
              <button type="button" aria-pressed={!source} onClick={() => setSource(false)}>
                {tx("rp.preview")}
              </button>
              <button type="button" aria-pressed={source} onClick={() => setSource(true)}>
                {tx("rp.source_view")}
              </button>
            </span>
            <CopyButton text={!source && prose ? prose : (view.text ?? "")} label={tx("rp.copy_label")} className="rp-copy" />
          </div>
          {frameToken ? (
            <div className="mv-html-frame" hidden={source}>
              <ReportFrame token={frameToken} title={item.title} hidden={source} />
            </div>
          ) : null}
          {source ? (
            <pre className="mv-text">{view.text ?? ""}</pre>
          ) : !frameToken ? (
            <pre className="mv-text">{prose ?? view.text ?? ""}</pre>
          ) : null}
        </div>
      ) : markdown ? (
        <div className="mv-md-sheet" ref={scroller} role="region" tabIndex={0} aria-label={item.title}>
          <div className="mv-md-bar">
            <span className="rp-seg" role="group" aria-label={tx("rp.view")}>
              <button type="button" aria-pressed={!source} onClick={() => setSource(false)}>
                {tx("rp.preview")}
              </button>
              <button type="button" aria-pressed={source} onClick={() => setSource(true)}>
                {tx("rp.source_view")}
              </button>
            </span>
            <CopyButton text={view.text ?? ""} label={tx("rp.copy_label")} className="rp-copy" />
          </div>
          {source ? (
            <pre className="mv-text">{view.text ?? ""}</pre>
          ) : (
            <MarkdownView text={view.text ?? ""} className="report-md" headingOffset={2} />
          )}
        </div>
      ) : (
        <pre className="mv-text" ref={scroller} tabIndex={0} aria-label={item.title}>
          {view.text}
        </pre>
      )}
    </div>
  );
}

function DiffStage({ project, demo }: { project: string; demo: Demo }) {
  return (
    <div className="mv-stage mv-reader" data-dismiss="">
      <div className="mv-diff" tabIndex={0}>
        <DiffDemoView project={project} demo={demo} />
      </div>
    </div>
  );
}
