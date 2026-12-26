import type { CompositorKeyframe } from "./tokens";

export interface MotionHandle {
  cancel: () => void;
  finished: Promise<boolean>;
}

export interface CompositorOptions {
  duration: number;
  easing?: string;
  delay?: number;
  enabled?: boolean;
  fill?: FillMode;
}

const ALLOWED_KEYS = new Set(["transform", "opacity", "offset", "easing", "composite"]);
export const WILL_CHANGE = "transform, opacity";
const running = new WeakMap<Element, MotionHandle>();
const held = new WeakMap<Element, MotionHandle>();

export function assertCompositorKeyframes(keyframes: readonly CompositorKeyframe[]): void {
  for (const frame of keyframes) {
    for (const key of Object.keys(frame)) {
      if (!ALLOWED_KEYS.has(key)) {
        throw new TypeError(`Motion keyframes may only animate transform and opacity, not "${key}".`);
      }
    }
  }
}

export function canAnimate(el?: Element | null): boolean {
  if (el) return typeof (el as Partial<Element>).animate === "function";
  return typeof Element !== "undefined" && typeof Element.prototype.animate === "function";
}

export function isAnimating(el: Element): boolean {
  return running.has(el);
}

export function cancelCompositorAnimation(el: Element): void {
  running.get(el)?.cancel();
  held.get(el)?.cancel();
}

const SKIPPED: MotionHandle = { cancel: () => undefined, finished: Promise.resolve(false) };

export function runCompositorAnimation(
  el: HTMLElement,
  keyframes: readonly CompositorKeyframe[],
  options: CompositorOptions,
): MotionHandle {
  assertCompositorKeyframes(keyframes);
  cancelCompositorAnimation(el);
  if (options.enabled === false || !canAnimate(el) || !(options.duration > 0)) return SKIPPED;

  let settle!: (completed: boolean) => void;
  const finished = new Promise<boolean>((resolve) => {
    settle = resolve;
  });
  let settled = false;
  let released = false;
  let animation: Animation | null = null;
  const fill = options.fill ?? "backwards";
  const holds = fill === "both" || fill === "forwards";
  const done = (completed: boolean) => {
    if (settled) return;
    settled = true;
    if (running.get(el) === handle) running.delete(el);
    if (completed && holds && !released) held.set(el, handle);
    el.style.willChange = "";
    settle(completed);
  };
  const handle: MotionHandle = {
    cancel: () => {
      try {
        if (!released) {
          released = true;
          if (held.get(el) === handle) held.delete(el);
          animation?.cancel();
        }
      } finally {
        done(false);
      }
    },
    finished,
  };

  el.style.willChange = WILL_CHANGE;
  running.set(el, handle);
  try {
    animation = el.animate(keyframes as Keyframe[], {
      duration: options.duration,
      easing: options.easing ?? "linear",
      delay: options.delay ?? 0,
      fill,
    });
  } catch {
    done(false);
    return handle;
  }
  animation.onfinish = () => done(true);
  animation.oncancel = () => done(false);
  return handle;
}

const resting = new WeakMap<Element, string>();

export function restingTransform(el: HTMLElement): string {
  if (isAnimating(el)) return resting.get(el) ?? "";
  if (typeof getComputedStyle !== "function") return "";
  const value = getComputedStyle(el).transform;
  const base = value && value !== "none" ? value : "";
  resting.set(el, base);
  return base;
}

export function currentFrame(el: HTMLElement): CompositorKeyframe | null {
  if (!isAnimating(el) || typeof getComputedStyle !== "function") return null;
  const style = getComputedStyle(el);
  const opacity = Number.parseFloat(style.opacity);
  return {
    opacity: Number.isFinite(opacity) ? opacity : 1,
    transform: style.transform && style.transform !== "" ? style.transform : "none",
  };
}

export function composeKeyframes(
  keyframes: readonly CompositorKeyframe[],
  base: string,
): readonly CompositorKeyframe[] {
  if (!base || base === "none") return keyframes;
  return keyframes.map((frame) =>
    frame.transform === undefined
      ? frame
      : { ...frame, transform: frame.transform === "none" ? base : `${base} ${frame.transform}` },
  );
}
