import { useEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties, ReactNode, RefObject } from "react";
import { Columns2, Pin, PinOff, TriangleAlert, X } from "lucide-react";
import type { LayoutMode, Snapshot, ThemePack } from "../api/types";
import { AgentStudio, localizedStudioLabels, prefersDark } from "../components/AgentStudio";
import { Search } from "../components/Search";
import { currentLanguage, tx } from "../i18n";
import { needQuestion } from "../i18n/msg";
import type { MessageKey } from "../i18n/messages";
import type { OpenInbox } from "../state/mailbox";
import type { SearchTarget } from "../state/search";
import { activeNeeds } from "../state/snooze";
import type { Selection } from "../state/ui";
import { deriveActors, deriveTrays, type StudioActor, type TrayCount } from "../studio/fsm";
import { studioChromeTokens } from "../studio/packs";
import { effectiveLighting, selectLayout, type RoomLighting } from "../studio/scene";
import "../styles/studio-shell.css";

const LIGHTING_KEY = "agendar.studio.lighting";
const SPLIT_KEY = "agendar.studio.split";
const GRID_KEY = "agendar.studio.grid";
const CAST_KEY = "agendar.studio.cast_preview";

function castPreviewLabel(): string {
  const lang = currentLanguage();
  if (lang === "zh-Hans") return "预览全部角色";
  if (lang === "zh-Hant") return "預覽全部角色";
  return "Preview all characters";
}

const DETENTS: { value: RoomLighting; glyph: string; label: MessageKey }[] = [
  { value: "day", glyph: "☼", label: "sshell.lighting.day" },
  { value: "auto", glyph: "A", label: "sshell.lighting.auto" },
  { value: "night", glyph: "☾", label: "sshell.lighting.night" },
];

