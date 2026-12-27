export const MOTION_DURATIONS = {
  micro: 130,
  control: 200,
  nav: 240,
  surface: 260,
} as const;

export type MotionDuration = keyof typeof MOTION_DURATIONS;

export const MOTION_EASING = {
  out: "cubic-bezier(0.2, 0.85, 0.25, 1)",
  in: "cubic-bezier(0.4, 0, 1, 1)",
  inOut: "cubic-bezier(0.32, 0.72, 0, 1)",
} as const;

export type MotionEasing = keyof typeof MOTION_EASING;

export interface CompositorKeyframe {
  transform?: string;
  opacity?: number;
  offset?: number;
}

export interface MotionPhase {
  keyframes: readonly CompositorKeyframe[];
  duration: MotionDuration;
  easing: MotionEasing;
}

export interface MotionPreset {
  enter: MotionPhase;
  exit?: MotionPhase;
}

export type PresetName =
  | "peer"
  | "drill-in"
  | "drill-out"
  | "tab"
  | "drawer"
  | "panel"
  | "popover"
  | "modal"
  | "toast"
  | "disclosure";

export const REST = "translate3d(0, 0, 0)";
export const REST_SCALED = `${REST} scale(1)`;

function fade(from: string, to: string = REST): readonly CompositorKeyframe[] {
  return [
    { opacity: 0, transform: from },
    { opacity: 1, transform: to },
  ];
}

function unfade(to: string, from: string = REST): readonly CompositorKeyframe[] {
  return [
    { opacity: 1, transform: from },
    { opacity: 0, transform: to },
  ];
}

export const PRESETS: Readonly<Record<PresetName, MotionPreset>> = {
  peer: { enter: { keyframes: fade("translate3d(0, 10px, 0)"), duration: "nav", easing: "out" } },
  "drill-in": { enter: { keyframes: fade("translate3d(0, 8px, 0)"), duration: "nav", easing: "out" } },
  "drill-out": { enter: { keyframes: fade("translate3d(0, -8px, 0)"), duration: "nav", easing: "out" } },
  tab: { enter: { keyframes: fade("translate3d(0, 8px, 0)"), duration: "control", easing: "out" } },
  drawer: {
    enter: { keyframes: fade("translate3d(28px, 0, 0)"), duration: "surface", easing: "out" },
    exit: { keyframes: unfade("translate3d(24px, 0, 0)"), duration: "control", easing: "in" },
  },
  panel: {
    enter: { keyframes: fade("translate3d(0, 14px, 0) scale(0.985)", REST_SCALED), duration: "surface", easing: "out" },
    exit: { keyframes: unfade("translate3d(0, 10px, 0) scale(0.985)", REST_SCALED), duration: "control", easing: "in" },
  },
  modal: {
    enter: { keyframes: fade("translate3d(0, 10px, 0) scale(0.975)", REST_SCALED), duration: "nav", easing: "out" },
    exit: { keyframes: unfade("translate3d(0, 8px, 0) scale(0.98)", REST_SCALED), duration: "micro", easing: "in" },
  },
  popover: {
    enter: { keyframes: fade("translate3d(0, -6px, 0) scale(0.98)", REST_SCALED), duration: "control", easing: "out" },
    exit: { keyframes: unfade("translate3d(0, -4px, 0) scale(0.98)", REST_SCALED), duration: "micro", easing: "in" },
  },
  toast: {
    enter: { keyframes: fade("translate3d(0, 12px, 0)"), duration: "nav", easing: "out" },
    exit: { keyframes: unfade("translate3d(0, 10px, 0)"), duration: "control", easing: "in" },
  },
  disclosure: { enter: { keyframes: fade("translate3d(0, -8px, 0)"), duration: "control", easing: "out" } },
};

export const BACKDROP: MotionPreset = {
  enter: { keyframes: [{ opacity: 0 }, { opacity: 1 }], duration: "surface", easing: "out" },
  exit: { keyframes: [{ opacity: 1 }, { opacity: 0 }], duration: "control", easing: "in" },
};

export function phaseTiming(phase: MotionPhase): { duration: number; easing: string } {
  return { duration: MOTION_DURATIONS[phase.duration], easing: MOTION_EASING[phase.easing] };
}
