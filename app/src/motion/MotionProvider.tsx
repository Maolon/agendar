import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  useRef,
  type ReactNode,
} from "react";

export const TRANSITION_GUARD_MAX_MS = 300;

export interface TransitionGuard {
  begin: () => () => void;
  isTransitioning: () => boolean;
  active: () => number;
}

export function createTransitionGuard(maxMs: number = TRANSITION_GUARD_MAX_MS): TransitionGuard {
  let count = 0;
  return {
    begin: () => {
      count += 1;
      let ended = false;
      const end = () => {
        if (ended) return;
        ended = true;
        clearTimeout(timer);
        count = Math.max(0, count - 1);
      };
      const timer = setTimeout(end, maxMs);
      return end;
    },
    isTransitioning: () => count > 0,
    active: () => count,
  };
}

export interface MotionContextValue {
  enabled: boolean;
  beginTransition: () => () => void;
  isTransitioning: () => boolean;
}

const IDLE: MotionContextValue = {
  enabled: false,
  beginTransition: () => () => undefined,
  isTransitioning: () => false,
};

const MotionContext = createContext<MotionContextValue>(IDLE);

interface MotionProviderProps {
  enabled: boolean;
  guard?: TransitionGuard;
  children: ReactNode;
}

export function MotionProvider({ enabled, guard, children }: MotionProviderProps) {
  const own = useRef<TransitionGuard | null>(null);
  if (!guard && !own.current) own.current = createTransitionGuard();
  const active = guard ?? own.current!;
  const value = useMemo<MotionContextValue>(
    () => ({ enabled, beginTransition: active.begin, isTransitioning: active.isTransitioning }),
    [enabled, active],
  );
  useEffect(() => {
    if (typeof document === "undefined") return;
    const root = document.documentElement;
    const mark = enabled ? "on" : "off";
    root.dataset.motion = mark;
    return () => {
      if (root.dataset.motion === mark) delete root.dataset.motion;
    };
  }, [enabled]);
  return (
    <MotionContext.Provider value={value}>
      <div className="m-root" data-motion={enabled ? "on" : "off"}>
        {children}
      </div>
    </MotionContext.Provider>
  );
}

export function useMotion(): MotionContextValue {
  return useContext(MotionContext);
}

export function useMotionEnabled(): boolean {
  return useContext(MotionContext).enabled;
}

export function useTransitionGuard(): TransitionGuard {
  const ref = useRef<TransitionGuard | null>(null);
  if (!ref.current) ref.current = createTransitionGuard();
  return ref.current;
}
