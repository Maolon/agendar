import {
  createContext,
  createElement,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import {
  canAnimate,
  composeKeyframes,
  currentFrame,
  restingTransform,
  runCompositorAnimation,
  type MotionHandle,
} from "./engine";
import { useMotion } from "./MotionProvider";
import { BACKDROP, PRESETS, phaseTiming, type CompositorKeyframe, type MotionPhase } from "./tokens";

export type SurfacePreset = "drawer" | "panel" | "popover" | "toast" | "modal";

const PortalPresenceContext = createContext(false);

export function useInsidePortalPresence(): boolean {
  return useContext(PortalPresenceContext);
}

export function OverlayPortal({ children }: { children: ReactNode }) {
  const inside = useInsidePortalPresence();
  const content = <PortalPresenceContext.Provider value={false}>{children}</PortalPresenceContext.Provider>;
  if (inside || typeof document === "undefined") return content;
  return createPortal(content, document.body);
}

interface PresenceSurfaceProps {
  open: boolean;
  preset: SurfacePreset;
  className?: string;
  backdropClassName?: string;
  panelSelector?: string;
  as?: "div" | "span";
  portal?: boolean;
  children: ReactNode;
}

type Phase = "open" | "exiting" | "closed";

const EXIT_GRACE_MS = 120;

interface Run {
  timing?: MotionPhase;
  from?: CompositorKeyframe | null;
  fill?: FillMode;
}

function animate(el: HTMLElement, phase: MotionPhase, enabled: boolean, run: Run = {}): MotionHandle {
  const from = run.from === undefined ? currentFrame(el) : run.from;
  const base = restingTransform(el);
  const frames = composeKeyframes(phase.keyframes, base);
  const keyframes = from ? [from, frames[frames.length - 1]!] : frames;
  return runCompositorAnimation(el, keyframes, { ...phaseTiming(run.timing ?? phase), enabled, fill: run.fill });
}

export function PresenceSurface({
  open,
  preset,
  className,
  backdropClassName,
  panelSelector,
  as = "div",
  portal = false,
  children,
}: PresenceSurfaceProps) {
  const { enabled } = useMotion();
  const animated = enabled && canAnimate();
  const [phase, setPhase] = useState<Phase>(open ? "open" : "closed");
  const last = useRef<ReactNode>(null);
  if (open) last.current = children;

  let shown: Phase = phase;
  if (open) shown = "open";
  else if (phase === "open") shown = animated ? "exiting" : "closed";
  else if (phase === "exiting" && !animated) shown = "closed";
  if (shown !== phase) setPhase(shown);

  const wrap = useRef<HTMLElement | null>(null);
  const committed = useRef<Phase>(shown);
  const runs = useRef<MotionHandle[]>([]);
  const grace = useRef<ReturnType<typeof setTimeout> | null>(null);

  useLayoutEffect(() => {
    const before = committed.current;
    committed.current = shown;
    if (before === shown) {
      if (!animated) {
        for (const run of runs.current) run.cancel();
        runs.current = [];
      }
      return;
    }
    if (grace.current) {
      clearTimeout(grace.current);
      grace.current = null;
    }
    if (shown === "closed") {
      for (const run of runs.current) run.cancel();
      runs.current = [];
      return;
    }
    const root = wrap.current;
    const backdrop = backdropClassName ? (root?.firstElementChild as HTMLElement | null) : null;
    const first = (backdrop ? backdrop.nextElementSibling : root?.firstElementChild) as HTMLElement | null;
    let surface = first;
    let fade: HTMLElement | null = backdrop;
    if (first && panelSelector) {
      const panel = first.matches(panelSelector) ? first : first.querySelector<HTMLElement>(panelSelector);
      if (panel && panel !== first) {
        surface = panel;
        fade = first;
      }
    }
    const spec = PRESETS[preset];
    if (shown === "open") {
      const surfaceFrom = surface ? currentFrame(surface) : null;
      const fadeFrom = fade ? currentFrame(fade) : null;
      for (const run of runs.current) run.cancel();
      runs.current = [
        ...(surface ? [animate(surface, spec.enter, animated, { from: surfaceFrom })] : []),
        ...(fade ? [animate(fade, BACKDROP.enter, animated, { timing: spec.enter, from: fadeFrom })] : []),
      ];
      return;
    }
    const exit = spec.exit ?? spec.enter;
    const finish = () => setPhase((current) => (current === "exiting" ? "closed" : current));
    if (!surface) {
      finish();
      return;
    }
    const main = animate(surface, exit, animated, { fill: "both" });
    runs.current = [main, ...(fade ? [animate(fade, BACKDROP.exit!, animated, { timing: exit, fill: "both" })] : [])];
    void main.finished.then((completed) => {
      if (completed) finish();
    });
    grace.current = setTimeout(finish, phaseTiming(exit).duration + EXIT_GRACE_MS);
  }, [shown, preset, backdropClassName, panelSelector, animated]);

  useEffect(
    () => () => {
      if (grace.current) clearTimeout(grace.current);
      for (const run of runs.current) run.cancel();
    },
    [],
  );

  const content = shown === "open" ? children : shown === "exiting" ? last.current : null;
  if (content === null || content === undefined || content === false) return null;
  const element = createElement(
    as,
    {
      ref: wrap,
      className: className ? `m-presence ${className}` : "m-presence",
      "data-presence": shown,
      ...(shown === "exiting" ? { inert: true, "aria-hidden": true } : {}),
    },
    backdropClassName ? <div className={backdropClassName} aria-hidden="true" /> : null,
    content,
  );
  if (!portal || typeof document === "undefined") return element;
  return createPortal(<PortalPresenceContext.Provider value>{element}</PortalPresenceContext.Provider>, document.body);
}
