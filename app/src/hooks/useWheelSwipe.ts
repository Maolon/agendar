import { useEffect, useRef, type RefObject } from "react";
import { createSwipeNav, type SwipeNav } from "../state/swipeNav";

export function useSwipeNav(): SwipeNav {
  const nav = useRef<SwipeNav | null>(null);
  nav.current ??= createSwipeNav();
  return nav.current;
}

export interface WheelSwipe {
  enabled: boolean;
  canStep: (step: 1 | -1) => boolean;
  onStep: (step: 1 | -1) => void;
  accepts?: (event: WheelEvent) => boolean;
}

export function useWheelSwipe(target: RefObject<HTMLElement | null>, nav: SwipeNav, swipe: WheelSwipe): void {
  const latest = useRef(swipe);
  latest.current = swipe;
  const enabled = swipe.enabled;
  useEffect(() => {
    const node = target.current;
    if (!node || !enabled) return;
    const onWheel = (event: WheelEvent) => {
      const current = latest.current;
      if (current.accepts && !current.accepts(event)) return;
      const result = nav.feed(event, current.canStep);
      if (result.consumed) event.preventDefault();
      if (result.step) current.onStep(result.step);
    };
    node.addEventListener("wheel", onWheel, { passive: false });
    return () => node.removeEventListener("wheel", onWheel);
  }, [target, nav, enabled]);
}
