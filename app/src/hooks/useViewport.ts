import { useCallback, useEffect, useRef, useState } from "react";
import {
  actualView,
  clampPan,
  fitView,
  focusArea,
  holdScale,
  isFit,
  panBy,
  revealArea,
  toggleZoomAt,
  zoomAt,
  zoomStep,
  ZOOM_STEP,
  type Area,
  type Point,
  type Size,
  type View,
} from "../state/viewport";

export interface ViewportParts {
  stage: HTMLElement | null;
  canvas: HTMLElement | null;
  image: HTMLElement | null;
}

export interface Viewport {
  stageRef: (element: HTMLDivElement | null) => void;
  stage: () => HTMLDivElement | null;
  parts: (parts: Omit<ViewportParts, "stage">) => void;
  paint: () => void;
  view: View | null;
  size: Size | null;
  percent: number | null;
  fitted: boolean;
  livePercent: () => number | null;
  isFitted: () => boolean;
  subscribe: (listener: () => void) => () => void;
  onImageLoad: (image: HTMLImageElement) => void;
  zoomIn: () => void;
  zoomOut: () => void;
  actual: () => void;
  fit: () => void;
  zoomBy: (factor: number, point: Point) => void;
  toggleAt: (point: Point) => void;
  panBy: (dx: number, dy: number) => void;
  reveal: (area: Area) => void;
  focus: (area: Area) => void;
  reset: () => void;
}

export const SETTLE_MS = 220;

interface Live {
  manual: View | null;
  held: number | null;
  animate: boolean;
}

interface Ready {
  image: Size;
  stage: Size;
}

function viewOf(manual: View | null, ready: Ready): View {
  return manual ? clampPan(manual, ready.image, ready.stage) : fitView(ready.image, ready.stage);
}

function put(element: HTMLElement, key: string, value: string): void {
  if (key.startsWith("data-")) {
    if (element.getAttribute(key) !== value) element.setAttribute(key, value);
  } else if (element.style.getPropertyValue(key) !== value) {
    element.style.setProperty(key, value);
  }
}

