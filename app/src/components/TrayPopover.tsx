import { TrayPoints } from "./DecisionPoints";
import { pointLive } from "../state/points";
import { needQuestion } from "../i18n/msg";
import { shortcut } from "../state/shortcut";
import { tx, type MessageKey } from "../i18n";
import { useRef, useState } from "react";
import { errorCode, isApiError } from "../api/client";
import { formatAgo, formatClockTime, isEasyRecommendation, newRequestId, optionById } from "../api/format";
import { useClient } from "../api/store";
import type {
  AnswerDecisionData,
  AnswerDecisionRequest,
  DecisionState,
  FeatureState,
  NeedsYouItem,
  ProjectState,
  Reversibility,
  Snapshot,
  WindowChrome,
} from "../api/types";
import { useKeyboard } from "../hooks/useKeyboard";
import { POPOVER_GLASS, useGlassRegions, useWindowActive } from "../hooks/useWindowChrome";
import { agentCounts, agentsLine, etaText, isActive, isStale, watchingCount, workingAgents } from "../state/project";
import { isStalled as stepStalled, isWatch } from "../state/moving";
import { boardCounts, liveProjects, movingStepsOf, needsOwner, projectGroup, shownNeeds } from "../state/counts";
import { DisclosureMotion } from "../motion";
import { Icon, isIconName, type IconName } from "./Icon";
import { NeedDismiss, NeedSnooze } from "./NeedSnooze";
import { AppLogo } from "./BrandMark";
import { updateAvailable } from "./FootStatus";
import { useEnvironment } from "../state/motion";
import { ProjectAvatar } from "./ProjectAvatar";
import { PresenceRows } from "./PresenceRows";

const KIND_ICON: Record<NeedsYouItem["kind"], IconName> = {
  decide: "git-branch",
  review: "package",
  confirm: "circle-dashed",
  rescue: "alert-triangle",
};

const RISK: Record<Reversibility, { icon: IconName; label: MessageKey }> = {
  easy: { icon: "undo-2", label: "opt.easy" },
  costly: { icon: "hourglass", label: "opt.costly" },
  irreversible: { icon: "lock", label: "opt.irreversible" },
};

interface TrayPopoverProps {
  snapshot: Snapshot;
  chrome?: WindowChrome;
  canMutate: boolean;
  onOpen: (need: NeedsYouItem | null) => void;
  onOpenPoint?: (project: string, id: string) => void;
  onOpenProject?: (slug: string) => void;
  onNeedsMain?: (need: NeedsYouItem, label: string, guard: "confirm" | "choose") => void;
  onAnswered: (data: AnswerDecisionData) => void;
  onRefresh: () => void;
}

function decisionFor(snapshot: Snapshot, need: NeedsYouItem): DecisionState | undefined {
  return snapshot.state.projects[need.project]?.decisions[need.source];
}

function isStopped(snapshot: Snapshot, need: NeedsYouItem): boolean {
  const feature = need.node ? snapshot.state.projects[need.project]?.features[need.node] : undefined;
  return feature?.liveness === "lost";
}

function localClock(ts: string): string {
  const date = new Date(ts);
  return Number.isNaN(date.getTime())
    ? ""
    : date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
}

function restingAgents(project: ProjectState): number {
  const counts = agentCounts(project);
  return counts.stalled + counts.idle;
}

function projectTitle(snapshot: Snapshot, slug: string): string {
  return snapshot.state.projects[slug]?.summary.title ?? slug;
}

export function shortProjectTitle(title: string): string {
  const cut = title.indexOf(": ");
  if (cut <= 0 || title.length <= 24) return title;
  return title.slice(0, cut);
}

function byTitle(a: ProjectState, b: ProjectState): number {
  return a.summary.title.localeCompare(b.summary.title) || a.summary.slug.localeCompare(b.summary.slug);
}

export function trayOrder(projects: readonly ProjectState[]): ProjectState[] {
  const asking = projects.filter((project) => project.summary.needs_count > 0).sort(byTitle);
  const rest = projects.filter((project) => project.summary.needs_count === 0).sort(byTitle);
  return [...asking, ...rest];
}

