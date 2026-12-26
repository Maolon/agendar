import { useLayoutEffect, useRef, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { skipPaneFade } from "./crossfade";
import { canAnimate, currentFrame, runCompositorAnimation, type MotionHandle } from "./engine";
import { useMotion } from "./MotionProvider";
import { MOTION_DURATIONS, MOTION_EASING, PRESETS, REST_SCALED, phaseTiming } from "./tokens";

const parts = [
  ".phead > .av, .chan-lead > .av, .at-bar-lead > .av",
  ".phead h2, .chan-lead > .chan-title, .at-bar-lead > .chan-title",
  '[data-project-tab="radar"]',
  '[data-project-tab="threads"]',
  '[data-project-tab="agents"]',
  '[data-project-tab="resources"]',
];

function measure(stage: HTMLElement) {
  return parts.map((selector) => {
    const element = stage.querySelector<HTMLElement>(selector);
    if (!element) return null;
    const box = element.getBoundingClientRect();
    return box.width && box.height ? { element, box } : null;
  });
}

const bodySelector = ".chan-body, .at-body, .pradar > :not(.phead, .ptabs)";

export function useProjectTabChange<T extends string>(tab: T, change: (next: T) => void) {
  const { enabled } = useMotion();
  const pending = useRef<MotionHandle[]>([]);
  function cancel() {
    const runs = pending.current;
    pending.current = [];
    runs.forEach((run) => run.cancel());
  }
  useLayoutEffect(() => cancel, [tab]);

  return (button: HTMLElement, next: T) => {
    const interrupted = pending.current.length > 0;
    cancel();
    if (next === tab) return;
    skipPaneFade();
    const stage = button.closest(".tab-stage");
    if (!stage || !enabled || !canAnimate(button) || interrupted || document.hidden) {
      change(next);
      return;
    }
    const bodies = [...stage.querySelectorAll<HTMLElement>(bodySelector)];
    const runs = bodies.map((el) => runCompositorAnimation(el, [
      { opacity: currentFrame(el)?.opacity ?? 1 },
      { opacity: 0 },
    ], { duration: MOTION_DURATIONS.micro / 2, easing: MOTION_EASING.in, fill: "both" }));
    pending.current = runs;
    void Promise.all(runs.map((run) => run.finished)).then(() => {
      if (pending.current !== runs) return;
      if (button.isConnected) flushSync(() => change(next));
      cancel();
    });
  };
}

export function ProjectStage({ tab, children }: { tab: string; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const shown = useRef(tab);
  const { enabled, beginTransition } = useMotion();
  const first = enabled && shown.current !== tab && ref.current ? measure(ref.current) : null;

  useLayoutEffect(() => {
    shown.current = tab;
    const stage = ref.current;
    if (!first || !stage) return;
    const last = measure(stage);
    const runs: MotionHandle[] = [];
    last.forEach((target, index) => {
      const source = first[index];
      if (!source || !target) return;
      const a = source.box;
      const b = target.box;
      const dx = a.left - b.left;
      const dy = index < 2 ? a.top - b.top : (a.top + a.height / 2) - (b.top + b.height / 2);
      const ratio = a.height / b.height;
      const scale = index < 2 && ratio > 0.5 && ratio < 2 ? ratio : 1;
      if (!dx && !dy && scale === 1) return;
      runs.push(runCompositorAnimation(target.element, [
        { transform: `translate3d(${dx}px, ${dy}px, 0) scale(${scale})` },
        { transform: REST_SCALED },
      ], { duration: MOTION_DURATIONS.surface, easing: MOTION_EASING.inOut }));
    });

    const phase = PRESETS.tab.enter;
    for (const body of stage.querySelectorAll<HTMLElement>(bodySelector)) {
      runs.push(runCompositorAnimation(body, phase.keyframes, phaseTiming(phase)));
    }
    const end = beginTransition();
    void Promise.all(runs.map((run) => run.finished)).then(end);
    return () => runs.forEach((run) => run.cancel());
  }, [tab, enabled, beginTransition]);

  return <div ref={ref} className="m-stage tab-stage">{children}</div>;
}
