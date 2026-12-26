import { Skeleton } from "./Skeleton";
import { tx } from "../i18n";
import { shortcut } from "../state/shortcut";
import { useCallback, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { CSSProperties, PointerEvent as ReactPointerEvent, ReactNode, RefObject } from "react";
import type { ApiError } from "../api/client";
import type { Snapshot, WindowChrome } from "../api/types";
import { ClientContext } from "../api/store";
import { useGlassRegions, useWindowActive } from "../hooks/useWindowChrome";
import { viewTransitionKey } from "../motion";
import type { SearchTarget } from "../state/search";
import type { Selection } from "../state/ui";
import { Icon } from "./Icon";
import { Search } from "./Search";
import { Sidebar, type NowSection } from "./Sidebar";
import { shortProjectTitle } from "./TrayPopover";

interface ShellProps {
  snapshot: Snapshot | null;
  phase: "loading" | "ready" | "stale" | "error";
  error: ApiError | null;
  filter: string;
  selection: Selection | null;
  quietOpen: boolean;
  devFixture: boolean;
  motion: boolean;
  pulses: ReadonlySet<string>;
  searchRef: RefObject<HTMLInputElement | null>;
  onFilter: (text: string) => void;
  onSearchOpen?: (target: SearchTarget) => void;
  onSelect: (selection: Selection | null) => void;
  onSelectStep?: (project: string, node: string) => void;
  onToggleQuiet: () => void;
  onOpenSettings?: () => void;
  settingsOpen?: boolean;
  onRefresh: () => void;
  chrome?: WindowChrome;
  children: ReactNode;
}

export const PANE_DEFAULT = 330;
export const PANE_MIN = 200;
export const PANE_RAIL = 88;
export const PANE_MAX = 520;
export const NARROW_WIDTH = 900;
const PANE_KEY = "agendar.pane.width";
const COLLAPSED_KEY = "agendar.pane.collapsed";

function storedNumber(key: string, fallback: number): number {
  try {
    const value = Number(window.localStorage.getItem(key));
    return Number.isFinite(value) && value > 0 ? value : fallback;
  } catch {
    return fallback;
  }
}

function store(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
  }
}

export function clampPane(width: number): number {
  if (width < (PANE_RAIL + PANE_MIN) / 2) return PANE_RAIL;
  return Math.round(Math.min(PANE_MAX, Math.max(PANE_MIN, width)));
}

function stepPane(width: number, wider: boolean): number {
  if (wider && width === PANE_RAIL) return PANE_MIN;
  if (!wider && width === PANE_MIN) return PANE_RAIL;
  return clampPane(width + (wider ? 16 : -16));
}

function isNarrow(): boolean {
  return typeof window !== "undefined" && window.innerWidth <= NARROW_WIDTH;
}

function usePane() {
  const [width, setWidth] = useState(() => clampPane(storedNumber(PANE_KEY, PANE_DEFAULT)));
  const [chosen, setChosen] = useState(() => {
    try {
      return window.localStorage.getItem(COLLAPSED_KEY) === "1";
    } catch {
      return false;
    }
  });
  const [narrow, setNarrow] = useState(isNarrow);
  const [peek, setPeek] = useState(false);
  useEffect(() => store(PANE_KEY, String(width)), [width]);
  useEffect(() => store(COLLAPSED_KEY, chosen ? "1" : "0"), [chosen]);
  useEffect(() => {
    function onResize() {
      const next = isNarrow();
      setNarrow(next);
      if (!next) setPeek(false);
    }
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);
  const collapsed = narrow ? !peek : chosen;
  const toggle = useCallback(() => {
    if (isNarrow()) setPeek((value) => !value);
    else setChosen((value) => !value);
  }, []);
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.isComposing) return;
      if ((event.metaKey || event.ctrlKey) && event.key === "\\") {
        event.preventDefault();
        toggle();
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [toggle]);
  const settle = useCallback(() => setPeek(false), []);
  return { width, setWidth, collapsed, narrow, toggle, settle };
}

