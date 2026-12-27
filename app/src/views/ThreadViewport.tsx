import { MOTION_DURATIONS, MOTION_EASING, runCompositorAnimation, useMotionEnabled } from "../motion";
import { Skeleton } from "../components/Skeleton";
import { createContext, useContext, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";

type Phase = { scope: string; status: "loading" | "revealing" | "ready" };

const Loading = createContext(false);

export function useThreadsLoading() {
  return useContext(Loading);
}

export function ThreadViewport({
  pane, className, scope = "", hasComposer = false, hasRows = true, focusComposer = false, children,
}: {
  pane: RefObject<HTMLDivElement | null>;
  className: "all-feed" | "chan-stream";
  scope?: string;
  hasComposer?: boolean;
  hasRows?: boolean;
  focusComposer?: boolean;
  children: ReactNode;
}) {
  const [phase, setPhase] = useState<Phase>({ scope, status: "loading" });
  if (phase.scope !== scope) setPhase({ scope, status: "loading" });
  const loading = phase.status === "loading";
  const skeleton = useRef<HTMLDivElement>(null);
  const motion = useMotionEnabled();

  useLayoutEffect(() => {
    if (phase.status !== "revealing") return;
    const incoming = pane.current;
    const outgoing = skeleton.current;
    if (!motion || !incoming || !outgoing) {
      setPhase({ scope, status: "ready" });
      return;
    }
    const timing = { duration: MOTION_DURATIONS.nav, easing: MOTION_EASING.inOut };
    const enter = runCompositorAnimation(incoming, [{ opacity: 0 }, { opacity: 1 }], timing);
    const exit = runCompositorAnimation(outgoing, [{ opacity: 1 }, { opacity: 0 }], { ...timing, fill: "both" });
    let live = true;
    void Promise.all([enter.finished, exit.finished]).then(() => {
      if (live) setPhase({ scope, status: "ready" });
    });
    return () => {
      live = false;
      enter.cancel();
      exit.cancel();
    };
  }, [phase.status, motion, pane, scope]);

  const focusOnReveal = useRef(focusComposer);
  useLayoutEffect(() => {
    if (loading) {
      focusOnReveal.current = focusComposer;
      return;
    }
    if (!focusOnReveal.current) return;
    focusOnReveal.current = false;
    if (focusComposer && document.activeElement === document.body) {
      pane.current?.querySelector<HTMLTextAreaElement>(".mc-body")?.focus({ preventScroll: true });
    }
  }, [loading, focusComposer, pane]);

  useLayoutEffect(() => {
    const node = pane.current;
    if (!node || !node.clientHeight || !node.querySelector(".cc, li[data-thread]")) {
      setPhase({ scope, status: "ready" });
      return;
    }

    let frame: number;
    let previous: number | undefined;
    let previousComposer: number | undefined;
    const check = () => {
      const viewport = node.getBoundingClientRect();
      const pending = [...node.querySelectorAll(".thread-preview")].some((preview) => {
        const box = preview.getBoundingClientRect();
        return box.top < viewport.bottom && box.bottom > viewport.top;
      });
      const height = node.scrollHeight;
      const composerHeight = node.querySelector<HTMLElement>(".cc")?.offsetHeight;
      if (!pending && document.fonts?.status !== "loading" &&
          previous === height && previousComposer === composerHeight) {
        setPhase({ scope, status: "revealing" });
        return;
      }
      previous = pending ? undefined : height;
      previousComposer = composerHeight;
      frame = requestAnimationFrame(check);
    };
    frame = requestAnimationFrame(check);
    return () => cancelAnimationFrame(frame);
  }, [pane, scope]);

  return (
    <Loading.Provider value={loading}>
      <div className={className} ref={pane} aria-busy={loading} inert={loading}>
        {children}
      </div>
      {phase.status !== "ready" ? (
        <div ref={skeleton} className="thread-skeleton" aria-hidden="true">
          {hasComposer ? <Skeleton shape="composer" /> : null}
          {hasRows ? (
            <Skeleton shape={className === "all-feed" ? "cards" : "messages"} />
          ) : null}
        </div>
      ) : null}
    </Loading.Provider>
  );
}
