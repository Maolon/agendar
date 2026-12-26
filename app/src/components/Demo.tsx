import { Skeleton } from "./Skeleton";
import { tx } from "../i18n";
import {
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
  type RefObject,
} from "react";
import { PresenceSurface } from "../motion";
import { StoreContext, useClient } from "../api/store";
import type { Demo } from "../api/types";
import { useBlob, useMediaBlob } from "../hooks/useBlob";
import { demoAlt, demoBlob, demoUrl, isHtmlBlob, mediaUrl } from "../state/delivery";
import { clipQuote, linePins, transcriptLines, type DemoComments, type Pin } from "../state/comments";
import { htmlToText } from "../state/reportText";
import { CommentBox, PastNotes, Pins } from "./Comments";
import { DiffDemoView } from "./DiffDemo";
import { Icon } from "./Icon";
import { CopyButton, MarkdownView, type LinkScope } from "./MarkdownView";
import { RegionPins, WHOLE_IMAGE, type ImageMarks } from "./MarkStage";
import { MediaViewer, type ViewerItem } from "./MediaViewer";
import { isMarkdownBlob } from "./Report";
import { ReportFrame } from "./ReportFrame";
import { VideoPlayer } from "./VideoPlayer";

export type ScreenshotOpen = (
  mode: "view" | "whole",
  pin?: number,
  returnFocus?: RefObject<HTMLElement | null>,
) => void;

interface DemoProps {
  project: string;
  demo: Demo;
  comments?: DemoComments | undefined;
  onOpenScreenshot?: ScreenshotOpen | undefined;
  fill?: boolean | undefined;
}

export function screenshotMarks(comments: DemoComments | undefined, alt: string): ImageMarks | undefined {
  if (!comments) return undefined;
  return {
    pins: comments.pins.filter(({ comment }) => comment.anchor.kind === "region"),
    enabled: comments.enabled,
    editable: comments.editable,
    label: tx("cm.area_of", { x: alt }),
    onAdd: (region, text) => comments.onAdd({ kind: "region", demo: comments.demo, ...region }, text),
    onRemove: (n) => comments.onRemove(n - 1),
    onEdit: (n, text) => comments.onEdit(n - 1, text),
  };
}

function screenshotTitle(demo: Demo, comments: DemoComments | undefined): string {
  const alt = demoAlt(demo);
  return comments?.past ? tx("rd.prev_title", { x: alt }) : alt;
}

interface GalleryOpen {
  demo: number;
  mode: "view" | "whole";
  pin?: number | undefined;
  returnFocus?: RefObject<HTMLElement | null> | undefined;
}

export function useScreenshotGallery(
  project: string,
  demos: Demo[],
  commentsFor: (index: number) => DemoComments | undefined,
): { open: (index: number) => ScreenshotOpen; close: () => void; viewer: ReactNode } {
  const [opened, setOpened] = useState<GalleryOpen | null>(null);
  const shots: { demo: number; item: ViewerItem }[] = [];
  if (opened) {
    demos.forEach((demo, index) => {
      if (demo.kind !== "screenshot") return;
      const comments = commentsFor(index);
      const marks = screenshotMarks(comments, demoAlt(demo));
      shots.push({
        demo: index,
        item: { kind: "image", blob: demoBlob(demo), title: screenshotTitle(demo, comments), ...(marks ? { marks } : {}) },
      });
    });
  }
  const start = opened ? shots.findIndex((shot) => shot.demo === opened.demo) : -1;
  const viewer = (
    <PresenceSurface open={opened !== null && start >= 0} preset="modal" panelSelector=".mv-body" portal>
      {opened && start >= 0 ? (
        <MediaViewer
          project={project}
          items={shots.map((shot) => shot.item)}
          start={start}
          initialMark={opened.mode === "whole" ? WHOLE_IMAGE : undefined}
          initialPin={opened.pin}
          returnFocus={opened.returnFocus}
          onClose={() => setOpened(null)}
        />
      ) : null}
    </PresenceSurface>
  );
  return {
    open: (demo) => (mode, pin, returnFocus) => setOpened({ demo, mode, pin, returnFocus }),
    close: () => setOpened(null),
    viewer,
  };
}

export function DemoView({ project, demo, comments, onOpenScreenshot, fill }: DemoProps) {
  return (
    <div className={fill ? "demo fill" : "demo"} data-kind={demo.kind}>
      <DemoBody project={project} demo={demo} comments={comments} onOpenScreenshot={onOpenScreenshot} />
    </div>
  );
}

export function demoTabIds(base: string, index: number): { tab: string; panel: string } {
  return { tab: `${base}-tab-${index}`, panel: `${base}-panel-${index}` };
}

