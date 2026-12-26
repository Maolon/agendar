import { flushSync } from "react-dom";

type Pane = "page" | "settings" | "feed" | "channel" | "demo";
const selectors: Record<Pane, string> = {
  page: ".main",
  settings: ".main",
  feed: ".all-feed",
  channel: ".chan-stream",
  demo: ".dl-panel[data-active]",
};

let active: ViewTransition | undefined;
let captured: HTMLElement | undefined;

export function skipPaneFade() {
  active?.skipTransition();
}

export function crossfade(pane: Pane, change: () => void): void {
  const root = document.documentElement;
  const target = document.querySelector<HTMLElement>(selectors[pane]);
  if (!target || root.dataset.motion !== "on" || !document.startViewTransition || document.hidden) {
    change();
    return;
  }
  skipPaneFade();
  captured?.style.removeProperty("view-transition-name");
  captured = target;
  const bar = pane === "settings" ? target.querySelector(".stabs") : null;
  const inset = bar ? Math.max(0, bar.getBoundingClientRect().bottom - target.getBoundingClientRect().top) : 0;
  root.style.setProperty("--fade-inset", `${inset}px`);
  root.dataset.paneFade = pane;
  target.style.viewTransitionName = "outgoing-pane";
  const clear = () => {
    target.style.removeProperty("view-transition-name");
    root.style.removeProperty("--fade-inset");
    delete root.dataset.paneFade;
    active = undefined;
    captured = undefined;
  };
  try {
    const run = document.startViewTransition(() => {
      if (active !== run) return;
      target.style.removeProperty("view-transition-name");
      flushSync(change);
    });
    active = run;
    void run.ready.catch(() => undefined);
    const finish = () => {
      if (active === run) clear();
    };
    void run.finished.then(finish, finish);
  } catch {
    clear();
    change();
  }
}
