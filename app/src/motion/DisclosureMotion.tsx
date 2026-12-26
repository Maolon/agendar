import {
  createElement,
  useEffect,
  useLayoutEffect,
  useRef,
  type HTMLAttributes,
  type ReactNode,
} from "react";
import { runCompositorAnimation, type MotionHandle } from "./engine";
import { useMotion } from "./MotionProvider";
import { PRESETS, phaseTiming } from "./tokens";

interface DisclosureMotionProps extends Omit<HTMLAttributes<HTMLElement>, "hidden" | "children"> {
  open: boolean;
  mode?: "hidden" | "unmount";
  as?: "div" | "ul" | "ol" | "section";
  children?: ReactNode;
}

export function DisclosureMotion({
  open,
  mode = "hidden",
  as = "div",
  children,
  ...rest
}: DisclosureMotionProps) {
  const ref = useRef<HTMLElement | null>(null);
  const { enabled } = useMotion();
  const wasOpen = useRef(open);
  const run = useRef<MotionHandle | null>(null);

  useLayoutEffect(() => {
    const opened = open && !wasOpen.current;
    wasOpen.current = open;
    if (!open || !enabled) {
      run.current?.cancel();
      run.current = null;
      return;
    }
    if (!opened || !ref.current) return;
    const phase = PRESETS.disclosure.enter;
    run.current = runCompositorAnimation(ref.current, phase.keyframes, { ...phaseTiming(phase), enabled });
  }, [open, enabled]);

  useEffect(() => () => run.current?.cancel(), []);

  if (mode === "unmount" && !open) return null;
  return createElement(
    as,
    { ...rest, ref, ...(mode === "hidden" ? { hidden: !open } : {}) },
    children,
  );
}
