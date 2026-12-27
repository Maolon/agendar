import { Skeleton } from "./Skeleton";
import { tx } from "../i18n";
import { shortcut } from "../state/shortcut";
import { useEffect, useRef, useState } from "react";
import type { BlobRef, DecisionOption } from "../api/types";
import { useMediaBlob } from "../hooks/useBlob";
import { useNearViewport } from "../hooks/useNearViewport";
import { useSwipeNav, useWheelSwipe } from "../hooks/useWheelSwipe";
import { mediaUrl } from "../state/delivery";
import { Icon } from "./Icon";
import { isGifBlob } from "./VideoPlayer";

interface PictureProps {
  project: string;
  option: DecisionOption;
  selected: boolean;
  onOpen: () => void;
}

export function OptionPicture({ project, option, selected, onOpen }: PictureProps) {
  if (!option.image) return <div className="opt-pic none" aria-hidden="true" />;
  return (
    <button
      type="button"
      className="opt-pic"
      data-selected={selected ? "true" : "false"}
      aria-label={tx("oi.view", { x: option.label })}
      onClick={onOpen}
    >
      <BlobImage project={project} blob={option.image} alt={option.label} lazy={false} />
    </button>
  );
}

const RETRY_MS = 5_000;
const RETRIES = 24;

export function BlobImage({
  project,
  blob,
  alt,
  lazy = false,
}: {
  project: string;
  blob: BlobRef;
  alt: string;
  lazy?: boolean;
}) {
  const placeholder = useRef<HTMLSpanElement | null>(null);
  const near = useNearViewport(placeholder, { enabled: lazy });
  const { view, broken, syncAttempt, onLoad, onError } = useMediaBlob(project, blob, near, {
    syncRetries: RETRIES,
    retryMs: RETRY_MS,
  });
  const failed = broken || view.phase === "error" || (view.phase === "ready" && !view.token);
  if (broken) {
    return <span className="pic-state">{tx("oi.unavailable")}</span>;
  }
  if (view.phase === "loading") {
    return (
      <span ref={placeholder} className="pic-state">
        {syncAttempt > 0 ? "Waiting for the image to sync…" : <Skeleton shape="media" />}
      </span>
    );
  }
  if (failed || !view.token) {
    return (
      <span className="pic-state">
        {syncAttempt < RETRIES ? tx("oi.syncing") : (view.message ?? tx("oi.unavailable"))}
      </span>
    );
  }
  const img = lazy ? (
    <img
      src={mediaUrl(view.token)}
      alt={alt}
      draggable={false}
      loading="lazy"
      decoding="async"
      onLoad={onLoad}
      onError={onError}
    />
  ) : (
    <img
      src={mediaUrl(view.token)}
      alt={alt}
      draggable={false}
      onLoad={onLoad}
      onError={onError}
    />
  );
  if (isGifBlob(blob)) {
    return (
      <span className="ag-gif-wrap">
        {img}
        <span className="ag-media-badge ag-gif-badge" aria-hidden="true">
          GIF
        </span>
      </span>
    );
  }
  return img;
}

interface CompareProps {
  project: string;
  options: DecisionOption[];
  start: number;
  selected: string | undefined;
  recommended: string;
  onSelect: (optionId: string) => void;
  onClose: () => void;
}

