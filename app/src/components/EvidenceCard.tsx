import { Skeleton } from "./Skeleton";
import { tx } from "../i18n";
import { useRef, useState } from "react";
import { PresenceSurface } from "../motion";
import type { DeliveryState, Demo, NeedsYouItem } from "../api/types";
import { useBlob, useMediaBlob } from "../hooks/useBlob";
import { useNearViewport } from "../hooks/useNearViewport";
import {
  deliveryStatus,
  demoAlt,
  demoBlob,
  mediaUrl,
  newestFirst,
  thumbnailDemo,
} from "../state/delivery";
import { deliveriesGallery, demoViewerItem } from "../state/evidenceGallery";
import { diffBody, parseHunks, splitPath, type DiffLine } from "../state/diff";
import { Icon } from "./Icon";
import { MediaViewer, type ViewerItem } from "./MediaViewer";

export const EVIDENCE_SHOWN = 6;

export function EvidenceCards({
  project,
  deliveries,
  needs,
  onOpenNeed,
}: {
  project: string;
  deliveries: DeliveryState[];
  needs: NeedsYouItem[];
  onOpenNeed?: (needId: string) => void;
}) {
  const [all, setAll] = useState(false);
  const [viewing, setViewing] = useState<number | null>(null);
  if (!deliveries.length) return null;
  const ordered = newestFirst(deliveries);
  const shown = all
    ? ordered
    : ordered.filter((delivery, index) => index < EVIDENCE_SHOWN || delivery.review === "pending");
  const gallery = deliveriesGallery(shown);
  return (
    <>
      <div className="evs">
        {shown.map((delivery) => {
          const need = needs.find((item) => item.kind === "review" && item.source === delivery.id);
          const start = gallery.starts.get(delivery.id);
          return (
            <EvidenceCard
              key={delivery.id}
              project={project}
              delivery={delivery}
              {...(need && onOpenNeed ? { onOpen: () => onOpenNeed(need.id) } : {})}
              {...(start !== undefined ? { onOpenViewer: () => setViewing(start) } : {})}
            />
          );
        })}
      </div>
      {ordered.length > EVIDENCE_SHOWN ? (
        <button
          type="button"
          className="link evs-more"
          aria-expanded={all}
          onClick={() => setAll((value) => !value)}
        >
          {all ? tx("ev.less") : tx("ev.all", { n: ordered.length })}
        </button>
      ) : null}
      <PresenceSurface open={viewing !== null && gallery.items.length > 0} preset="modal" panelSelector=".mv-body" portal>
        {viewing !== null && gallery.items.length ? (
          <MediaViewer project={project} items={gallery.items} start={viewing} onClose={() => setViewing(null)} />
        ) : null}
      </PresenceSurface>
    </>
  );
}

interface EvidenceCardProps {
  project: string;
  delivery: DeliveryState;
  onOpen?: () => void;
  onOpenViewer?: () => void;
}

export function EvidenceCard({ project, delivery, onOpen, onOpenViewer }: EvidenceCardProps) {
  const status = deliveryStatus(delivery);
  const thumbnail = <Thumbnail project={project} delivery={delivery} onOpenViewer={onOpenViewer} />;
  return (
    <div className="ev" data-delivery={delivery.id} data-review={delivery.review}>
      {thumbnail}
      <div className="cap">
        <Icon name={status.icon} className={status.tone} />
        <span className="cap-t">
          <span className="cap-name">{delivery.name}</span>
          <span className="cap-meta">{status.text}</span>
        </span>
        {onOpen ? (
          <button type="button" className="link" onClick={onOpen}>
            {tx("tray.open")}
          </button>
        ) : null}
      </div>
    </div>
  );
}

export function Thumbnail({
  project,
  delivery,
  onOpenViewer,
}: {
  project: string;
  delivery: DeliveryState;
  onOpenViewer?: (() => void) | undefined;
}) {
  const demo = thumbnailDemo(delivery);
  const [viewing, setViewing] = useState(false);
  if (!demo) {
    return (
      <div className="thumb thumb-empty">
        <Icon name="file-text" className="c3" />
        <span>{tx("ev.no_demo")}</span>
      </div>
    );
  }
  if (demo.kind !== "screenshot" && demo.kind !== "cli_transcript" && demo.kind !== "diff") {
    return (
      <div className="thumb thumb-empty">
        <Icon name="file-video" className="c3" />
        <span>{tx("ev.demo", { kind: demo.kind.replace("_", " ") })}</span>
      </div>
    );
  }
  const items: ViewerItem[] = delivery.demos
    .filter((item) => item.kind === demo.kind)
    .map((item) => demoViewerItem(delivery, item));
  const open = onOpenViewer ?? (() => setViewing(true));
  return (
    <>
      {demo.kind === "screenshot" ? (
        <ScreenshotThumb project={project} demo={demo} onOpen={open} />
      ) : demo.kind === "diff" ? (
        <DiffThumb project={project} demo={demo} onOpen={open} />
      ) : (
        <TranscriptThumb project={project} demo={demo} onOpen={open} />
      )}
      <PresenceSurface open={viewing} preset="modal" panelSelector=".mv-body" portal>
        {viewing ? <MediaViewer project={project} items={items} onClose={() => setViewing(false)} /> : null}
      </PresenceSurface>
    </>
  );
}