export function DemoTabs({
  base,
  demos,
  active,
  onSelect,
  label,
  tag,
}: {
  base: string;
  demos: Demo[];
  active: number;
  onSelect: (index: number) => void;
  label: (demo: Demo, index: number) => string;
  tag?: (index: number) => ReactNode;
}) {
  const list = useRef<HTMLDivElement | null>(null);
  function onKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
    const last = demos.length - 1;
    const next =
      event.key === "ArrowRight"
        ? active === last
          ? 0
          : active + 1
        : event.key === "ArrowLeft"
          ? active === 0
            ? last
            : active - 1
          : event.key === "Home"
            ? 0
            : event.key === "End"
              ? last
              : null;
    if (next === null) return;
    event.preventDefault();
    event.stopPropagation();
    onSelect(next);
    list.current?.querySelectorAll<HTMLElement>("[role='tab']")[next]?.focus();
  }
  return (
    <div className="dl-tabs" role="tablist" aria-label={tx("dl.demos")} ref={list} onKeyDown={onKeyDown}>
      {demos.map((demo, index) => {
        const ids = demoTabIds(base, index);
        return (
          <button
            key={index}
            type="button"
            role="tab"
            id={ids.tab}
            className="dl-tab"
            aria-selected={index === active}
            aria-controls={ids.panel}
            tabIndex={index === active ? 0 : -1}
            onClick={() => onSelect(index)}
          >
            <span className="dl-tab-n">{index + 1}</span>{" "}
            <span className="dl-tab-t">{label(demo, index)}</span>
            {tag?.(index)}
          </button>
        );
      })}
    </div>
  );
}

function DemoBody({ project, demo, comments, onOpenScreenshot }: DemoProps) {
  if (demo.kind === "screenshot") {
    return <Screenshot project={project} demo={demo} comments={comments} onOpenScreenshot={onOpenScreenshot} />;
  }
  if (demo.kind === "cli_transcript") {
    return <Transcript project={project} demo={demo} comments={comments} />;
  }
  if (demo.kind === "diff") return <DiffDemoView project={project} demo={demo} comments={comments} />;
  if (demo.kind === "preview_url") {
    const url = demoUrl(demo);
    return (
      <div className="muted-note">
        {url
          ? tx("demo.preview", { url })
          : tx("demo.no_url")}
      </div>
    );
  }
  if (demo.kind === "recording") {
    const blob = demoBlob(demo);
    const poster = (demo.body as { poster?: import("../api/types").BlobRef }).poster;
    if (blob) {
      return <VideoPlayer project={project} blob={blob} poster={poster} compact />;
    }
  }
  return (
    <div className="muted-note">
      {tx("demo.recording")}
    </div>
  );
}

function Screenshot({ project, demo, comments, onOpenScreenshot }: DemoProps) {
  const alt = demoAlt(demo);
  const blob = demoBlob(demo);
  const { view, broken, onLoad, onError } = useMediaBlob(project, blob);
  const pins = comments?.pins.filter(({ comment }) => comment.anchor.kind === "region") ?? [];
  const past = comments?.past;
  const first = past && pins.some((pin) => pin.n === past.open) ? past.open : null;
  const [viewing, setViewing] = useState<"view" | "whole" | null>(
    first === null || onOpenScreenshot ? null : "view",
  );
  const [at, setAt] = useState<number | null>(first);
  const shot = useRef<HTMLButtonElement | null>(null);
  const opener = useRef(onOpenScreenshot);
  opener.current = onOpenScreenshot;

  useEffect(() => {
    if (first !== null) opener.current?.("view", first, shot);
  }, []);

  function open(mode: "view" | "whole", pin: number | null): void {
    if (onOpenScreenshot) {
      onOpenScreenshot(mode, pin ?? undefined, shot);
      return;
    }
    setAt(pin);
    setViewing(mode);
  }

  if (broken || view.phase === "error" || (view.phase === "ready" && !view.token)) {
    return (
      <div className="thumb thumb-empty" role="note">
        <Icon name="file-text" className="c3" />
        <span>{view.message ?? tx("ev.shot_unreadable")}</span>
      </div>
    );
  }
  if (view.phase === "loading" || !view.token) {
    return <div className="thumb thumb-empty"><Skeleton shape="media" label={tx("demo.loading")} /></div>;
  }
  const src = mediaUrl(view.token);
  const enabled = Boolean(comments?.enabled);
  const marked = pins.length > 0;
  const marks = screenshotMarks(comments, alt);

  return (
    <div className="shot">
      <button
        type="button"
        ref={shot}
        className={marked ? "shot-open" : "shot-closed"}
        aria-label={tx("demo.open", { x: alt })}
        onClick={() => open("view", null)}
      >
        {marked ? (
          <span className="shot-canvas">
            <img
              src={src}
              alt={alt}
              loading="lazy"
              className="shot-img full"
              draggable={false}
              onLoad={onLoad}
              onError={onError}
            />
            <RegionPins pins={pins} />
          </span>
        ) : (
          <img src={src} alt={alt} loading="lazy" className="shot-img" onLoad={onLoad} onError={onError} />
        )}
      </button>
      <div className="shot-foot">
        <p className="muted-note">{enabled ? tx("demo.hint_mark") : tx("demo.hint")}</p>
        {enabled ? (
          <button type="button" className="cm-whole" onClick={() => open("whole", null)}>
            <Icon name="message-square" />
            {tx("cm.whole")}
          </button>
        ) : null}
      </div>
      {past && pins.length ? (
        <ol className="cm-shot-notes" aria-label={tx("cm.list")}>
          {pins.map(({ n, comment }) => (
            <li key={n}>
              <button
                type="button"
                className="cm-note"
                title={tx("rd.open_spot")}
                onClick={() => open("view", n)}
              >
                <span className="cm-pin">{n}</span>
                <span className="cm-note-text">{comment.text}</span>
              </button>
            </li>
          ))}
        </ol>
      ) : null}
      <PresenceSurface open={Boolean(viewing)} preset="modal" panelSelector=".mv-body" portal>
        {viewing ? (
          <MediaViewer
            project={project}
            items={[{ kind: "image", blob, title: screenshotTitle(demo, comments), marks }]}
            initialMark={viewing === "whole" ? WHOLE_IMAGE : undefined}
            initialPin={at ?? undefined}
            returnFocus={shot}
            onClose={() => setViewing(null)}
          />
        ) : null}
      </PresenceSurface>
    </div>
  );
}

