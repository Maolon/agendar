import { useCallback, useEffect, useRef, useState, type RefObject } from "react";
import { nextLimit, nextStep, remaining } from "../state/pagination";
import { scrollParent } from "./useNearViewport";

export const SENTINEL_MARGIN = "400px";

interface Options {
  page: number;
  total: number;
  resetKey: string;
  initial?: number;
  need?: number;
}

export interface InfiniteLimit {
  limit: number;
  more: number;
  step: number;
  loadMore: () => void;
  reset: () => void;
}

export function useInfiniteLimit({ page, total, resetKey, initial = page, need = 0 }: Options): InfiniteLimit {
  const [state, setState] = useState(() => ({ key: resetKey, limit: Math.max(initial, need) }));
  let limit = state.limit;
  if (state.key !== resetKey) {
    limit = Math.max(initial, need);
    setState({ key: resetKey, limit });
  } else if (need > limit) {
    limit = need;
    setState({ key: resetKey, limit });
  }
  const loadMore = useCallback(
    () => setState((current) => ({ ...current, limit: nextLimit(current.limit, page, total) })),
    [page, total],
  );
  const reset = useCallback(() => setState((current) => ({ ...current, limit: initial })), [initial]);
  return { limit, more: remaining(total, limit), step: nextStep(total, limit, page), loadMore, reset };
}

function counts(entry: IntersectionObserverEntry): boolean {
  return entry.isIntersecting && !(entry.rootBounds && entry.rootBounds.height === 0);
}

export function useSentinel(
  ref: RefObject<Element | null>,
  active: boolean,
  onEnter: () => void,
  token: unknown,
  rootMargin = SENTINEL_MARGIN,
): void {
  const enter = useRef(onEnter);
  enter.current = onEnter;
  useEffect(() => {
    const node = ref.current;
    if (!active || !node || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some(counts)) enter.current();
      },
      { root: scrollParent(node), rootMargin },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [ref, active, token, rootMargin]);
}