interface ThumbProps {
  project: string;
  demo: Demo;
  onOpen: () => void;
}

function ScreenshotThumb({ project, demo, onOpen }: ThumbProps) {
  const placeholder = useRef<HTMLDivElement | null>(null);
  const near = useNearViewport(placeholder);
  const { view, broken, onLoad, onError } = useMediaBlob(project, demoBlob(demo), near);
  const alt = demoAlt(demo);
  if (broken || view.phase === "error" || (view.phase === "ready" && !view.token)) {
    return (
      <div className="thumb thumb-empty" role="note">
        <Icon name="file-text" className="c3" />
        <span>{view.message ?? tx("ev.shot_unreadable")}</span>
      </div>
    );
  }
  if (view.phase === "loading" || !view.token) {
    return (
      <div ref={placeholder} className="thumb thumb-empty">
        <Skeleton shape="media" label={tx("shell.loading")} />
      </div>
    );
  }
  return (
    <button
      type="button"
      className="ev-thumb"
      aria-haspopup="dialog"
      aria-label={tx("ev.open_shot", { x: alt })}
      onClick={onOpen}
    >
      <img
        className="ev-img"
        src={mediaUrl(view.token)}
        alt={alt}
        loading="lazy"
        decoding="async"
        onLoad={onLoad}
        onError={onError}
      />
    </button>
  );
}

function TranscriptThumb({ project, demo, onOpen }: ThumbProps) {
  const button = useRef<HTMLButtonElement | null>(null);
  const near = useNearViewport(button);
  const view = useBlob(project, demoBlob(demo), 0, near);
  const lines = (view.text ?? "").split("\n").slice(0, 3);
  return (
    <button
      ref={button}
      type="button"
      className="ev-thumb"
      aria-haspopup="dialog"
      aria-label={tx("ev.expand")}
      onClick={onOpen}
    >
      <span className="thumb th-term">
        {view.phase === "loading"
          ? <Skeleton shape="line" label={tx("ev.reading")} />
          : view.phase === "error"
            ? (view.message ?? tx("ev.read_failed"))
            : lines.join("\n")}
      </span>
    </button>
  );
}

const DIFF_THUMB_LINES = 5;
const DIFF_MARK: Record<DiffLine["kind"], string> = { add: "+", del: "-", ctx: " ", note: "" };

export function thumbLines(lines: DiffLine[]): DiffLine[] {
  const change = lines.findIndex((line) => line.kind === "add" || line.kind === "del");
  const before = lines[change - 1];
  const start = before && before.text.trim() ? change - 1 : Math.max(0, change);
  return lines.slice(start, start + DIFF_THUMB_LINES);
}

function DiffThumb({ project, demo, onOpen }: ThumbProps) {
  const body = diffBody(demo);
  const button = useRef<HTMLButtonElement | null>(null);
  const near = useNearViewport(button);
  const view = useBlob(project, body?.blob, 0, near);
  const first = body?.shown[0];
  const base = first ? splitPath(first.path)[1] : "";
  const lines = view.text === undefined ? [] : thumbLines(parseHunks(view.text)[0]?.lines ?? []);
  return (
    <button
      ref={button}
      type="button"
      className="ev-thumb"
      aria-haspopup="dialog"
      aria-label={tx("ev.open_diff", { x: base || tx("mv.diff") })}
      onClick={onOpen}
    >
      <span className="thumb th-diff">
        {base ? <span className="th-diff-file">{base}</span> : null}
        {!body ? (
          <span className="th-diff-note">{tx("demo.diff.failed")}</span>
        ) : view.phase === "loading" ? (
          <Skeleton shape="line" label={tx("demo.diff.reading")} />
        ) : view.phase === "error" || view.text === undefined ? (
          <span className="th-diff-note">{view.message ?? tx("demo.diff.failed")}</span>
        ) : (
          lines.map((line, index) => (
            <span key={index} className={`th-diff-row ${line.kind}`}>
              {DIFF_MARK[line.kind]}
              {line.text}
            </span>
          ))
        )}
      </span>
    </button>
  );
}
