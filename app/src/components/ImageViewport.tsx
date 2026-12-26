import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore, type MutableRefObject, type ReactNode } from "react";
import { MOTION_DURATIONS, MOTION_EASING, runCompositorAnimation, useMotionEnabled } from "../motion";
import type { Viewport } from "../hooks/useViewport";
import { regionFrom } from "../state/comments";
import { wheelFactor, type Point } from "../state/viewport";
import type { SwipeNav } from "../state/swipeNav";
import { areaStyle, type Region } from "./MarkStage";

export type ImageFrame = { id: number; src: string; percent: number | null };
export type Tool = "mark" | "hand";
export { useViewport, type Viewport } from "../hooks/useViewport";

export function ZoomPercent({ viewport, fallback }: { viewport: Viewport; fallback: number | null }) {
  const percent = useSyncExternalStore(viewport.subscribe, viewport.livePercent) ?? fallback;
  return <>{percent === null ? "–" : `${percent}%`}</>;
}

const DRAG_PX = 4;
const LINE_PX = 16;

function fraction(event: { clientX: number; clientY: number }, element: HTMLElement): Point {
  const box = element.getBoundingClientRect();
  return {
    x: box.width ? (event.clientX - box.left) / box.width : 0,
    y: box.height ? (event.clientY - box.top) / box.height : 0,
  };
}

function stagePoint(event: { clientX: number; clientY: number }, stage: HTMLElement): Point {
  const box = stage.getBoundingClientRect();
  return { x: event.clientX - box.left, y: event.clientY - box.top };
}

interface Gesture {
  start: Point;
  px: Point;
  last: Point;
  moved: boolean;
  pan: boolean;
}

type PinchEvent = Event & { scale: number; clientX: number; clientY: number };

