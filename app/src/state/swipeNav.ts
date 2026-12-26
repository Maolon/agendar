export interface SwipeWheel {
  deltaX: number;
  deltaY: number;
  deltaMode: number;
  ctrlKey: boolean;
  metaKey: boolean;
  timeStamp: number;
}

export interface SwipeOptions {
  threshold: number;
  gestureGapMs: number;
  quietUnlockMs: number;
  minCooldownMs: number;
  decayPx: number;
  impulsePx: number;
  dominance: number;
  linePx: number;
  pagePx: number;
}

export const SWIPE_DEFAULTS: SwipeOptions = {
  threshold: 56,
  gestureGapMs: 180,
  quietUnlockMs: 220,
  minCooldownMs: 320,
  decayPx: 6,
  impulsePx: 18,
  dominance: 1.3,
  linePx: 16,
  pagePx: 800,
};

export type SwipeStep = -1 | 0 | 1;

export interface SwipeResult {
  consumed: boolean;
  step: SwipeStep;
}

export interface SwipeNav {
  feed: (event: SwipeWheel, canStep?: (step: 1 | -1) => boolean) => SwipeResult;
  locked: (now: number) => boolean;
  reset: () => void;
}

const IGNORED: SwipeResult = { consumed: false, step: 0 };

export function createSwipeNav(options: Partial<SwipeOptions> = {}): SwipeNav {
  const o = { ...SWIPE_DEFAULTS, ...options };
  let acc = 0;
  let lastAt = Number.NEGATIVE_INFINITY;
  let locked = false;
  let lockedAt = 0;
  let lockDir: 1 | -1 = 1;
  let decayed = false;

  function reset(): void {
    acc = 0;
    lastAt = Number.NEGATIVE_INFINITY;
    locked = false;
    decayed = false;
  }

  function feed(event: SwipeWheel, canStep?: (step: 1 | -1) => boolean): SwipeResult {
    if (event.ctrlKey || event.metaKey) return IGNORED;
    const unit = event.deltaMode === 1 ? o.linePx : event.deltaMode === 2 ? o.pagePx : 1;
    const dx = event.deltaX * unit;
    const dy = event.deltaY * unit;
    const absDx = Math.abs(dx);
    const horizontal = dx !== 0 && absDx > Math.abs(dy) * o.dominance;
    const now = event.timeStamp;

    if (locked) {
      if (now - lastAt >= o.quietUnlockMs) {
        locked = false;
        acc = 0;
      } else if (!horizontal) {
        return IGNORED;
      } else {
        const sign = dx > 0 ? 1 : -1;
        const cooled = now - lockedAt >= o.minCooldownMs;
        const fresh = cooled && ((decayed && absDx >= o.impulsePx) || (sign !== lockDir && absDx >= o.decayPx));
        if (absDx < o.decayPx) decayed = true;
        lastAt = now;
        if (!fresh) return { consumed: true, step: 0 };
        locked = false;
        acc = 0;
      }
    }

    if (!horizontal) {
      acc = 0;
      return IGNORED;
    }
    if (now - lastAt > o.gestureGapMs) acc = 0;
    if (acc !== 0 && Math.sign(dx) !== Math.sign(acc) && absDx >= o.decayPx) acc = 0;
    acc += dx;
    lastAt = now;
    const step: SwipeStep = acc >= o.threshold ? 1 : acc <= -o.threshold ? -1 : 0;
    if (step === 0) return { consumed: true, step: 0 };
    locked = true;
    lockedAt = now;
    lockDir = step;
    decayed = false;
    acc = 0;
    return { consumed: true, step: canStep && !canStep(step) ? 0 : step };
  }

  return { feed, reset, locked: (now) => locked && now - lastAt < o.quietUnlockMs };
}
