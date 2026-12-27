import { useEffect, useState, type RefObject } from "react";

export const NEAR_MARGIN = "300px";

export function scrollParent(node: Element): Element | null {
  if (typeof getComputedStyle !== "function") return null;
  for (let at = node.parentElement; at && at !== document.body && at !== document.documentElement; at = at.parentElement) {
    const { overflowY } = getComputedStyle(at);
    if (overflowY === "auto" || overflowY === "scroll" || overflowY === "overlay") return at;
  }
  return null;
}

export function useNearViewport(
  ref: RefObject<Element | null>,
  options: { rootMargin?: string; enabled?: boolean } = {},
): boolean {
  const { rootMargin = NEAR_MARGIN, enabled = true } = options;
  const supported = typeof IntersectionObserver !== "undefined";
  const [near, setNear] = useState(false);
  const watching = enabled && supported && !near;

  useEffect(() => {
    if (!watching) return;
    const node = ref.current;
    if (!node) {
      setNear(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (!entries.some((entry) => entry.isIntersecting)) return;
        observer.disconnect();
        setNear(true);
      },
      { root: scrollParent(node), rootMargin },
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [watching, rootMargin, ref]);

  return !watching;
}