export function ImageCompare({
  project,
  options,
  start,
  selected,
  recommended,
  onSelect,
  onClose,
}: CompareProps) {
  const pictured = options
    .map((option, index) => ({ option, index }))
    .filter((entry) => entry.option.image);
  const [at, setAt] = useState(() =>
    Math.max(
      0,
      pictured.findIndex((entry) => entry.index === start),
    ),
  );
  const dialogRef = useRef<HTMLElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const swipeNav = useSwipeNav();
  const count = pictured.length;
  useWheelSwipe(stageRef, swipeNav, {
    enabled: count > 1,
    canStep: (step) => at + step >= 0 && at + step < count,
    onStep: (step) => setAt(Math.min(Math.max(at + step, 0), count - 1)),
  });

  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialogRef.current?.focus();
    return () => opener?.focus();
  }, []);

  const current = pictured[at];
  if (!current) return null;
  const go = (step: number) => setAt((value) => (value + step + count) % count);
  const choose = () => {
    onSelect(current.option.id);
    onClose();
  };

  return (
    <div
      className="compare-backdrop"
      onKeyDown={(event) => {
        const key = event.key;
        if (key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          onClose();
          return;
        }
        if (key === "ArrowLeft" || key === "ArrowRight") {
          event.preventDefault();
          event.stopPropagation();
          go(key === "ArrowRight" ? 1 : -1);
          return;
        }
        if (/^[1-4]$/.test(key)) {
          event.preventDefault();
          event.stopPropagation();
          const target = pictured.findIndex((entry) => entry.index === Number(key) - 1);
          if (target >= 0) setAt(target);
          return;
        }
        if (key === "Enter" && !event.metaKey && !event.ctrlKey) {
          if (event.target instanceof HTMLButtonElement) {
            event.stopPropagation();
            return;
          }
          event.preventDefault();
          event.stopPropagation();
          choose();
          return;
        }
        if (key === "Tab") {
          const stops = [...event.currentTarget.querySelectorAll<HTMLElement>("button")];
          const first = stops[0];
          const last = stops[stops.length - 1];
          if (!first || !last) return;
          const active = document.activeElement;
          if (event.shiftKey && (active === first || active === dialogRef.current)) {
            event.preventDefault();
            last.focus();
          } else if (!event.shiftKey && active === last) {
            event.preventDefault();
            first.focus();
          }
          return;
        }
        if (key === "ArrowDown" || key === "ArrowUp" || key === " " || event.metaKey || event.ctrlKey) {
          event.stopPropagation();
        }
      }}
    >
      <div className="overlay-drag" data-tauri-drag-region="deep" aria-hidden="true" />
      <section
        className="compare"
        role="dialog"
        aria-modal="true"
        aria-label={tx("oi.compare")}
        tabIndex={-1}
        ref={dialogRef}
      >
        <header className="compare-h" data-tauri-drag-region="deep">
          <span className="key" aria-hidden="true">
            {current.index + 1}
          </span>
          <h3>{current.option.label}</h3>
          {current.option.id === recommended ? (
            <span className="tag">
              <Icon name="star" />
              Recommended
            </span>
          ) : null}
          {current.option.id === selected ? (
            <span className="tag">
              <Icon name="check" />
              Selected
            </span>
          ) : null}
          <span className="count">
            {at + 1} / {count}
          </span>
          <button type="button" className="btn" onClick={onClose} aria-label="Close the images">
            <Icon name="x" />
          </button>
        </header>
        <div className="compare-stage" ref={stageRef}>
          {pictured.map((entry, index) => (
            <div
              key={entry.option.id}
              className="compare-frame"
              data-current={index === at ? "true" : "false"}
              aria-hidden={index === at ? undefined : true}
            >
              {entry.option.image ? (
                <BlobImage project={project} blob={entry.option.image} alt={entry.option.label} lazy={false} />
              ) : null}
            </div>
          ))}
          {count > 1 ? (
            <>
              <button
                type="button"
                className="compare-nav prev"
                onClick={() => go(-1)}
                aria-label={tx("oi.prev")}
              >
                <Icon name="chevron-left" size={22} />
              </button>
              <button
                type="button"
                className="compare-nav next"
                onClick={() => go(1)}
                aria-label={tx("oi.next")}
              >
                <Icon name="chevron-right" size={22} />
              </button>
            </>
          ) : null}
        </div>
        <footer className="compare-f">
          <p className="sub">{current.option.consequence}</p>
          <div className="compare-dots" role="group" aria-label="Images">
            {pictured.map((entry, index) => (
              <button
                key={entry.option.id}
                type="button"
                className="compare-dot"
                aria-pressed={index === at}
                onClick={() => setAt(index)}
              >
                <span className="k">{entry.index + 1}</span>
                {entry.option.label}
              </button>
            ))}
          </div>
          <button type="button" className="btn" onClick={choose}>
            {current.option.id === selected ? tx("oi.keep") : tx("oi.choose", { x: current.option.label })}
            <kbd>{shortcut("enter")}</kbd>
          </button>
        </footer>
      </section>
    </div>
  );
}
