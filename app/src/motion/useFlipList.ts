import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { canAnimate, runCompositorAnimation, type MotionHandle } from "./engine";
import { useMotionEnabled } from "./MotionProvider";
import { MOTION_EASING, REST, type CompositorKeyframe } from "./tokens";

export const FLIP_DURATION_MS = 300;
export const FLIP_MIN_DELTA_PX = 2;
export const FLIP_MAX_DELTA_PX = 1200;
export const FLIP_ARRIVAL_MS = 900;

export const FLIP_LEAVE_MS = 220;

export const FLIP_PROMOTED_ATTR = "data-flip-promoted";
export const FLIP_ARRIVAL_ATTR = "data-just-promoted";
export const FLIP_LEAVING_ATTR = "data-flip-leaving";

export const FLIP_LEAVE_KEYFRAMES: readonly CompositorKeyframe[] = [
  { opacity: 1 },
  { opacity: 0 },
];

export interface FlipListOptions {
  selector?: string;
  attr?: string;
  promotedId?: string | null;
  updatedId?: string | null;
  leavingId?: string | null;
  onLeft?: (key: string) => void;
  landedId?: string | null;
}

export function flipDelta(previousTop: number, nextTop: number): number {
  const delta = previousTop - nextTop;
  if (!(Math.abs(delta) >= FLIP_MIN_DELTA_PX)) return 0;
  return Math.max(-FLIP_MAX_DELTA_PX, Math.min(FLIP_MAX_DELTA_PX, delta));
}

export function flipKeyframes(deltaY: number): CompositorKeyframe[] {
  return [{ transform: `translate3d(0, ${deltaY}px, 0)` }, { transform: REST }];
}

export function risenKeys(previous: readonly string[], next: readonly string[]): Set<string> {
  const kept = new Set(next);
  const was = new Map(previous.filter((key) => kept.has(key)).map((key, at) => [key, at] as const));
  const risen = new Set<string>();
  let at = 0;
  for (const key of next) {
    const before = was.get(key);
    if (before === undefined) continue;
    if (at < before) risen.add(key);
    at += 1;
  }
  return risen;
}

function measureTops(container: HTMLElement, selector: string, attr: string): Map<string, number> {
  const tops = new Map<string, number>();
  for (const el of container.querySelectorAll<HTMLElement>(selector)) {
    const key = el.getAttribute(attr);
    if (key !== null && !tops.has(key)) tops.set(key, el.getBoundingClientRect().top);
  }
  return tops;
}