export function Shell({
  snapshot,
  phase,
  error,
  filter,
  selection,
  quietOpen,
  devFixture,
  motion,
  pulses,
  searchRef,
  onFilter,
  onSearchOpen,
  onSelect,
  onSelectStep,
  onToggleQuiet,
  onOpenSettings,
  settingsOpen,
  onRefresh,
  chrome,
  children,
}: ShellProps) {
  const stale = phase === "stale" && snapshot !== null;
  const pane = usePane();
  const client = useContext(ClientContext);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const glass = chrome?.material === "glass";
  const windowActive = useWindowActive();
  useGlassRegions(client, rootRef, glass, `${pane.collapsed}:${snapshot ? 1 : 0}:${devFixture}`);
  const dragging = useRef(false);
  const mainRef = useRef<HTMLElement | null>(null);
  const viewKey = viewTransitionKey(selection);
  const shownView = useRef(viewKey);
  useLayoutEffect(() => {
    if (shownView.current === viewKey) return;
    shownView.current = viewKey;
    if (mainRef.current) mainRef.current.scrollTop = 0;
  }, [viewKey]);
  const crumbProject =
    selection?.kind === "project" && snapshot ? snapshot.state.projects[selection.id]?.summary : undefined;
  const layout = {
    "--pane": pane.collapsed ? "0px" : `${pane.width}px`,
  } as CSSProperties;
  function jumpTo(section: NowSection) {
    const target = mainRef.current?.querySelector<HTMLElement>(`[data-dash="${section}"]`);
    if (!target) return;
    target.scrollIntoView?.({ block: "start", behavior: motion ? "smooth" : "auto" });
    if (pane.narrow) pane.settle();
  }
  function pick(next: Selection | null) {
    onSelect(next);
    if (pane.narrow) pane.settle();
  }
  function onGripDown(event: ReactPointerEvent<HTMLDivElement>) {
    dragging.current = true;
    event.currentTarget.setPointerCapture(event.pointerId);
  }
  function onGripMove(event: ReactPointerEvent<HTMLDivElement>) {
    if (!dragging.current) return;
    const left = event.currentTarget.parentElement?.getBoundingClientRect().left ?? 0;
    pane.setWidth(clampPane(event.clientX - left));
  }
  function onGripUp(event: ReactPointerEvent<HTMLDivElement>) {
    dragging.current = false;
    event.currentTarget.releasePointerCapture(event.pointerId);
  }
  return (
    <div
      ref={rootRef}
      className={`win${pane.collapsed ? " pane-collapsed" : ""}`}
      data-narrow={pane.narrow ? "" : undefined}
      style={layout}
      data-material={glass ? "glass" : "solid"}
      data-overlay={chrome?.overlay_titlebar ? "true" : "false"}
      data-inactive={windowActive ? undefined : ""}
      data-motion={motion ? "on" : "off"}
    >
      <div className="wbody">
        {snapshot ? (
          <Sidebar
            snapshot={snapshot}
            selection={selection}
            quietOpen={quietOpen}
            motion={motion}
            pulses={pulses}
            onSelect={pick}
            onJump={jumpTo}
            {...(onSelectStep
              ? {
                  onSelectStep: (project: string, node: string) => {
                    onSelectStep(project, node);
                    if (pane.narrow) pane.settle();
                  },
                }
              : {})}
            onToggleQuiet={onToggleQuiet}
            {...(onOpenSettings ? { onOpenSettings } : {})}
            settingsOpen={settingsOpen === true}
          />
        ) : (
          <aside className="side">
            <div className="side-drag" data-tauri-drag-region="deep" aria-hidden="true" />
            <div className="side-scroll">
              <div className="gh">
                {tx("side.needs")} <span className="n">…</span>
              </div>
              <Skeleton shape="list" label={tx("shell.loading")} />
            </div>
          </aside>
        )}
        {pane.collapsed ? null : (
          <div className="side-top-gutter" data-tauri-drag-region="deep" aria-hidden="true" />
        )}
        {pane.collapsed ? null : (
          <div
            className="pane-grip"
            role="separator"
            aria-orientation="vertical"
            aria-label={tx("shell.sidebar_width")}
            aria-valuemin={PANE_RAIL}
            aria-valuemax={PANE_MAX}
            aria-valuenow={pane.width}
            tabIndex={0}
            onPointerDown={onGripDown}
            onPointerMove={onGripMove}
            onPointerUp={onGripUp}
            onDoubleClick={() => pane.setWidth(PANE_DEFAULT)}
            onKeyDown={(event) => {
              if (event.key === "ArrowLeft" || event.key === "ArrowRight") {
                event.preventDefault();
                pane.setWidth((width) => stepPane(width, event.key === "ArrowRight"));
              }
            }}
          />
        )}
        <div className="maincol">
          <div className="toolbar" data-tauri-drag-region="deep">
            <div className="toolbar-lead">
              <button
                type="button"
                className="icon-btn cap"
                aria-label={pane.collapsed ? tx("shell.show_sidebar") : tx("shell.hide_sidebar")}
                aria-pressed={!pane.collapsed}
                title={`${pane.collapsed ? tx("shell.show_sidebar") : tx("shell.hide_sidebar")} (${shortcut("mod+\\")})`}
                onClick={pane.toggle}
              >
                <Icon name="columns-2" />
              </button>
              {crumbProject || selection?.kind === "inbox" ? (
                <nav className="crumbs" aria-label={tx("shell.breadcrumb")}>
                  <button type="button" className="crumb-home" onClick={() => onSelect(null)}>
                    {tx("side.overview")}
                  </button>
                  <span className="crumb-sep" aria-hidden="true">
                    /
                  </span>
                  {crumbProject ? (
                    <span className="crumb-here" aria-current="page" title={crumbProject.title}>
                      {shortProjectTitle(crumbProject.title)}
                    </span>
                  ) : (
                    <span className="crumb-here" aria-current="page">
                      {tx("side.inbox")}
                    </span>
                  )}
                </nav>
              ) : null}
            </div>
            <Search
              inputRef={searchRef}
              value={filter}
              onChange={onFilter}
              snapshot={snapshot}
              onOpen={(target) => onSearchOpen?.(target)}
            />
            <div />
          </div>
          {devFixture ? (
            <div className="dev-banner" data-testid="fixture-banner" role="note">
              {tx("shell.fixture")}
            </div>
          ) : null}
        <main className="main" ref={mainRef}>
          {stale ? (
            <div className="stale" role="status">
              <Icon name="alert-triangle" />
              <span className="grow">
                {error ? tx("shell.stale_error", { error: error.message }) : tx("shell.stale")}
              </span>
              <button type="button" className="link" onClick={onRefresh}>
                {tx("shell.refresh")}
              </button>
            </div>
          ) : null}
          {children}
        </main>
        </div>
      </div>
    </div>
  );
}