function readLocal(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeLocal(key: string, value: string): void {
  try {
    window.localStorage.setItem(key, value);
  } catch {
  }
}

export function trayLanding(snapshot: Snapshot, tray: TrayCount): Selection {
  const summary = snapshot.state.projects[tray.project]?.summary;
  if ((summary?.mail_unread_replies ?? 0) > 0 || tray.threads > 0) return { kind: "project", id: tray.project, tab: "threads" };
  if (tray.target.kind === "need") return tray.target;
  return { kind: "project", id: tray.project };
}

export function unreadReplies(snapshot: Snapshot): number {
  return Object.values(snapshot.state.projects)
    .filter((p) => !p.summary.archived)
    .reduce((sum, p) => sum + (p.summary.mail_unread_replies ?? 0), 0);
}

export type DockTone = "needs" | "mail" | "working" | "calm";

export interface DockProject {
  tray: TrayCount;
  title: string;
  needs: number;
  mail: number;
  working: boolean;
  tone: DockTone;
}

export function dockProjects(snapshot: Snapshot, actors: readonly StudioActor[]): DockProject[] {
  const busy = new Set(actors.filter((a) => a.state === "working").map((a) => a.project));
  const rank = (p: DockProject) => (p.needs > 0 ? 0 : p.mail > 0 ? 1 : p.working ? 2 : 3);
  return deriveTrays(snapshot)
    .map((tray): DockProject => {
      const summary = snapshot.state.projects[tray.project]?.summary;
      const needs = tray.needs;
      const mail = Math.max(summary?.mail_unread_replies ?? 0, tray.threads);
      const working = busy.has(tray.project);
      const tone: DockTone = needs > 0 ? "needs" : mail > 0 ? "mail" : working ? "working" : "calm";
      return { tray, title: tray.title, needs, mail, working, tone };
    })
    .sort((a, b) => rank(a) - rank(b) || a.title.localeCompare(b.title) || a.tray.project.localeCompare(b.tray.project));
}

function DockRail({
  projects,
  active,
  onOpen,
  onHighlight,
  onAll,
}: {
  projects: DockProject[];
  active: string | null;
  onOpen: (tray: TrayCount) => void;
  onHighlight: (project: string | null) => void;
  onAll: () => void;
}) {
  return (
    <nav className="studio-rail studio-rail--bottom" data-testid="studio-project-dock" aria-label={tx("sshell.projects")}>
      <div className="studio-channel">
        <ul className="studio-channel__list">
          {projects.map((p) => {
            const state = tx(`sshell.dock.${p.tone}` as MessageKey);
            const parts = [p.title, state];
            if (p.needs > 0) parts.push(tx("sshell.dock.needs_count", { count: p.needs }));
            if (p.mail > 0) parts.push(tx("sshell.dock.mail_count", { count: p.mail }));
            const pressed = active === p.tray.project;
            return (
              <li key={p.tray.project}>
                <button
                  type="button"
                  className="studio-plate"
                  data-testid={`studio-dock-${p.tray.project}`}
                  data-tone={p.tone}
                  aria-pressed={pressed}
                  aria-label={parts.join(" · ")}
                  title={p.title}
                  onClick={() => onOpen(p.tray)}
                  onMouseEnter={() => onHighlight(p.tray.project)}
                  onMouseLeave={() => onHighlight(null)}
                  onFocus={() => onHighlight(p.tray.project)}
                  onBlur={() => onHighlight(null)}
                >
                  <span className="studio-led" data-tone={p.tone} aria-hidden="true" />
                  <span className="studio-plate__name">{p.title}</span>
                  {p.needs > 0 ? <b className="studio-rivet studio-rivet--need" aria-hidden="true">{p.needs}</b> : null}
                  {p.mail > 0 ? <b className="studio-rivet studio-rivet--mail" aria-hidden="true">{p.mail}</b> : null}
                </button>
              </li>
            );
          })}
        </ul>
      </div>
      <button type="button" className="studio-key studio-key--all" data-testid="studio-dock-all" onClick={onAll}>
        {tx("sshell.dock.all")}
      </button>
    </nav>
  );
}

function RoomInfo({
  pack,
  showGrid,
  onGrid,
  previewCast,
  onPreviewCast,
  onReload,
}: {
  pack: ThemePack | null | undefined;
  showGrid: boolean;
  onGrid: (on: boolean) => void;
  previewCast: boolean;
  onPreviewCast: (on: boolean) => void;
  onReload?: (() => Promise<void> | void) | undefined;
}) {
  const [open, setOpen] = useState(false);
  const [reloading, setReloading] = useState(false);
  const wrap = useRef<HTMLDivElement | null>(null);
  const choice = useMemo(() => selectLayout(pack), [pack]);
  const allErrors = choice.errors;
  const source = !pack
    ? tx("sshell.room.builtin")
    : choice.source === "pack"
      ? tx("sshell.room.pack", { name: pack.name })
      : tx("sshell.room.pack_fallback", { name: pack.name });

  useEffect(() => {
    if (!open) return;
    const onDown = (event: MouseEvent) => {
      if (wrap.current && event.target instanceof Node && !wrap.current.contains(event.target)) setOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [open]);

  return (
    <div
      className="studio-roominfo"
      ref={wrap}
      onKeyDown={(event) => {
        if (event.key === "Escape" && open) {
          event.stopPropagation();
          setOpen(false);
        }
      }}
    >
      <button
        type="button"
        className="studio-key"
        data-testid="studio-room"
        aria-expanded={open}
        aria-haspopup="dialog"
        aria-pressed={open}
        title={tx("sshell.room.title")}
        onClick={() => setOpen((on) => !on)}
      >
        <span aria-hidden="true">✎</span>
        <span className="studio-key__text">{tx("sshell.room")}</span>
      </button>
      {open ? (
        <div className="studio-popover" role="dialog" aria-label={tx("sshell.room.title")} data-testid="studio-room-info">
          <h3 className="studio-popover__title">{tx("sshell.room.title")}</h3>
          <label className="studio-popover__row">
            <input type="checkbox" data-testid="studio-grid-toggle" checked={showGrid} onChange={(event) => onGrid(event.target.checked)} />
            {tx("sshell.room.grid")}
          </label>
          <label className="studio-popover__row">
            <input type="checkbox" data-testid="studio-cast-toggle" checked={previewCast} onChange={(event) => onPreviewCast(event.target.checked)} />
            {castPreviewLabel()}
          </label>
          <div className="studio-popover__row studio-popover__row--stack">
            <span className="studio-popover__label">{tx("sshell.room.source")}</span>
            <span data-testid="studio-layout-source">{source}</span>
          </div>
          {allErrors.length > 0 ? (
            <div className="studio-popover__errors">
              <span className="studio-popover__label">{tx("sshell.room.errors")}</span>
              <ul data-testid="studio-layout-errors">
                {allErrors.map((error, i) => (
                  <li key={`${i}:${error}`}>{error}</li>
                ))}
              </ul>
            </div>
          ) : (
            <p className="studio-popover__ok">{tx("sshell.room.no_errors")}</p>
          )}
          <p className="studio-popover__hint">{tx("sshell.room.hint")}</p>
          {onReload ? (
            <button
              type="button"
              className="studio-key"
              data-testid="studio-room-reload"
              disabled={reloading}
              onClick={async () => {
                setReloading(true);
                try {
                  await onReload();
                } finally {
                  setReloading(false);
                }
              }}
            >
              {reloading ? tx("sshell.room.reloading") : tx("sshell.room.reload")}
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function LightingSwitch({ value, onChange }: { value: RoomLighting; onChange: (next: RoomLighting) => void }) {
  const label = tx("sshell.lighting", { mode: tx(DETENTS.find((d) => d.value === value)?.label ?? "sshell.lighting.auto") });
  return (
    <div className="studio-detent" role="radiogroup" aria-label={label} title={label} data-testid="studio-lighting" data-value={value}>
      {DETENTS.map((d) => (
        <button
          key={d.value}
          type="button"
          role="radio"
          aria-checked={value === d.value}
          aria-label={tx(d.label)}
          className="studio-detent__stop"
          data-testid={`studio-lighting-${d.value}`}
          onClick={() => onChange(d.value)}
          onKeyDown={(event) => {
            const i = DETENTS.findIndex((x) => x.value === value);
            if (event.key === "ArrowRight" || event.key === "ArrowDown") {
              event.preventDefault();
              onChange((DETENTS[Math.min(DETENTS.length - 1, i + 1)] ?? d).value);
            } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
              event.preventDefault();
              onChange((DETENTS[Math.max(0, i - 1)] ?? d).value);
            }
          }}
        >
          <span aria-hidden="true">{d.glyph}</span>
        </button>
      ))}
      <span className="studio-detent__knob" aria-hidden="true" />
    </div>
  );
}

function drawerTitle(snapshot: Snapshot, selection: Selection | null): string {
  if (!selection) return tx("sshell.overview");
  switch (selection.kind) {
    case "settings":
      return tx("sshell.settings");
    case "resources": return tx("proj.tab.resources");
    case "inbox": {
      const project = selection.project ? snapshot.state.projects[selection.project]?.summary : undefined;
      return project ? `${project.title || project.slug} · ${tx("sshell.threads")}` : tx("sshell.threads");
    }
    case "project": {
      const project = snapshot.state.projects[selection.id]?.summary;
      return project?.title || selection.id;
    }
    case "need": {
      const need = snapshot.needs.find((item) => item.id === selection.id);
      return need ? needQuestion(need) : tx("sshell.needs");
    }
  }
}

function selectedProject(selection: Selection | null): string | null {
  if (!selection) return null;
  if (selection.kind === "project") return selection.id;
  if (selection.kind === "inbox") return selection.project ?? null;
  return null;
}

export interface StudioShellProps {
  snapshot: Snapshot;
  phase: "loading" | "ready" | "stale" | "error";
  motion: boolean;
  studioPack?: ThemePack | null | undefined;
  selection: Selection | null;
  drawerOpen: boolean;
  onOpenOverview: () => void;
  onCloseDrawer: () => void;
  onSelect: (selection: Selection | null) => void;
  onOpenInbox: OpenInbox;
  searchRef: RefObject<HTMLInputElement | null>;
  filter: string;
  onFilter: (text: string) => void;
  onSearchOpen: (target: SearchTarget) => void;
  onSetLayout: (layout: LayoutMode) => void;
  onReloadPacks?: (() => Promise<void> | void) | undefined;
  overlayTitlebar?: boolean;
  onRefresh: () => void;
  children: ReactNode;
}

export function StudioShell({
  snapshot,
  phase,
  motion,
  studioPack,
  selection,
  drawerOpen,
  onOpenOverview,
  onCloseDrawer,
  onSelect,
  onOpenInbox,
  searchRef,
  filter,
  onFilter,
  onSearchOpen,
  onSetLayout,
  onReloadPacks,
  overlayTitlebar = false,
  onRefresh,
  children,
}: StudioShellProps) {
  const [split, setSplit] = useState(() => readLocal(SPLIT_KEY) === "1");
  const [lighting, setLighting] = useState<RoomLighting>(() => {
    const stored = readLocal(LIGHTING_KEY);
    return stored === "day" || stored === "night" ? stored : "auto";
  });
  const [showGrid, setShowGrid] = useState(() => readLocal(GRID_KEY) === "1");
  const [castOverride, setCastOverride] = useState<"1" | "0" | null>(() => {
    const stored = readLocal(CAST_KEY);
    return stored === "1" || stored === "0" ? stored : null;
  });
  const previewCast = castOverride === null ? studioPack?.preview_cast === true : castOverride === "1";
  const setPreviewCast = (next: boolean) => {
    const value = next ? "1" : "0";
    setCastOverride(value);
    writeLocal(CAST_KEY, value);
  };
  useEffect(() => writeLocal(SPLIT_KEY, split ? "1" : "0"), [split]);
  useEffect(() => writeLocal(LIGHTING_KEY, lighting), [lighting]);
  useEffect(() => writeLocal(GRID_KEY, showGrid ? "1" : "0"), [showGrid]);

  const [highlight, setHighlight] = useState<string | null>(null);
  const actors = useMemo(() => deriveActors(snapshot), [snapshot]);
  const dock = useMemo(() => dockProjects(snapshot, actors), [snapshot, actors]);
  const working = actors.filter((a) => a.state === "working").length;
  const projects = Object.values(snapshot.state.projects).filter((p) => !p.summary.archived).length;
  const needs = activeNeeds(snapshot);
  const unread = unreadReplies(snapshot);
  const labels = localizedStudioLabels();
  const title = drawerTitle(snapshot, selection);
  const lit = effectiveLighting(lighting, prefersDark(snapshot.preferences.theme));
  const tokens = useMemo(() => studioChromeTokens(studioPack), [studioPack]);
  const active = drawerOpen ? selectedProject(selection) : null;

  return (
    <div
      className="win studio-shell"
      data-testid="studio-shell"
      data-drawer={drawerOpen ? "open" : "closed"}
      data-split={drawerOpen && split ? "on" : "off"}
      data-overlay={overlayTitlebar ? "true" : "false"}
      data-motion={motion ? "on" : "off"}
      data-lighting={lit}
      data-dock="on"
      style={tokens as CSSProperties}
    >
      <div className="studio-shell__room">
        <AgentStudio
          mode="room"
          fullStage
          snapshot={snapshot}
          motion={motion}
          activePack={studioPack}
          lighting={lighting}
          labels={labels}
          onSelect={(next) => onSelect(next)}
          onOpenInbox={(project, threadId) => onOpenInbox(threadId ? { project, threadId } : { project })}
          onTray={(tray) => onSelect(trayLanding(snapshot, tray))}
          hideTrays
          highlightProject={highlight}
          showGrid={showGrid}
          previewCast={previewCast}
        />
      </div>

      <header className="studio-rail studio-rail--top" data-tauri-drag-region="deep">
        {overlayTitlebar ? <span className="studio-rail__lights" aria-hidden="true" /> : null}
        <span className="studio-plaque" data-testid="studio-summary">
          <span className="studio-led" data-tone={working > 0 ? "working" : "calm"} data-live={working > 0 ? "" : undefined} aria-hidden="true" />
          {tx("sshell.summary", { working, projects })}
        </span>
        {phase === "stale" ? (
          <button type="button" className="studio-key studio-key--warn" onClick={onRefresh} title={tx("shell.stale")}>
            <TriangleAlert size={14} aria-hidden="true" />
            <span className="studio-key__text">{tx("shell.refresh")}</span>
          </button>
        ) : null}
        <button
          type="button"
          className="studio-key"
          data-testid="studio-threads"
          aria-pressed={selection?.kind === "inbox" && !selection.project}
          onClick={() => onSelect({ kind: "inbox" })}
        >
          <span className="studio-key__text">{tx("sshell.threads")}</span>
          {unread > 0 ? <b className="studio-rivet">{unread}</b> : null}
        </button>
        <button
          type="button"
          className="studio-key"
          data-testid="studio-needs"
          aria-pressed={selection?.kind === "need"}
          onClick={() => {
            const first = needs[0];
            if (first) onSelect({ kind: "need", id: first.id });
            else onOpenOverview();
          }}
        >
          <span className="studio-key__text">{tx("sshell.needs")}</span>
          {needs.length > 0 ? <b className="studio-rivet studio-rivet--need">{needs.length}</b> : null}
        </button>
        <div className="studio-slot">
          <Search inputRef={searchRef} value={filter} onChange={onFilter} snapshot={snapshot} onOpen={onSearchOpen} />
        </div>
        <span className="studio-rail__grow" />
        <LightingSwitch value={lighting} onChange={setLighting} />
        <RoomInfo
          pack={studioPack}
          showGrid={showGrid}
          onGrid={setShowGrid}
          previewCast={previewCast}
          onPreviewCast={setPreviewCast}
          onReload={onReloadPacks}
        />
        <button
          type="button"
          className="studio-key studio-key--icon"
          data-testid="studio-settings"
          aria-label={tx("sshell.settings")}
          aria-pressed={selection?.kind === "settings"}
          title={tx("sshell.settings")}
          onClick={() => onSelect({ kind: "settings", id: "local" })}
        >
          <span aria-hidden="true">⚙</span>
        </button>
        <button
          type="button"
          className="studio-key"
          data-testid="studio-standard"
          aria-label={tx("sshell.standard")}
          title={tx("sshell.standard.hint")}
          onClick={() => onSetLayout("standard")}
        >
          <span aria-hidden="true">⎋</span>
          <span className="studio-key__text">{tx("sshell.agendar")}</span>
        </button>
      </header>

      <DockRail
        projects={dock}
        active={active}
        onOpen={(tray) => onSelect(trayLanding(snapshot, tray))}
        onHighlight={setHighlight}
        onAll={onOpenOverview}
      />

      {drawerOpen ? (
        <>
          {split ? null : (
            <div className="studio-drawer__backdrop" data-testid="studio-backdrop" aria-hidden="true" onClick={onCloseDrawer} />
          )}
          <aside className="studio-drawer" role="dialog" aria-modal={split ? undefined : true} aria-label={tx("sshell.drawer")} data-testid="studio-drawer">
            <span className="studio-drawer__spine" aria-hidden="true" />
            <div className="studio-drawer__head">
              <h2 className="studio-drawer__title" title={title}>
                {title}
              </h2>
              <button
                type="button"
                className="studio-key studio-key--icon"
                data-testid="studio-pin"
                aria-pressed={split}
                aria-label={split ? tx("sshell.unpin") : tx("sshell.pin")}
                title={split ? tx("sshell.unpin") : tx("sshell.pin")}
                onClick={() => setSplit((on) => !on)}
              >
                {split ? <PinOff size={15} aria-hidden="true" /> : <Pin size={15} aria-hidden="true" />}
                <Columns2 size={13} aria-hidden="true" className="studio-drawer__split-ic" />
              </button>
              <button
                type="button"
                className="studio-key studio-key--icon"
                data-testid="studio-drawer-close"
                aria-label={tx("sshell.close")}
                title={`${tx("sshell.close")} (Esc)`}
                onClick={onCloseDrawer}
              >
                <X size={15} aria-hidden="true" />
              </button>
            </div>
            <main className="main studio-drawer__body">{children}</main>
          </aside>
        </>
      ) : null}
    </div>
  );
}

