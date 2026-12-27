import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
} from "react";
import { useElementWidth } from "./useElementWidth";

export const DRAWER_MIN = 360;
export const DRAWER_MAX = 840;
export const DRAWER_KEEP = 320;
export const DRAWER_STEP = 16;
export const DRAWER_KEY = "agendar.threadDrawer.width";

export function drawerMax(containerWidth: number): number {
  return Math.max(DRAWER_MIN, Math.min(DRAWER_MAX, containerWidth - DRAWER_KEEP));
}

export function clampDrawer(width: number, containerWidth: number): number {
  return Math.round(Math.min(drawerMax(containerWidth), Math.max(DRAWER_MIN, width)));
}

export function drawerDefault(containerWidth: number): number {
  return clampDrawer(Math.min(560, Math.max(460, containerWidth * 0.42)), containerWidth);
}

function storedWidth(): number | null {
  try {
    const value = Number(window.localStorage.getItem(DRAWER_KEY));
    return Number.isFinite(value) && value > 0 ? value : null;
  } catch {
    return null;
  }
}

function storeWidth(width: number | null): void {
  try {
    if (width === null) window.localStorage.removeItem(DRAWER_KEY);
    else window.localStorage.setItem(DRAWER_KEY, String(width));
  } catch {
  }
}

export interface PaneGripProps {
  role: "separator";
  "aria-orientation": "vertical";
  "aria-valuemin": number;
  "aria-valuemax": number;
  "aria-valuenow": number;
  tabIndex: number;
  onPointerDown: (event: ReactPointerEvent<HTMLElement>) => void;
  onPointerMove: (event: ReactPointerEvent<HTMLElement>) => void;
  onPointerUp: (event: ReactPointerEvent<HTMLElement>) => void;
  onPointerCancel: (event: ReactPointerEvent<HTMLElement>) => void;
  onDoubleClick: () => void;
  onKeyDown: (event: ReactKeyboardEvent<HTMLElement>) => void;
}

export function useResizablePane(container: RefObject<HTMLElement | null>, fallbackWidth = 1200) {
  const [stored, setStored] = useState<number | null>(storedWidth);
  const [dragging, setDragging] = useState(false);
  const containerWidth = useElementWidth(container, fallbackWidth);
  const active = useRef(false);
  const width = stored === null ? null : clampDrawer(stored, containerWidth);
  const shown = width ?? drawerDefault(containerWidth);

  useEffect(() => storeWidth(stored), [stored]);

  function set(next: number | null): void {
    setStored(next === null ? null : clampDrawer(next, containerWidth));
  }
  function finish(event: ReactPointerEvent<HTMLElement>): void {
    if (!active.current) return;
    active.current = false;
    setDragging(false);
    if (event.currentTarget.hasPointerCapture?.(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
  }

  const grip: PaneGripProps = {
    role: "separator",
    "aria-orientation": "vertical",
    "aria-valuemin": DRAWER_MIN,
    "aria-valuemax": drawerMax(containerWidth),
    "aria-valuenow": shown,
    tabIndex: 0,
    onPointerDown: (event) => {
      if (event.button !== 0) return;
      event.preventDefault();
      active.current = true;
      setDragging(true);
      event.currentTarget.setPointerCapture?.(event.pointerId);
    },
    onPointerMove: (event) => {
      if (!active.current) return;
      const right = container.current?.getBoundingClientRect().right ?? 0;
      set(right - event.clientX);
    },
    onPointerUp: finish,
    onPointerCancel: finish,
    onDoubleClick: () => set(null),
    onKeyDown: (event) => {
      if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
      event.preventDefault();
      set(shown + (event.key === "ArrowLeft" ? DRAWER_STEP : -DRAWER_STEP));
    },
  };
  return { width, dragging, grip };
}