export function ImageViewport({
  frame,
  previous,
  clearPrevious,
  failed,
  src,
  title,
  note,
  viewport,
  tool,
  onDraw,
  onTap,
  onLoad,
  onError,
  swallowClick,
  onSwipe,
  swipeNav,
  children,
}: {
  frame: number;
  previous: ImageFrame | null;
  clearPrevious: (value: null) => void;
  failed: boolean;
  src: string;
  title: string;
  note?: ReactNode;
  viewport: Viewport;
  tool: Tool;
  onDraw?: (region: Region) => void;
  onTap?: (point: Point) => void;
  onLoad?: () => void;
  onError?: () => void;
  swallowClick: MutableRefObject<boolean>;
  onSwipe?: ((step: 1 | -1) => void) | undefined;
  swipeNav?: SwipeNav | undefined;
  children?: ReactNode;
}) {
  const image = useRef<HTMLImageElement | null>(null);
  const outgoing = useRef<HTMLImageElement | null>(null);
  const motion = useMotionEnabled();
  const gesture = useRef<Gesture | null>(null);
  const [drawing, setDrawing] = useState<Region | null>(null);
  const [panning, setPanning] = useState(false);
  const pinch = useRef<number | null>(null);
  const live = useRef(viewport);
  live.current = viewport;
  const swipe = useRef({ onSwipe, swipeNav });
  swipe.current = { onSwipe, swipeNav };

  useLayoutEffect(() => {
    gesture.current = null;
    pinch.current = null;
    setDrawing(null);
    setPanning(false);
  }, [frame]);

  useEffect(() => {
    const stage = live.current.stage();
    if (!stage) return;
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      const unit = event.deltaMode === 1 ? LINE_PX : event.deltaMode === 2 ? stage.clientHeight : 1;
      if (event.ctrlKey || event.metaKey) {
        if (pinch.current !== null) return;
        live.current.zoomBy(wheelFactor(event.deltaY * unit), stagePoint(event, stage));
        return;
      }
      const { onSwipe: step, swipeNav: nav } = swipe.current;
      if (step && nav && live.current.isFitted() && !gesture.current) {
        const result = nav.feed(event);
        if (result.step) step(result.step);
        if (result.consumed) return;
      }
      let dx = event.deltaX * unit;
      let dy = event.deltaY * unit;
      if (event.shiftKey && dx === 0) {
        dx = dy;
        dy = 0;
      }
      live.current.panBy(-dx, -dy);
    };
    const onPinchStart = (event: Event) => {
      event.preventDefault();
      pinch.current = 1;
    };
    const onPinch = (event: Event) => {
      event.preventDefault();
      const { scale, clientX, clientY } = event as PinchEvent;
      if (pinch.current === null || !scale) return;
      live.current.zoomBy(scale / pinch.current, stagePoint({ clientX, clientY }, stage));
      pinch.current = scale;
    };
    const onPinchEnd = (event: Event) => {
      event.preventDefault();
      pinch.current = null;
    };
    stage.addEventListener("wheel", onWheel, { passive: false });
    stage.addEventListener("gesturestart", onPinchStart);
    stage.addEventListener("gesturechange", onPinch);
    stage.addEventListener("gestureend", onPinchEnd);
    return () => {
      stage.removeEventListener("wheel", onWheel);
      stage.removeEventListener("gesturestart", onPinchStart);
      stage.removeEventListener("gesturechange", onPinch);
      stage.removeEventListener("gestureend", onPinchEnd);
    };
  }, [viewport.stageRef]);

  function onPointerDown(event: React.PointerEvent<HTMLDivElement>): void {
    swallowClick.current = false;
    const middle = event.button === 1;
    if ((event.button !== 0 && !middle) || !image.current) return;
    const px = { x: event.clientX, y: event.clientY };
    gesture.current = {
      start: fraction(event, image.current),
      px,
      last: px,
      moved: false,
      pan: middle || tool === "hand",
    };
    if (middle) event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
  }

  function onPointerMove(event: React.PointerEvent<HTMLDivElement>): void {
    const current = gesture.current;
    if (!current || !image.current) return;
    const far = Math.abs(event.clientX - current.px.x) > DRAG_PX || Math.abs(event.clientY - current.px.y) > DRAG_PX;
    if (!current.moved && !far) return;
    current.moved = true;
    if (current.pan) {
      setPanning(true);
      viewport.panBy(event.clientX - current.last.x, event.clientY - current.last.y);
      current.last = { x: event.clientX, y: event.clientY };
      return;
    }
    setDrawing(regionFrom(current.start, fraction(event, image.current)));
  }

  function onPointerUp(event: React.PointerEvent<HTMLDivElement>): void {
    const current = gesture.current;
    gesture.current = null;
    setPanning(false);
    if (!current || !image.current) return;
    if (!current.moved) {
      if (event.button === 0) onTap?.(fraction(event, image.current));
      return;
    }
    swallowClick.current = true;
    if (current.pan) return;
    setDrawing(null);
    onDraw?.(regionFrom(current.start, fraction(event, image.current)));
  }

  const ready = viewport.view !== null && viewport.size !== null;
  const canvas = useRef<HTMLDivElement | null>(null);
  useLayoutEffect(() => {
    viewport.parts({ canvas: canvas.current, image: image.current });
    viewport.paint();
  });
  useLayoutEffect(() => {
    if (!previous) return;
    if (failed) {
      clearPrevious(null);
      return;
    }
    if (!ready || !image.current || !outgoing.current) return;
    if (!motion) {
      clearPrevious(null);
      return;
    }
    const timing = { duration: MOTION_DURATIONS.control };
    const enter = runCompositorAnimation(image.current, [{ opacity: 0 }, { opacity: 1 }],
      { ...timing, easing: MOTION_EASING.out });
    const exit = runCompositorAnimation(outgoing.current, [{ opacity: 1 }, { opacity: 0 }],
      { ...timing, easing: MOTION_EASING.in, fill: "both" });
    let live = true;
    void Promise.all([enter.finished, exit.finished]).then(() => {
      if (live) clearPrevious(null);
    });
    return () => {
      live = false;
      enter.cancel();
      exit.cancel();
    };
  }, [frame, previous, ready, failed, motion, clearPrevious]);

  return (
    <div
      className="mv-stage mv-port"
      ref={viewport.stageRef}
      tabIndex={0}
      aria-label={title}
      data-tool={panning ? "panning" : tool}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={() => {
        gesture.current = null;
        setDrawing(null);
        setPanning(false);
      }}
      onDoubleClick={(event) => {
        const stage = viewport.stage();
        if (stage) viewport.toggleAt(stagePoint(event, stage));
      }}
    >
      {previous && !failed ? (
        <img
          key={previous.id}
          ref={outgoing}
          className="mv-image mv-outgoing"
          src={previous.src}
          alt=""
          aria-hidden="true"
          data-ready="true"
          draggable={false}
        />
      ) : null}
      {note && (!previous || failed) ? note : null}
      {!note ? (
        <img
          key={frame}
          ref={image}
          className="mv-image"
          src={src}
          alt={title}
          draggable={false}
          data-ready={ready ? "true" : "false"}
          onLoad={(event) => {
            viewport.onImageLoad(event.currentTarget);
            onLoad?.();
          }}
          onError={onError}
        />
      ) : null}
      {!note ? (
        <div key={`marks-${frame}`} className="mv-canvas" ref={canvas} data-ready={ready ? "true" : "false"}>
          {children}
          {drawing ? <span className="cm-area drawing" style={areaStyle(drawing)} /> : null}
        </div>
      ) : null}
    </div>
  );
}