export function movingSteps(project: ProjectState): FeatureState[] {
  return movingStepsOf(project)
    .sort(
      (a, b) => (b.eta?.anchor ?? "").localeCompare(a.eta?.anchor ?? "") || a.node.localeCompare(b.node),
    );
}

function latestPulse(project: ProjectState, feature: FeatureState): { text: string; ts: string } | undefined {
  const since = Date.parse(feature.eta?.anchor ?? "");
  for (const item of project.activity ?? []) {
    if (item.node !== feature.node || item.msg?.key !== "act.pulse") continue;
    if (!Number.isNaN(since) && Date.parse(item.ts) < since) return undefined;
    const message = item.msg.args?.message;
    return message?.t === "text" && message.v.trim() ? { text: message.v.trim(), ts: item.ts } : undefined;
  }
  return undefined;
}

function compactEta(feature: FeatureState, now: string): { text: string; late: boolean } {
  const eta = feature.eta;
  if (feature.paused || !eta || eta.paused || eta.late_by_s > 0) {
    return { text: etaText(feature, now), late: (eta?.late_by_s ?? 0) > 0 && !feature.paused && !eta?.paused };
  }
  const latest = formatClockTime((eta.likely_finish ?? eta.agent_finish).latest);
  return { text: latest ? `~${latest}` : "", late: false };
}

interface Progress {
  total: number;
  finished: number;
  active: number;
  stale: number;
  watching: number;
}

function progressOf(project: ProjectState): Progress {
  const features = Object.values(project.features).filter(
    (feature) => feature.progress !== "dropped" && !isWatch(feature),
  );
  return {
    total: features.length,
    finished: features.filter((feature) => feature.progress === "done" || feature.progress === "verified").length,
    active: features.filter(isActive).length,
    stale: features.filter(isStale).length,
    watching: watchingCount(project),
  };
}

function TrayBar({ progress }: { progress: Progress }) {
  const { total, finished, active, stale, watching } = progress;
  const width = (n: number) => `${total ? (n / total) * 100 : 0}%`;
  return (
    <span className="tray-bar-row">
      <span className="tray-bar" aria-hidden="true">
        {finished ? <i className="done" style={{ width: width(finished) }} /> : null}
        {active ? <i className="active" style={{ width: width(active) }} /> : null}
        {stale ? <i className="stale-seg" style={{ width: width(stale) }} /> : null}
      </span>
      <span className="tray-card-count">
        {finished}/{total}
      </span>
      {watching ? <span className="tray-watching">{tx("plan.lane_watching", { n: watching })}</span> : null}
      {stale ? <span className="tray-stale">{tx("tray.stale_n", { n: stale })}</span> : null}
    </span>
  );
}

function quietLine(project: ProjectState): string {
  const counts = agentCounts(project);
  const features = Object.values(project.features).filter((feature) => feature.progress !== "dropped");
  const stuck =
    counts.stalled > 0
      ? features.find((feature) => stepStalled(feature) && feature.liveness === "live")
      : undefined;
  if (stuck) return `${stuck.title} · ${tx("dash.sec.stalled")}`;
  const open = features.filter(
    (feature) => !isWatch(feature) && feature.progress !== "done" && feature.progress !== "verified",
  ).length;
  if (!open) {
    const watching = watchingCount(project);
    return watching ? tx("plan.lane_watching", { n: watching }) : "";
  }
  return open === 1 ? tx("tray.idle.one") : tx("tray.idle.other", { n: open });
}