function pinsByLine(pins: Pin[]): { line: number; pins: Pin[] }[] {
  const lines = pins.flatMap(({ comment: { anchor } }) => (anchor.kind === "transcript_line" ? [anchor.line] : []));
  return [...new Set(lines)].sort((a, b) => a - b).map((line) => ({ line, pins: linePins(pins, line) }));
}

function Transcript({ project, demo, comments }: DemoProps) {
  const client = useClient();
  const blob = demoBlob(demo);
  const view = useBlob(project, blob);
  const store = useContext(StoreContext);
  const [draft, setDraft] = useState<number | null>(null);
  const [source, setSource] = useState(false);
  const [full, setFull] = useState(false);
  const fullButton = useRef<HTMLButtonElement | null>(null);
  const [opening, setOpening] = useState(false);
  const links = useMemo((): LinkScope => {
    const snapshot = store?.getState().snapshot ?? undefined;
    return { snapshot, active: snapshot?.state.projects[project] };
  }, [store, project]);
  const html = isHtmlBlob(blob);
  const prose = useMemo(
    () => (html && view.text !== undefined ? htmlToText(view.text) : undefined),
    [html, view.text],
  );
  if (view.phase === "loading") return <pre className="term"><Skeleton shape="list" label={tx("ev.reading")} /></pre>;
  if (view.phase === "error") {
    return (
      <pre className="term" role="note">
        {view.message ?? tx("ev.read_failed")}
      </pre>
    );
  }
  if (view.text === undefined && !(html && view.token)) {
    return (
      <pre className="term" role="note">
        {tx("demo.no_text")}
      </pre>
    );
  }
  const text = view.text ?? "";
  const markdown = !html && isMarkdownBlob(blob, view.mime);
  const lines = comments || markdown || html ? transcriptLines(text) : [];
  const save = (line: number, comment: string) => {
    comments?.onAdd(
      { kind: "transcript_line", demo: comments.demo, line, quote: clipQuote(lines[line - 1] ?? "") },
      comment,
    );
    setDraft(null);
  };
  const terminal = !comments ? (
    <pre className="term">{text}</pre>
  ) : (
    <pre className={comments.enabled ? "term lines can-comment" : "term lines"}>
      {lines.map((line, index) => {
        const n = index + 1;
        const pins = linePins(comments.pins, n);
        return (
          <span className={comments.past && pins.length ? "term-line pinned" : "term-line"} key={n}>
            {comments.enabled ? (
              <button
                type="button"
                className="cm-add"
                aria-label={tx("cm.add", { x: tx("cm.loc.line", { n }) })}
                title={tx("cm.add", { x: tx("cm.loc.line", { n }) })}
                onClick={() => setDraft(draft === n ? null : n)}
              >
                <span className="ln">{n}</span>
                <span className="plus">+</span>
              </button>
            ) : null}
            <span className="tx">{line || " "}</span>
            {comments.past ? <PastNotes pins={pins} open={comments.past.open} /> : <Pins pins={pins} />}
            {draft === n ? (
              <CommentBox
                label={tx("cm.loc.line", { n })}
                onCancel={() => setDraft(null)}
                onSave={(comment) => save(n, comment)}
              />
            ) : null}
          </span>
        );
      })}
    </pre>
  );
  if (!markdown && !html) return terminal;

  const enabled = Boolean(comments?.enabled);
  const pinned = comments ? pinsByLine(comments.pins) : [];
  const frameToken = html ? view.token : undefined;
  const openExternal = async () => {
    if (!blob || opening) return;
    setOpening(true);
    try {
      await client.openReport({ project, blob });
    } catch {
    } finally {
      setOpening(false);
    }
  };
  const docLabel = html ? tx("demo.html.label") : tx("demo.md.label");
  return (
    <div className="demo-md">
      <div className="demo-md-bar">
        <span className="demo-md-label">
          <Icon name="file-text" />
          {docLabel}
        </span>
        <span className="rp-seg" role="group" aria-label={tx("rp.view")}>
          <button type="button" aria-pressed={!source} onClick={() => setSource(false)}>
            {tx("rp.preview")}
          </button>
          <button type="button" aria-pressed={source} onClick={() => setSource(true)}>
            {tx("rp.source_view")}
          </button>
        </span>
        {html && blob ? (
          <button
            type="button"
            className="btn rp-copy"
            disabled={opening}
            onClick={() => void openExternal()}
          >
            {tx("rep.open")}
          </button>
        ) : null}
        <CopyButton text={html && !source && prose ? prose : text} label={tx("rp.copy_label")} className="rp-copy" />
        <button
          type="button"
          className="btn rp-full"
          ref={fullButton}
          aria-label={tx("rp.full")}
          title={tx("rp.full")}
          onClick={() => setFull(true)}
        >
          <Icon name="maximize-2" size={14} />
        </button>
      </div>
      {html && frameToken ? (
        <div className="demo-html-frame" hidden={source}>
          <ReportFrame token={frameToken} title={docLabel} hidden={source} />
        </div>
      ) : null}
      {source ? (
        terminal
      ) : html ? (
        <>
          {!frameToken ? (
            <div className="demo-md-scroll">
              <pre className="term demo-html-prose">{prose ?? text}</pre>
            </div>
          ) : null}
          {comments && pinned.length ? (
            <div className="demo-md-pins">
              <ul>
                {pinned.map(({ line, pins }) => (
                  <li key={line}>
                    <span className="demo-md-at">
                      {comments.past ? null : <Pins pins={pins} />}
                      <span className="cm-loc">{tx("cm.loc.line", { n: line })}</span>
                      <span className="demo-md-quote">{lines[line - 1]}</span>
                    </span>
                    {comments.past ? <PastNotes pins={pins} open={comments.past.open} /> : null}
                  </li>
                ))}
              </ul>
              <button type="button" className="link demo-md-to-source" onClick={() => setSource(true)}>
                {tx("demo.md.in_source")}
              </button>
            </div>
          ) : null}
        </>
      ) : (
        <>
          <div className="demo-md-scroll">
            <MarkdownView
              text={text.replace(/\r(?!\n)/g, " ")}
              className={enabled ? "demo-md-body report-md can-comment" : "demo-md-body report-md"}
              links={links}
              headingOffset={2}
              annotatable={enabled}
              onBlockAnnotate={enabled ? (meta) => setDraft(draft === meta.line ? null : meta.line) : undefined}
            />
          </div>
          {comments && draft !== null ? (
            <div className="demo-md-draft">
              <p className="demo-md-at">
                <span className="cm-loc">{tx("cm.loc.line", { n: draft })}</span>
                <span className="demo-md-quote">{lines[draft - 1]}</span>
              </p>
              <CommentBox
                key={draft}
                label={tx("cm.loc.line", { n: draft })}
                onCancel={() => setDraft(null)}
                onSave={(comment) => save(draft, comment)}
              />
            </div>
          ) : null}
          {comments && pinned.length ? (
            <div className="demo-md-pins">
              <ul>
                {pinned.map(({ line, pins }) => (
                  <li key={line}>
                    <span className="demo-md-at">
                      {comments.past ? null : <Pins pins={pins} />}
                      <span className="cm-loc">{tx("cm.loc.line", { n: line })}</span>
                      <span className="demo-md-quote">{lines[line - 1]}</span>
                    </span>
                    {comments.past ? <PastNotes pins={pins} open={comments.past.open} /> : null}
                  </li>
                ))}
              </ul>
              <button type="button" className="link demo-md-to-source" onClick={() => setSource(true)}>
                {tx("demo.md.in_source")}
              </button>
            </div>
          ) : null}
        </>
      )}
      <PresenceSurface open={full} preset="modal" panelSelector=".mv-body" portal>
        {full ? (
          <MediaViewer
            project={project}
            items={[{ kind: "text", blob, title: html ? tx("demo.html.label") : tx("mv.transcript") }]}
            returnFocus={fullButton}
            onClose={() => setFull(false)}
          />
        ) : null}
      </PresenceSurface>
    </div>
  );
}
