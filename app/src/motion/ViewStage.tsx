import { useLayoutEffect, useRef, type ReactNode, type RefObject } from "react";
import { runCompositorAnimation } from "./engine";
import type { TransitionKind } from "./grammar";
import { useMotion } from "./MotionProvider";
import { PRESETS, phaseTiming } from "./tokens";

interface ViewStageProps {
  transitionKey: string;
  kind: TransitionKind;
  className?: string;
  appear?: boolean;
  children: ReactNode;
}

export function ViewStage({ transitionKey, kind, className, appear = false, children }: ViewStageProps) {
  const ref = useRef<HTMLDivElement | null>(null);
  useStageEntry(ref, transitionKey, kind, appear);
  return (
    <div ref={ref} className={className ? `m-stage ${className}` : "m-stage"}>
      {children}
    </div>
  );
}

export function useStageEntry(
  ref: RefObject<HTMLElement | null>,
  transitionKey: string,
  kind: TransitionKind,
  appear = false,
) {
  const { enabled, beginTransition } = useMotion();
  const shownKey = useRef<string | null>(appear ? null : transitionKey);

  useLayoutEffect(() => {
    if (shownKey.current === transitionKey) return;
    shownKey.current = transitionKey;
    const el = ref.current;
    if (!el) return;
    if (kind === "none" || !enabled) {
      return;
    }
    const phase = PRESETS[kind].enter;
    const end = beginTransition();
    const run = runCompositorAnimation(el, phase.keyframes, { ...phaseTiming(phase), enabled });
    void run.finished.then(end);
    return run.cancel;
  }, [ref, transitionKey, kind, enabled, beginTransition]);
}