function TrayCard({
  project,
  anchor,
  roomy,
  animate,
  onOpen,
}: {
  project: ProjectState;
  anchor: string;
  roomy: boolean;
  animate: boolean;
  onOpen: () => void;
}) {
  const steps = movingSteps(project);
  const current = steps[0];
  const counts = agentCounts(project);
  const needs = project.summary.needs_count;
  const eta = current ? compactEta(current, anchor) : undefined;
  const pulse = current && roomy ? latestPulse(project, current) : undefined;
  const line = current
    ? current.title
    : needs
      ? tx("tray.waiting", { n: needs })
      : counts.waiting > 0
        ? (agentsLine({ working: 0, stalled: 0, waiting: counts.waiting, idle: 0 }) ?? "")
        : "";
  return (
    <button
      type="button"
      className="tray-card"
      aria-label={tx("tray.open_x", { x: project.summary.title })}
      onClick={onOpen}
    >
      <span className="tray-card-top">
        <ProjectAvatar glyph={project.summary.glyph} size="sm" project={project.summary} />
        <span className="tray-card-name" title={project.summary.title}>
          {shortProjectTitle(project.summary.title)}
        </span>
        {needs > 0 ? (
          <span className="tray-need-pill">{needs}</span>
        ) : current ? (
          <span className="tray-live" title={agentsLine(counts) ?? undefined}>
            <span className={animate ? "dash-dot live breathe" : "dash-dot live"} aria-hidden="true" />
            <span className="tray-live-n">{counts.working || steps.length}</span>
            {eta?.text ? (
              <span className={eta.late ? "tray-eta late" : "tray-eta"} title={etaText(current, anchor)}>
                {eta.text}
              </span>
            ) : null}
          </span>
        ) : null}
      </span>
      <TrayBar progress={progressOf(project)} />
      {line ? (
        <span className="tray-card-step">
          <span className="tray-card-step-t" title={line}>
            {line}
          </span>
          {steps.length > 1 ? <span className="tray-more-pill">+{steps.length - 1}</span> : null}
        </span>
      ) : null}
      {pulse ? (
        <span className="tray-card-note" title={pulse.text}>
          <span className="tray-card-note-t">{pulse.text}</span>
          <span className="tray-card-note-age">{formatAgo(pulse.ts, anchor)}</span>
        </span>
      ) : current && roomy && current.eta?.anchor ? (
        <span className="tray-card-note started">
          <span className="tray-card-note-t">{tx("tray.started_ago", { ago: formatAgo(current.eta.anchor, anchor) })}</span>
        </span>
      ) : null}
    </button>
  );
}

function restLine(project: ProjectState): string {
  const needs = project.summary.needs_count;
  if (needs > 0) return tx("tray.waiting", { n: needs });
  const waiting = agentCounts(project).waiting;
  if (waiting > 0) return agentsLine({ working: 0, stalled: 0, waiting, idle: 0 }) ?? "";
  return quietLine(project);
}

function TrayRestRow({ project, onOpen }: { project: ProjectState; onOpen: () => void }) {
  const line = restLine(project);
  const { finished, total } = progressOf(project);
  const needs = project.summary.needs_count;
  return (
    <button
      type="button"
      className="tray-quiet-row"
      data-tray-project={project.summary.slug}
      aria-label={tx("tray.open_x", { x: project.summary.title })}
      onClick={onOpen}
    >
      <ProjectAvatar glyph={project.summary.glyph} size="sm" project={project.summary} />
      <span className="tray-quiet-main">
        <span className="tray-card-name" title={project.summary.title}>
          {shortProjectTitle(project.summary.title)}
        </span>
        {line ? <span className="tray-quiet-line">{line}</span> : null}
      </span>
      <span className="tray-rest-end">
        {needs > 0 ? <span className="tray-need-pill">{needs}</span> : null}
        <span className="tray-card-count">
          {finished}/{total}
        </span>
      </span>
    </button>
  );
}

