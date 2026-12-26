import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { canAnimate, runCompositorAnimation, type MotionHandle } from "./engine";
import { useMotion } from "./MotionProvider";
import { MOTION_DURATIONS, MOTION_EASING, type CompositorKeyframe } from "./tokens";

export interface SlotRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export type IndicatorVariant = "pill" | "underline";

export const UNDERLINE_PX = 2;

const ITEM = '[role="tab"], button';

function isActive(el: Element): boolean {
  return el.getAttribute("aria-selected") === "true" || el.getAttribute("aria-pressed") === "true";
}

function items(container: HTMLElement, indicator: HTMLElement | null): HTMLElement[] {
  return Array.from(container.children).filter(
    (child): child is HTMLElement => child !== indicator && child instanceof HTMLElement && child.matches(ITEM),
  );
}

function rectIn(container: HTMLElement, el: HTMLElement): SlotRect {
  const inside = el.offsetParent === container;
  return {
    left: el.offsetLeft - (inside ? 0 : container.offsetLeft),
    top: el.offsetTop - (inside ? 0 : container.offsetTop),
    width: el.offsetWidth,
    height: el.offsetHeight,
  };
}

export function indicatorBox(slot: SlotRect, variant: IndicatorVariant): SlotRect {
  if (variant === "pill") return slot;
  return { left: slot.left, top: slot.top + slot.height - UNDERLINE_PX, width: slot.width, height: UNDERLINE_PX };
}

export function slideKeyframes(from: SlotRect, to: SlotRect): CompositorKeyframe[] {
  const scale = to.width > 0 ? from.width / to.width : 1;
  return [
    { opacity: 1, transform: `translate3d(${from.left}px, ${from.top}px, 0) scaleX(${scale})` },
    { opacity: 1, transform: `translate3d(${to.left}px, ${to.top}px, 0) scaleX(1)` },
  ];
}

interface SlidingIndicatorOptions {
  containerRef: RefObject<HTMLElement | null>;
  activeKey: string;
  enabled?: boolean;
  variant?: IndicatorVariant;
}

export function useSlidingIndicator({
  containerRef,
  activeKey,
  enabled,
  variant = "pill",
}: SlidingIndicatorOptions): RefObject<HTMLSpanElement | null> {
  const motion = useMotion();
  const allowed = enabled ?? motion.enabled;
  const indicatorRef = useRef<HTMLSpanElement | null>(null);
  const shownIndex = useRef<number | null>(null);
  const run = useRef<MotionHandle | null>(null);

  useLayoutEffect(() => {
    const container = containerRef.current;
    const indicator = indicatorRef.current;
    if (!container || !indicator) return;
    const list = items(container, indicator);
    const next = list.findIndex(isActive);
    const previous = shownIndex.current;
    shownIndex.current = next >= 0 ? next : null;
    if (next < 0 || !allowed || !canAnimate(indicator)) {
      run.current?.cancel();
      run.current = null;
      delete container.dataset.sliding;
      return;
    }
    if (previous === null || previous === next) return;
    const fromItem = list[previous];
    const toItem = list[next];
    if (!fromItem || !toItem) return;
    let from = indicatorBox(rectIn(container, fromItem), variant);
    if (run.current) {
      const box = indicator.getBoundingClientRect();
      const track = container.getBoundingClientRect();
      if (box.width > 0) {
        from = {
          left: box.left - track.left - container.clientLeft + container.scrollLeft,
          top: box.top - track.top - container.clientTop + container.scrollTop,
          width: box.width,
          height: box.height,
        };
      }
    }
    const to = indicatorBox(rectIn(container, toItem), variant);
    if (to.width <= 0) return;
    indicator.style.width = `${to.width}px`;
    indicator.style.height = `${to.height}px`;
    container.dataset.sliding = "true";
    const handle = runCompositorAnimation(indicator, slideKeyframes(from, to), {
      duration: MOTION_DURATIONS.control,
      easing: MOTION_EASING.inOut,
      enabled: allowed,
    });
    run.current = handle;
    void handle.finished.then(() => {
      if (run.current !== handle) return;
      run.current = null;
      delete container.dataset.sliding;
    });
  }, [activeKey, allowed, variant]);

  useEffect(() => () => run.current?.cancel(), []);

  return indicatorRef;
}