export function useViewport(): Viewport {
  const element = useRef<HTMLDivElement | null>(null);
  const observer = useRef<ResizeObserver | null>(null);
  const dom = useRef<Omit<ViewportParts, "stage">>({ canvas: null, image: null });
  const [image, setImage] = useState<Size | null>(null);
  const [stage, setStage] = useState<Size | null>(null);
  const [committed, setCommitted] = useState<Live>({ manual: null, held: null, animate: false });
  const live = useRef<Live>(committed);
  const settle = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const listeners = useRef(new Set<() => void>());
  const shown = useRef<{ percent: number | null; fitted: boolean }>({ percent: null, fitted: true });

  const size = useCallback((w: number, h: number) => {
    setStage((last) => (last && last.w === w && last.h === h ? last : { w, h }));
  }, []);
  const measure = useCallback(() => {
    const box = element.current?.getBoundingClientRect();
    if (!box) return;
    size(box.width, box.height);
  }, [size]);
  const observed = useCallback(
    (entries: ResizeObserverEntry[]) => {
      const box = entries[entries.length - 1]?.borderBoxSize?.[0];
      if (box) size(box.inlineSize, box.blockSize);
      else measure();
    },
    [size, measure],
  );

  const stageRef = useCallback(
    (node: HTMLDivElement | null) => {
      observer.current?.disconnect();
      observer.current = null;
      element.current = node;
      if (!node) return;
      measure();
      if (typeof ResizeObserver !== "undefined") {
        observer.current = new ResizeObserver(observed);
        observer.current.observe(node);
      }
    },
    [measure, observed],
  );

  useEffect(() => {
    window.addEventListener("resize", measure);
    return () => {
      window.removeEventListener("resize", measure);
      observer.current?.disconnect();
    };
  }, [measure]);

  useEffect(() => () => clearTimeout(settle.current), []);

  const ready: Ready | null =
    image && stage && image.w > 0 && image.h > 0 && stage.w > 0 && stage.h > 0 ? { image, stage } : null;
  const sizes = useRef(ready);
  sizes.current = ready;

  const liveView = useCallback((): View | null => {
    const now = sizes.current;
    return now ? viewOf(live.current.manual, now) : null;
  }, []);

  const paint = useCallback(() => {
    const now = sizes.current;
    const view = liveView();
    const { canvas, image: picture } = dom.current;
    const { held, animate } = live.current;
    const stageNode = element.current;
    const fitted = !now || !view || live.current.manual === null || isFit(view, now.image, now.stage);
    if (stageNode) put(stageNode, "data-fit", fitted ? "true" : "false");
    const box = now && view ? view : null;
    if (canvas) {
      put(canvas, "data-animate", animate ? "true" : "false");
      put(canvas, "width", now && box ? `${now.image.w * box.scale}px` : "");
      put(canvas, "height", now && box ? `${now.image.h * box.scale}px` : "");
      put(canvas, "left", box ? `${box.x}px` : "");
      put(canvas, "top", box ? `${box.y}px` : "");
    }
    if (picture) {
      put(picture, "data-animate", animate ? "true" : "false");
      put(picture, "data-moving", held !== null ? "true" : "false");
      const layout = box ? (held ?? box.scale) : null;
      put(picture, "width", now && layout ? `${now.image.w * layout}px` : "");
      put(picture, "height", now && layout ? `${now.image.h * layout}px` : "");
      const stretch = box && layout && layout !== box.scale ? ` scale(${box.scale / layout})` : "";
      put(picture, "transform", box ? `translate(${box.x}px, ${box.y}px)${stretch}` : "");
    }
    const percent = view ? Math.round(view.scale * 100) : null;
    if (percent !== shown.current.percent || fitted !== shown.current.fitted) {
      shown.current = { percent, fitted };
      listeners.current.forEach((listener) => listener());
    }
  }, [liveView]);

  const commit = useCallback(() => setCommitted({ ...live.current }), []);

  const move = useCallback(
    (from: number, to: number, smooth: boolean) => {
      const start = live.current.held ?? from;
      live.current.held = smooth ? start : holdScale(start, to);
      clearTimeout(settle.current);
      settle.current = setTimeout(() => {
        live.current = { ...live.current, held: null, animate: false };
        paint();
        commit();
      }, SETTLE_MS);
    },
    [paint, commit],
  );

  const change = useCallback(
    (next: (view: View, image: Size, stage: Size) => View, smooth: boolean, jump = false) => {
      const now = sizes.current;
      const current = liveView();
      if (!now || !current) return;
      const result = next(current, now.image, now.stage);
      move(current.scale, result.scale, smooth);
      live.current = {
        held: live.current.held,
        animate: smooth,
        manual: isFit(result, now.image, now.stage) ? null : result,
      };
      paint();
      if (smooth || jump) commit();
    },
    [liveView, move, paint, commit],
  );

  const livePercent = useCallback(() => shown.current.percent, []);
  const subscribe = useCallback((listener: () => void) => {
    listeners.current.add(listener);
    return () => {
      listeners.current.delete(listener);
    };
  }, []);

  const view = ready ? viewOf(committed.manual, ready) : null;
  return {
    stageRef,
    stage: () => element.current,
    parts: (parts) => {
      dom.current = parts;
    },
    paint,
    view,
    size: ready ? ready.image : null,
    percent: view ? Math.round(view.scale * 100) : null,
    fitted: ready && view ? committed.manual === null || isFit(view, ready.image, ready.stage) : true,
    livePercent,
    isFitted: () => shown.current.fitted,
    subscribe,
    onImageLoad: (img) => {
      setImage({ w: img.naturalWidth, h: img.naturalHeight });
      measure();
    },
    zoomIn: () => change((v, i, s) => zoomStep(v, ZOOM_STEP, i, s), true),
    zoomOut: () => change((v, i, s) => zoomStep(v, 1 / ZOOM_STEP, i, s), true),
    actual: () => change((v, i, s) => actualView(v, i, s), true),
    fit: () => change((_, i, s) => fitView(i, s), true),
    zoomBy: (factor, point) => change((v, i, s) => zoomAt(v, v.scale * factor, point, i, s), false),
    toggleAt: (point) => change((v, i, s) => toggleZoomAt(v, point, i, s), true),
    panBy: (dx, dy) => change((v, i, s) => panBy(v, dx, dy, i, s), false),
    reveal: (area) => change((v, i, s) => revealArea(v, area, i, s), true),
    focus: (area) => change((_, i, s) => focusArea(area, i, s), false, true),
    reset: () => {
      clearTimeout(settle.current);
      live.current = { manual: null, held: null, animate: false };
      commit();
      setImage(null);
    },
  };
}