function TrayWorking({
  moving,
  still,
  quiet,
  anchor,
  roomy,
  animate,
  onOpenProject,
}: {
  moving: readonly ProjectState[];
  still: readonly ProjectState[];
  quiet: readonly ProjectState[];
  anchor: string;
  roomy: boolean;
  animate: boolean;
  onOpenProject: (slug: string) => void;
}) {
  const [quietOpen, setQuietOpen] = useState<boolean | null>(null);
  const open = quietOpen ?? (moving.length === 0 && still.length === 0);
  return (
    <section className="pop-sec" id="tray-projects" aria-label={tx("side.projects")}>
      {moving.length ? (
        <>
          <h2 className="pop-h">{tx("tray.working")}</h2>
          <div className="tray-progress">
            {moving.map((project) => (
              <TrayCard
                key={project.summary.slug}
                project={project}
                anchor={anchor}
                roomy={roomy}
                animate={animate}
                onOpen={() => onOpenProject(project.summary.slug)}
              />
            ))}
          </div>
        </>
      ) : null}
      {still.length ? (
        <>
          <h2 className="pop-h">{tx("tray.not_moving")}</h2>
          <div className="tray-rest" data-testid="tray-still">
            {still.map((project) => (
              <TrayRestRow
                key={project.summary.slug}
                project={project}
                onOpen={() => onOpenProject(project.summary.slug)}
              />
            ))}
          </div>
        </>
      ) : null}
      {quiet.length ? (
        <div className="tray-quiet">
          <button
            type="button"
            className="tray-quiet-toggle"
            aria-expanded={open}
            onClick={() => setQuietOpen(!open)}
          >
            {quiet.length === 1 ? tx("tray.quiet_projects.one") : tx("tray.quiet_projects.other", { n: quiet.length })}
            <Icon name="chevron-right" className={open ? "tray-chev open" : "tray-chev"} />
          </button>
          <DisclosureMotion open={open} mode="unmount" className="tray-quiet-list m-disclosure">
            {quiet.map((project) => (
              <TrayRestRow
                key={project.summary.slug}
                project={project}
                onOpen={() => onOpenProject(project.summary.slug)}
              />
            ))}
          </DisclosureMotion>
        </div>
      ) : null}
    </section>
  );
}

function TraySummary({
  moving,
  stalled,
  quiet,
  animate,
  open,
  onToggle,
}: {
  moving: number;
  stalled: number;
  quiet: number;
  animate: boolean;
  open: boolean;
  onToggle: () => void;
}) {
  return (
    <div className="tray-sum" data-testid="tray-summary">
      <span className="tray-sum-items" role="group" aria-label={tx("tray.sum.label")}>
        {moving ? (
          <span className="tray-sum-i live" data-sum="moving">
            <span className={animate ? "dash-dot live breathe" : "dash-dot live"} aria-hidden="true" />
            {moving === 1 ? tx("tray.sum.moving.one") : tx("tray.sum.moving.other", { n: moving })}
          </span>
        ) : (
          <span className="tray-sum-i" data-sum="moving">
            {tx("tray.sum.none")}
          </span>
        )}
        {stalled ? (
          <span className="tray-sum-i" data-sum="stalled">
            {tx("tray.sum.stalled", { n: stalled })}
          </span>
        ) : null}
        {quiet ? (
          <span className="tray-sum-i" data-sum="quiet">
            {quiet === 1 ? tx("tray.quiet_projects.one") : tx("tray.quiet_projects.other", { n: quiet })}
          </span>
        ) : null}
      </span>
      <button
        type="button"
        className="tray-sum-toggle"
        aria-expanded={open}
        aria-controls="tray-projects"
        aria-label={open ? tx("tray.projects_hide") : tx("tray.projects_show")}
        title={open ? tx("tray.projects_hide") : tx("tray.projects_show")}
        onClick={onToggle}
      >
        <Icon name="chevron-right" className={open ? "tray-chev open" : "tray-chev"} />
      </button>
    </div>
  );
}

