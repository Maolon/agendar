import { Skeleton } from "./Skeleton";
import { useRef, useState } from "react";
import type { BlobRef } from "../api/types";
import { useMediaBlob } from "../hooks/useBlob";
import { useNearViewport } from "../hooks/useNearViewport";
import { mediaUrl } from "../state/delivery";
import { Icon } from "./Icon";

const RETRY_MS = 5_000;
const RETRIES = 24;

interface CachedVideoPreview {
  width: number;
  height: number;
  posterDataUrl?: string;
}

const previewCache = new Map<string, CachedVideoPreview>();
const PREVIEW_CACHE_LIMIT = 64;

function rememberPreview(key: string, entry: CachedVideoPreview): void {
  previewCache.delete(key);
  previewCache.set(key, entry);
  while (previewCache.size > PREVIEW_CACHE_LIMIT) {
    const oldest = previewCache.keys().next().value;
    if (oldest === undefined) break;
    previewCache.delete(oldest);
  }
}

export function clearVideoPreviewCache(): void {
  previewCache.clear();
}

export function isGifBlob(blob: BlobRef | undefined): boolean {
  return blob?.ext.toLowerCase() === "gif";
}

export function isVideoBlob(blob: BlobRef | undefined): boolean {
  const ext = blob?.ext.toLowerCase();
  return ext === "mp4" || ext === "webm";
}

export function formatDurationMs(durationMs: number | undefined): string | null {
  if (durationMs === undefined || durationMs <= 0) return null;
  const totalSec = Math.max(1, Math.round(durationMs / 1000));
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return `${mins}:${secs.toString().padStart(2, "0")}`;
}

export interface VideoPlayerProps {
  project: string;
  blob: BlobRef;
  poster?: BlobRef | undefined;
  caption?: string | undefined;
  durationMs?: number | undefined;
  lazy?: boolean | undefined;
  compact?: boolean | undefined;
  autoPlay?: boolean | undefined;
  onExpand?: (() => void) | undefined;
}

export function VideoPlayer({
  project,
  blob,
  poster,
  caption,
  durationMs,
  lazy = true,
  compact = true,
  autoPlay = false,
  onExpand,
}: VideoPlayerProps) {
  const placeholder = useRef<HTMLDivElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const cacheKey = `${project}:${blob.sha256}`;
  const [preview, setPreview] = useState<CachedVideoPreview | null>(() => previewCache.get(cacheKey) ?? null);
  const near = useNearViewport(placeholder, { enabled: lazy });
  const video = useMediaBlob(project, blob, near, {
    syncRetries: RETRIES,
    retryMs: RETRY_MS,
  });
  const posterMedia = useMediaBlob(project, poster, near && Boolean(poster), {
    syncRetries: 6,
    retryMs: RETRY_MS,
  });

  const duration = formatDurationMs(durationMs);
  const failed = video.broken || video.view.phase === "error" || (video.view.phase === "ready" && !video.view.token);

  if (video.view.phase === "loading") {
    return (
      <div ref={placeholder} className={`ag-video-shell${compact ? " compact" : ""}`}>
        <div className="ag-video-state">
          {video.syncAttempt > 0 ? <span>Waiting for video to sync…</span> : (
            <Skeleton shape="media" label="Loading video…" />
          )}
        </div>
        {caption ? <div className="ag-video-cap">{caption}</div> : null}
      </div>
    );
  }

  if (failed || !video.view.token) {
    return (
      <div className={`ag-video-shell${compact ? " compact" : ""}`} role="note">
        <div className="ag-video-state">
          <Icon name="file-text" className="c3" />
          <span>
            {video.syncAttempt < RETRIES
              ? "Waiting for video to sync…"
              : (video.view.message ?? "Video unavailable")}
          </span>
        </div>
        {caption ? <div className="ag-video-cap">{caption}</div> : null}
      </div>
    );
  }

  const explicitPoster = posterMedia.view.token ? mediaUrl(posterMedia.view.token) : undefined;
  const effectivePoster = explicitPoster ?? preview?.posterDataUrl;
  const baseSrc = mediaUrl(video.view.token);
  const videoSrc = effectivePoster ? baseSrc : `${baseSrc}#t=0.001`;
  const aspectStyle =
    preview && preview.width > 0 && preview.height > 0
      ? { aspectRatio: `${preview.width} / ${preview.height}` }
      : undefined;

  function captureFrame(el: HTMLVideoElement): void {
    const w = el.videoWidth;
    const h = el.videoHeight;
    if (w <= 0 || h <= 0) return;
    const prev = previewCache.get(cacheKey);
    let posterDataUrl = prev?.posterDataUrl;
    if (!explicitPoster && !posterDataUrl && el.readyState >= 2) {
      try {
        const scale = Math.min(1, 640 / Math.max(w, h));
        const cw = Math.max(2, Math.round(w * scale));
        const ch = Math.max(2, Math.round(h * scale));
        const canvas = document.createElement("canvas");
        canvas.width = cw;
        canvas.height = ch;
        const ctx = canvas.getContext("2d");
        if (ctx) {
          ctx.drawImage(el, 0, 0, cw, ch);
          const url = canvas.toDataURL("image/jpeg", 0.78);
          if (url.startsWith("data:image/jpeg")) posterDataUrl = url;
        }
      } catch {
      }
    }
    const next: CachedVideoPreview = { width: w, height: h, ...(posterDataUrl ? { posterDataUrl } : {}) };
    rememberPreview(cacheKey, next);
    setPreview((cur) =>
      cur && cur.width === next.width && cur.height === next.height && cur.posterDataUrl === next.posterDataUrl
        ? cur
        : next,
    );
  }

  function handleLoadedMetadata(el: HTMLVideoElement): void {
    video.onLoad();
    captureFrame(el);
    if (!explicitPoster && !autoPlay && el.paused && el.currentTime === 0) {
      try {
        el.currentTime = 0.001;
      } catch {
      }
    }
  }

  function handleExpand(): void {
    videoRef.current?.pause();
    onExpand?.();
  }

  const showBar = Boolean(caption || duration || onExpand);

  return (
    <div className={`ag-video-shell${compact ? " compact" : ""}`}>
      <div className="ag-video-stage">
        <video
          ref={videoRef}
          src={videoSrc}
          poster={effectivePoster}
          controls
          playsInline
          muted
          autoPlay={autoPlay}
          preload="auto"
          className="ag-video-el"
          style={aspectStyle}
          onLoadedMetadata={(event) => handleLoadedMetadata(event.currentTarget)}
          onLoadedData={(event) => captureFrame(event.currentTarget)}
          onSeeked={(event) => captureFrame(event.currentTarget)}
          onError={video.onError}
        />
      </div>
      {showBar ? (
        <div className="ag-video-bar">
          <div className="ag-video-meta">
            {duration ? <span className="ag-video-dur-pill">{duration}</span> : null}
            {caption ? <span className="ag-video-cap">{caption}</span> : null}
          </div>
          {onExpand ? (
            <button
              type="button"
              className="ag-video-expand"
              aria-label="Open video full screen"
              title="Open full screen"
              onClick={handleExpand}
            >
              <Icon name="maximize-2" size={13} />
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