export function useFlipList(
  containerRef: RefObject<HTMLElement | null>,
  keys: readonly string[],
  scopeKey: string,
  options: FlipListOptions = {},
): void {
  const {
    selector = "li[data-thread]",
    attr = "data-thread",
    promotedId = null,
    updatedId = null,
    leavingId = null,
    onLeft,
    landedId = null,
  } = options;
  const enabled = useMotionEnabled();
  const committed = useRef<{ scopeKey: string; signature: string; keys: readonly string[] } | null>(null);
  const runs = useRef(new Map<HTMLElement, MotionHandle>());
  const lifted = useRef(new Set<HTMLElement>());
  const arrival = useRef<{ el: HTMLElement; timer: ReturnType<typeof setTimeout> } | null>(null);
  const departed = useRef<string | null>(null);
  const landedAt = useRef<string | null>(null);
  const left = useRef(onLeft);
  left.current = onLeft;
  const signature = keys.join("\u0000");

  const shown = committed.current;
  const changed = shown !== null && shown.scopeKey === scopeKey && shown.signature !== signature;
  const risen = changed ? risenKeys(shown.keys, keys) : null;
  const gone = departed.current;
  const closing = changed && gone !== null && shown.keys.includes(gone) && !keys.includes(gone);
  const moved = Boolean(risen?.size) || closing;
  const from = moved && enabled ? containerRef.current : null;
  const first = from ? measureTops(from, selector, attr) : null;

  const lower = () => {
    for (const el of lifted.current) el.removeAttribute(FLIP_PROMOTED_ATTR);
    lifted.current.clear();
  };
  const cancelRuns = () => {
    for (const handle of runs.current.values()) handle.cancel();
    runs.current.clear();
    lower();
  };
  const clearArrival = () => {
    if (!arrival.current) return;
    clearTimeout(arrival.current.timer);
    arrival.current.el.removeAttribute(FLIP_ARRIVAL_ATTR);
    arrival.current = null;
  };
  const markArrival = (el: HTMLElement) => {
    clearArrival();
    el.setAttribute(FLIP_ARRIVAL_ATTR, "true");
    arrival.current = {
      el,
      timer: setTimeout(() => {
        el.removeAttribute(FLIP_ARRIVAL_ATTR);
        if (arrival.current?.el === el) arrival.current = null;
      }, FLIP_ARRIVAL_MS),
    };
  };
  const find = (key: string): HTMLElement | undefined =>
    [...(containerRef.current?.querySelectorAll<HTMLElement>(selector) ?? [])].find(
      (item) => item.getAttribute(attr) === key,
    );

  useLayoutEffect(() => {
    committed.current = { scopeKey, signature, keys };
    cancelRuns();
    if (departed.current !== null && !keys.includes(departed.current)) departed.current = null;
    const container = containerRef.current;
    if (!container || !moved) return;
    const all = [...container.querySelectorAll<HTMLElement>(selector)];

    const answered =
      promotedId !== null && risen?.has(promotedId)
        ? all.find((item) => item.getAttribute(attr) === promotedId)
        : undefined;
    if (answered) {
      if (answered.getBoundingClientRect().top < Math.max(0, container.getBoundingClientRect().top)) {
        answered.scrollIntoView?.({ block: "nearest", behavior: "instant" });
      }
      markArrival(answered);
    }

    if (!enabled || !first) return;
    const items: { el: HTMLElement; key: string; deltaY: number }[] = [];
    for (const el of all) {
      const key = el.getAttribute(attr);
      const previousTop = key === null ? undefined : first.get(key);
      if (key === null || key === leavingId || previousTop === undefined) continue;
      items.push({ el, key, deltaY: flipDelta(previousTop, el.getBoundingClientRect().top) });
    }
    for (const { el, deltaY } of items) {
      if (deltaY === 0 || !canAnimate(el)) continue;
      const handle = runCompositorAnimation(el, flipKeyframes(deltaY), {
        duration: FLIP_DURATION_MS,
        easing: MOTION_EASING.inOut,
        enabled,
      });
      runs.current.set(el, handle);
      void handle.finished.then(() => {
        if (runs.current.get(el) !== handle) return;
        runs.current.delete(el);
        if (runs.current.size === 0) lower();
      });
    }
    if (runs.current.size === 0) return;
    for (const { el, key } of items) {
      if (!risen?.has(key)) continue;
      el.setAttribute(FLIP_PROMOTED_ATTR, "true");
      lifted.current.add(el);
    }
  }, [signature, scopeKey]);

  useLayoutEffect(() => {
    if (!updatedId) return;
    const el = find(updatedId);
    if (el && arrival.current?.el !== el) markArrival(el);
  }, [updatedId, scopeKey]);

  useLayoutEffect(() => {
    if (leavingId === null) return;
    let settled = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const done = () => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      left.current?.(leavingId);
    };
    const el = find(leavingId);
    if (!el || !enabled || !canAnimate(el)) {
      done();
      return;
    }
    departed.current = leavingId;
    el.setAttribute(FLIP_LEAVING_ATTR, "true");
    const handle = runCompositorAnimation(el, FLIP_LEAVE_KEYFRAMES, {
      duration: FLIP_LEAVE_MS,
      easing: MOTION_EASING.inOut,
      enabled,
      fill: "both",
    });
    void handle.finished.then(done);
    timer = setTimeout(done, FLIP_LEAVE_MS * 2);
    return () => {
      settled = true;
      clearTimeout(timer);
      handle.cancel();
      el.removeAttribute(FLIP_LEAVING_ATTR);
    };
  }, [leavingId, scopeKey, enabled]);

  useLayoutEffect(() => {
    if (landedId === null) {
      landedAt.current = null;
      return;
    }
    const mark = `${scopeKey}\u0000${landedId}`;
    if (landedAt.current === mark) return;
    const el = find(landedId);
    if (!el) return;
    landedAt.current = mark;
    el.scrollIntoView?.({ block: "nearest", behavior: "instant" });
    markArrival(el);
  }, [landedId, scopeKey, signature]);

  useEffect(() => {
    if (!enabled) cancelRuns();
  }, [enabled]);

  useEffect(
    () => () => {
      cancelRuns();
      clearArrival();
    },
    [],
  );
}