export function TrayPopover({
  onOpenPoint,
  snapshot,
  chrome,
  canMutate,
  onOpen,
  onOpenProject,
  onAnswered,
  onRefresh,
  onNeedsMain,
}: TrayPopoverProps) {
  const client = useClient();
  const rootRef = useRef<HTMLDivElement | null>(null);
  const glass = chrome?.material === "glass";
  const windowActive = useWindowActive();
  useGlassRegions(client, rootRef, glass, "popover", POPOVER_GLASS, "--win");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<{ message: string; hint?: string } | null>(null);
  const reservedRef = useRef<AnswerDecisionRequest | null>(null);
  const [approved, setApproved] = useState<ReadonlySet<string>>(() => new Set());
  const anchor = snapshot.state.evaluated_at;
  const latest = updateAvailable(snapshot) ? snapshot.update!.latest! : null;
  const { reduced } = useEnvironment();
  const animate = !reduced && snapshot.preferences.motion !== false;
  function openInbox(): void {
    void client
      .showMain({ view: "inbox" })
      .catch(() => undefined)
      .finally(() => {
        void client.hidePopover().catch(() => undefined);
      });
  }
  const mailUnread = Object.values(snapshot.state.projects).reduce(
    (sum, project) => sum + (project.summary.archived ? 0 : (project.summary.mail_unread_replies ?? 0)),
    0,
  );
  function openAbout(): void {
    void client
      .showMain({ view: "about" })
      .catch(() => undefined)
      .finally(() => {
        void client.hidePopover().catch(() => undefined);
      });
  }
  const active = shownNeeds(snapshot).filter((need) => !approved.has(need.source));
  const eligible = active.filter((need) => {
    const decision = decisionFor(snapshot, need);
    if (!decision) return false;
    if (need.kind !== "decide" && need.kind !== "confirm") return false;
    return isEasyRecommendation(decision);
  });
  const top = eligible[0];
  const topDecision = top ? decisionFor(snapshot, top) : undefined;
  const topOption = topDecision
    ? topDecision.card.options.find((option) => option.id === topDecision.card.recommended.option)
    : undefined;
  const topOptionIcon: IconName =
    topOption && isIconName(topOption.icon) ? topOption.icon : "arrow-right";
  const lead = top ? undefined : active[0];
  const more = active.length - (top || lead ? 1 : 0);

  async function approve(need: NeedsYouItem): Promise<void> {
    const decision = decisionFor(snapshot, need);
    const option = decision ? optionById(decision.card, decision.card.recommended.option) : undefined;
    if (!decision || !option || pending) return;
    if (!canMutate) {
      setError({ message: tx("tray.stale"), hint: tx("tray.stale_hint") });
      return;
    }
    setPending(true);
    setError(null);
    try {
      let request = reservedRef.current;
      if (!request) {
        const prepared = await client.prepareAnswer({
          ask_id: decision.id,
          option_id: option.id,
          expected_decision_revision: decision.revision,
          ...(decision.effective_receipt ? { expected_receipt: decision.effective_receipt } : {}),
        });
        if (prepared.guard !== "easy") {
          setPending(false);
          if (onNeedsMain) {
            onNeedsMain(need, prepared.label, prepared.guard === "confirm" ? "confirm" : "choose");
          } else {
            setError({ message: tx("tray.not_one_key"), hint: tx("tray.not_one_key_hint") });
          }
          onRefresh();
          return;
        }
        request = {
          request_id: newRequestId(),
          token: prepared.token,
          echo_label: prepared.label,
          ...(option.eta ? { expected_eta: option.eta } : {}),
        };
        reservedRef.current = request;
      }
      const data = await client.answerDecision(request);
      reservedRef.current = null;
      setApproved((previous) => new Set(previous).add(decision.id));
      setPending(false);
      onAnswered(data);
    } catch (cause) {
      if (!isApiError(cause) || !cause.retryable) reservedRef.current = null;
      setPending(false);
      setError({
        message: cause instanceof Error ? cause.message : tx("tray.failed"),
        hint: tx("tray.failed_hint", { code: errorCode(cause) }),
      });
      onRefresh();
    }
  }

  useKeyboard({
    rows: [],
    selection: null,
    select: () => undefined,
    optionCount: 0,
    selectOption: () => undefined,
    plainEnterEnabled: canMutate && !pending && top !== undefined,
    submit: (source) => {
      if (source !== "enter" || !top) return;
      void approve(top);
    },
    escape: () => {
      void client.hidePopover();
    },
    focusSearch: () => undefined,
    canOpenReport: false,
    openReport: () => undefined,
    scrollRowIntoView: () => undefined,
  });

  const projects = liveProjects(snapshot);
  const counts = boardCounts(snapshot);
  const agents = counts.agents;
  const working = agents.working;
  const moving = trayOrder(projects.filter((project) => projectGroup(project) === "moving"));
  const still = trayOrder(projects.filter((project) => projectGroup(project) === "still"));
  const quiet = projects.filter((project) => projectGroup(project) === "quiet").sort(byTitle);
  const hasProgress = projects.some(
    (project) => needsOwner(project) || workingAgents(project) > 0 || restingAgents(project) > 0 ||
      Object.values(project.points ?? {}).some((point) => pointLive(project, point)),
  );
  const [listOpen, setListOpen] = useState<boolean | null>(null);
  const projectsOpen = listOpen ?? active.length === 0;
  const workingText = working === 1 ? tx("agents.working.one") : tx("agents.working.other", { n: working });
  const waitingPresence = (snapshot.presence ?? []).filter((row) => row.state !== "working");
  const showNeeds = active.length > 0 || waitingPresence.length > 0;
  const agentsText = agentsLine(agents) ?? tx("agents.none");
  const openProject = (slug: string) => (onOpenProject ? onOpenProject(slug) : onOpen(null));

  return (
    <div
      className="pop"
      ref={rootRef}
      data-material={glass ? "glass" : "solid"}
      data-inactive={windowActive ? undefined : ""}
    >
      <header className="pop-head">
        <span className={`pop-mark${working ? " live" : ""}`} aria-hidden="true">
          <AppLogo size={20} />
        </span>
        <span className="pop-name">Agendar</span>
        {active.length ? (
          <span className="pop-status" title={agentsText}>
            <span className="pop-pill need">{tx("tray.head.waiting", { n: active.length })}</span>
            {working ? <span className="pop-pill-sub">{workingText}</span> : null}
          </span>
        ) : working ? (
          <span className="pop-status" title={agentsText}>
            <span className="pop-pill live">
              <span className={animate ? "dash-dot live breathe" : "dash-dot live"} aria-hidden="true" />
              {workingText}
            </span>
          </span>
        ) : (
          <span className="pop-status quiet">{agentsText}</span>
        )}
      </header>
      <div className="pop-body">
        {error ? (
          <div className="alert" role="alert">
            <Icon name="alert-triangle" />
            <span className="body">
              <span>{error.message}</span>
              {error.hint ? <span className="hint">{error.hint}</span> : null}
            </span>
          </div>
        ) : null}
        {!hasProgress && !showNeeds ? (
          <div className="pop-quiet">
            <AppLogo size={44} />
            <span className="pop-quiet-t">{tx("tray.quiet")}</span>
            <span className="pop-quiet-s">{tx("tray.quiet_s")}</span>
          </div>
        ) : (
          <>
            {showNeeds ? (
            <section className="pop-sec" aria-label={tx("side.needs")}>
              <h2 className="pop-h">
                {tx("side.needs")}{" "}
                <span className={active.length ? "n on" : "n"}>{active.length}</span>
              </h2>
              <PresenceRows rows={waitingPresence} snapshot={snapshot} anchor={snapshot.state.evaluated_at} />
              {top && topDecision && topOption ? (
                <div className="pop-ask">
                  <div className="pop-meta">
                    <span className="pop-meta-lead">
                      <ProjectAvatar
                        glyph={snapshot.state.projects[top.project]?.summary.glyph}
                        size="sm"
                        project={snapshot.state.projects[top.project]?.summary}
                      />
                      <span className="pop-meta-title" title={projectTitle(snapshot, top.project)}>
                        {projectTitle(snapshot, top.project)}
                      </span>
                      <span className="pop-meta-age">
                        {"· "}
                        {formatAgo(top.since, anchor)}
                      </span>
                    </span>
                    <NeedSnooze id={top.id} compact />
                  </div>
                  <button
                    type="button"
                    className="pop-q"
                    onClick={() => onOpen(top)}
                    title={topDecision.card.question}
                  >
                    {topDecision.card.question}
                  </button>
                  <button type="button" className="pop-rec" onClick={() => onOpen(top)}>
                    <Icon name={topOptionIcon} />
                    <span className="pop-rec-body">
                      <span className="pop-rec-lab">{topOption.label}</span>
                      {topOption.consequence ? <span className="pop-rec-why">{topOption.consequence}</span> : null}
                      <span className="pop-rec-foot">
                        <span>
                          <Icon name={RISK[topOption.reversibility].icon} />
                          {tx(RISK[topOption.reversibility].label)}
                        </span>
                        <span>
                          <Icon name="star" />
                          {tx("opt.recommended")}
                        </span>
                      </span>
                    </span>
                  </button>
                  <div className="pop-acts">
                    <button type="button" className="pop-opts-link" onClick={() => onOpen(top)}>
                      {tx("tray.options", { n: topDecision.card.options.length })}
                      <Icon name="chevron-right" />
                    </button>
                    <button
                      type="button"
                      className="btn sm primary"
                      onClick={() => void approve(top)}
                      disabled={!canMutate || pending}
                    >
                      {pending ? tx("tray.saving") : tx("tray.approve")}
                      <kbd>{shortcut("enter")}</kbd>
                    </button>
                  </div>
                </div>
              ) : lead ? (
                <>
                  <p className="pop-note">{tx("tray.no_one_key")}</p>
                  <div className="pop-row-wrap">
                    <button
                      type="button"
                      className="pop-row"
                      aria-label={tx("tray.open_in", { q: needQuestion(lead), p: lead.project })}
                      onClick={() => onOpen(lead)}
                    >
                      <Icon
                        name={KIND_ICON[lead.kind]}
                        className={lead.kind === "rescue" && isStopped(snapshot, lead) ? "cred" : "c2"}
                      />
                      <span className="pop-row-main">
                        <span className="pop-row-q">{needQuestion(lead)}</span>
                        <span className="pop-meta">
                          <span className="pop-meta-title" title={projectTitle(snapshot, lead.project)}>
                            {projectTitle(snapshot, lead.project)}
                          </span>
                          <span className="pop-meta-age">
                            {"· "}
                            {formatAgo(lead.since, anchor)}
                          </span>
                        </span>
                      </span>
                      <Icon name="chevron-right" className="c3" />
                    </button>
                    <NeedSnooze id={lead.id} compact />
                    {lead.kind === "rescue" ? <NeedDismiss id={lead.id} compact /> : null}
                  </div>
                </>
              ) : null}
              {more > 0 ? (
                <button type="button" className="pop-more-needs" data-testid="tray-more-needs" onClick={() => onOpen(null)}>
                  {more === 1 ? tx("tray.more_needs.one") : tx("tray.more_needs.other", { n: more })}
                  <Icon name="chevron-right" />
                </button>
              ) : null}
            </section>
            ) : null}
            {Object.values(snapshot.state.projects).map((project) => (
              <TrayPoints key={project.summary.slug} project={project} onOpen={onOpenPoint} />
            ))}
            {hasProgress ? (
              <>
                <TraySummary
                  moving={counts.movingSteps}
                  stalled={counts.stalledSteps}
                  quiet={counts.quietProjects}
                  animate={animate}
                  open={projectsOpen}
                  onToggle={() => setListOpen(!projectsOpen)}
                />
                <DisclosureMotion open={projectsOpen} mode="unmount" className="tray-projects m-disclosure">
                  <TrayWorking
                    moving={moving}
                    still={still}
                    quiet={quiet}
                    anchor={anchor}
                    roomy={!active.length}
                    animate={animate}
                    onOpenProject={openProject}
                  />
                </DisclosureMotion>
              </>
            ) : null}
          </>
        )}
      </div>
      <footer className="pop-foot">
        {latest && !pending ? (
          <button
            type="button"
            className={animate ? "foot-face foot-pill pop-update foot-in" : "foot-face foot-pill pop-update"}
            title={`${tx("update.available", { version: latest })} · ${tx("tray.updated", { t: localClock(anchor) })}`}
            onClick={openAbout}
          >
            <Icon name="package" />
            <span className="foot-text">{tx("update.tag", { version: latest })}</span>
          </button>
        ) : (
          <span className="pop-foot-left">
            <span className="faint" title={tx("tray.as_of", { ts: anchor })}>
              {pending ? tx("tray.saving") : tx("tray.updated", { t: localClock(anchor) })}
            </span>
          </span>
        )}
        <span className="pop-foot-acts">
          <button
            type="button"
            className="icon-btn pop-inbox"
            aria-label={mailUnread ? `${tx("side.inbox")} · ${tx("mb.unread_n", { n: mailUnread })}` : tx("side.inbox")}
            title={tx("side.inbox")}
            onClick={openInbox}
          >
            <Icon name="message-square" />
            {mailUnread ? <i className="inbox-dot" aria-hidden="true" /> : null}
          </button>
          <button type="button" className="btn" onClick={() => onOpen(null)}>
            {tx("tray.open_app")}
          </button>
        </span>
      </footer>
    </div>
  );
}
