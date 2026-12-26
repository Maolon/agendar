import { needQuestion, needReason } from "../i18n/msg";
import { shortcut } from "../state/shortcut";
import { tx, type MessageKey } from "../i18n";
import { useState, type ReactNode } from "react";
import { formatAgo, formatClockTime } from "../api/format";
import { closedStepNeeds, snoozedNeeds } from "../state/snooze";
import { boardCounts, isQuietProject, movingStepsOf, shownNeeds } from "../state/counts";
import { isActiveNeed } from "../state/claim";
import type {
  FeatureState,
  NeedsYouItem,
  ProjectState,
  ProjectSummary,
  Snapshot,
  Variance,
} from "../api/types";
import {
  agentsLine,
  byFreshness,
  etaText,
  isActive,
  isOverdue,
  lastActivity,
  projectFinishLabel,
  staleCount,
  watchingCount,
  totalAgents,
} from "../state/project";
import { demoGap, demoGapLine } from "../state/demoGap";
import { lateText } from "../state/now";
import { isRadarCandidate } from "../graph/display";
import { inboxCounts, inboxProjects } from "../state/mailbox";
import type { Selection } from "../state/ui";
import { DisclosureMotion } from "../motion";
import { FootStatus } from "./FootStatus";
import { Icon, type IconName } from "./Icon";
import { ProjectAvatar } from "./ProjectAvatar";

const VARIANCE_ORDER: Variance[] = ["rework", "stopped", "no_demo", "active", "quiet"];

export const WORKING_CAP = 4;

const VARIANCE_LABEL: Record<Exclude<Variance, "active">, { icon?: IconName; text: MessageKey }> = {
  rework: { icon: "refresh-cw", text: "variance.rework" },
  stopped: { icon: "pause-circle", text: "variance.stopped" },
  no_demo: { icon: "eye-off", text: "variance.no_demo" },
  quiet: { text: "variance.quiet" },
};

const NEED_ICON: Record<NeedsYouItem["kind"], IconName> = {
  decide: "git-branch",
  review: "package",
  confirm: "circle-dashed",
  rescue: "alert-triangle",
};

function isQuiet(snapshot: Snapshot, summary: ProjectSummary): boolean {
  const project = snapshot.state.projects[summary.slug];
  return project !== undefined && isQuietProject(project);
}

export function sidebarRows(snapshot: Snapshot, quietOpen: boolean): Selection[] {
  const needs = shownNeeds(snapshot);
  const visible = orderedProjects(snapshot).filter((summary) => quietOpen || !isQuiet(snapshot, summary));
  return [
    ...needs.map((item) => ({ kind: "need" as const, id: item.id })),
    ...visible.map((summary) => ({ kind: "project" as const, id: summary.slug })),
  ];
}

export function orderedProjects(snapshot: Snapshot): ProjectSummary[] {
  const summaries = Object.values(snapshot.state.projects)
    .map((project) => project.summary)
    .filter((summary) => !summary.archived);
  const firstNeed = (slug: string): number => {
    const needs = snapshot.needs.filter((item) => item.project === slug && isActiveNeed(item));
    if (!needs.length) return Number.POSITIVE_INFINITY;
    return Math.min(...needs.map((item) => Date.parse(item.since)).filter((value) => !Number.isNaN(value)));
  };
  return summaries.sort((a, b) => {
    const byVariance = VARIANCE_ORDER.indexOf(a.variance) - VARIANCE_ORDER.indexOf(b.variance);
    if (byVariance !== 0) return byVariance;
    const aNeed = firstNeed(a.slug);
    const bNeed = firstNeed(b.slug);
    if (aNeed !== bNeed) return aNeed < bNeed ? -1 : 1;
    return a.slug.localeCompare(b.slug);
  });
}

function needIcon(item: NeedsYouItem, snapshot: Snapshot): { icon: IconName; red: boolean } {
  const feature = item.node
    ? snapshot.state.projects[item.project]?.features[item.node]
    : undefined;
  const ended = feature?.claim ? feature.claim.state === "free" : feature?.liveness === "lost";
  return { icon: NEED_ICON[item.kind], red: item.kind === "rescue" && ended === true };
}

export function ProjectTrack({
  features,
  slug,
  motion,
  pulses,
}: {
  features: Record<string, FeatureState>;
  slug?: string;
  motion?: boolean;
  pulses?: ReadonlySet<string>;
}) {
  const rank = (feature: FeatureState): number =>
    feature.progress === "verified" || feature.progress === "done"
      ? 0
      : feature.progress === "doing"
        ? 1
        : feature.gate === "awaiting_decision" || feature.gate === "awaiting_upstream"
          ? 2
          : 3;
  const open = Object.values(features).filter((feature) => feature.progress !== "dropped");
  const touched = open.filter((feature) => feature.untouched !== true);
  const list = (touched.length ? touched : open).sort((a, b) => rank(a) - rank(b));
  if (!list.length) return null;
  const label = list
    .map((feature) => `${feature.title}: ${feature.progress}`)
    .join(" · ");
  const stateOf = (feature: FeatureState): string =>
    feature.progress === "verified" || feature.progress === "done"
      ? "d"
      : feature.progress === "doing"
        ? "w"
        : feature.gate === "awaiting_decision" || feature.gate === "awaiting_upstream"
          ? "h"
          : "";
  const isLive = (feature: FeatureState): boolean =>
    feature.progress === "doing" &&
    feature.gate === "open" &&
    feature.basis !== "tainted" &&
    feature.liveness === "live" &&
    !feature.paused;
  const isFlashing = (feature: FeatureState): boolean =>
    motion === true && slug !== undefined && pulses?.has(`${slug}/${feature.node}`) === true;
  if (list.length > 8 || list.every((feature) => stateOf(feature) === "d")) {
    const groups: { state: string; steps: FeatureState[] }[] = [];
    for (const feature of list) {
      const state = stateOf(feature);
      const last = groups[groups.length - 1];
      if (last && last.state === state) last.steps.push(feature);
      else groups.push({ state, steps: [feature] });
    }
    return (
      <span className="track dense" title={label} aria-label={label}>
        {groups.map((group) => (
          <i
            key={group.state || "p"}
            data-count={group.steps.length}
            style={{ flexGrow: group.steps.length }}
            className={`${group.state || "p"}${group.steps.some(isLive) ? " live" : ""}${
              group.steps.some(isFlashing) ? " blink" : ""
            }`}
          />
        ))}
      </span>
    );
  }
  return (
    <span className="track" title={label} aria-label={label}>
      {list.map((feature) => (
        <i
          key={feature.node}
          className={`${stateOf(feature)}${isLive(feature) ? " live" : ""}${
            isFlashing(feature) ? " blink" : ""
          }`}
        />
      ))}
    </span>
  );
}

function NeedRow({
  item,
  snapshot,
  selected,
  onSelect,
}: {
  item: NeedsYouItem;
  snapshot: Snapshot;
  selected: boolean;
  onSelect: () => void;
}) {
  const icon = needIcon(item, snapshot);
  const age = formatAgo(item.since, snapshot.state.evaluated_at);
  return (
    <button
      type="button"
      className="row"
      title={needQuestion(item)}
      aria-current={selected}
      data-row={`need:${item.id}`}
      onClick={onSelect}
    >
      <Icon name={icon.icon} className={icon.red ? "cred" : "c2"} />
      <span style={{ minWidth: 0 }}>
        <span className="t" title={needReason(item) || needQuestion(item)}>
          {needQuestion(item)}
        </span>
        <span className="s">
          <ProjectAvatar
            glyph={snapshot.state.projects[item.project]?.summary.glyph}
            size="sm"
            project={snapshot.state.projects[item.project]?.summary}
          />
          {item.project}
          {item.reason ? (
            <span className="why" title={needReason(item)}>
              {needReason(item)}
            </span>
          ) : null}
        </span>
      </span>
      <span className="tr">
        {item.stalled_agents > 0 ? (
          <span className="bots" aria-hidden="true">
            {Array.from({ length: Math.min(item.stalled_agents, 3) }, (_, index) => (
              <span key={index}>
                <Icon name="bot" />
              </span>
            ))}
          </span>
        ) : null}
        {age}
      </span>
    </button>
  );
}

export function shortFinish(eta: string): string {
  if (eta.endsWith(" left")) return eta.slice(0, -" left".length);
  const parts = eta.split("–");
  if (parts.length < 2 || !/\d:\d\d/.test(eta)) return eta;
  const end = parts[parts.length - 1]?.trim() ?? eta;
  return eta.startsWith("~") ? `~${end}` : end;
}

const HOUR_MS = 3_600_000;

function compactAhead(ms: number): string {
  const hours = Math.max(1, Math.round(ms / HOUR_MS));
  return hours < 24 ? `~${tx("time.hour", { n: hours })}` : `~${tx("time.day", { n: Math.round(hours / 24) })}`;
}

function movingStepFinish(project: ProjectState): string {
  let latest: number | undefined;
  for (const feature of Object.values(project.features)) {
    if (!isActive(feature) || feature.paused || !feature.eta || feature.eta.paused || feature.eta.late_by_s > 0) continue;
    const at = Date.parse((feature.eta.likely_finish ?? feature.eta.agent_finish).latest);
    if (!Number.isNaN(at) && (latest === undefined || at < latest)) latest = at;
  }
  return latest === undefined ? "" : `~${formatClockTime(new Date(latest).toISOString())}`;
}

export function sidebarEta(project: ProjectState, now: string): string {
  const label = projectFinishLabel(project);
  const finish = project.stats?.forecast?.finish;
  if (!finish) return label ? shortFinish(label) : "";
  const lo = Date.parse(finish.earliest);
  const hi = Date.parse(finish.latest);
  const at = Date.parse(now);
  if ([lo, hi, at].some(Number.isNaN)) return label ? shortFinish(label) : "";
  const sprawls = hi - lo > 12 * HOUR_MS || new Date(hi).toDateString() !== new Date(at).toDateString();
  if (!sprawls) return `~${formatClockTime(finish.latest)}`;
  return movingStepFinish(project) || (hi > at ? compactAhead(hi - at) : shortFinish(label));
}

function VarianceLabel({ variance }: { variance: Exclude<Variance, "active"> }) {
  const { icon, text } = VARIANCE_LABEL[variance];
  return (
    <span className="pvar">
      {icon ? <Icon name={icon} className="c2" /> : null}
      {tx(text)}
    </span>
  );
}

function ProjectRow({
  project,
  anchor,
  selected,
  motion,
  pulses,
  onSelect,
}: {
  project: ProjectState;
  anchor: string;
  selected: boolean;
  motion?: boolean;
  pulses?: ReadonlySet<string>;
  onSelect: () => void;
}) {
  const summary = project.summary;
  const variance = summary.variance;
  const full = projectFinishLabel(project);
  const eta = sidebarEta(project, anchor);
  const features = Object.values(project.features);
  const working = features.filter(isActive).length;
  const watching = watchingCount(project);
  const overdue = features.filter(isOverdue).length;
  const stale = staleCount(project);
  const gap = working + overdue > 0 ? demoGap(project) : null;
  const unverified = gap?.over && !gap.review ? gap : null;
  const why = unverified ? demoGapLine(unverified) : undefined;
  const staleLabel =
    stale === 1 ? tx("side.stale_title.one") : tx("side.stale_title.other", { n: stale });
  const needs = summary.needs_count;
  const etaChip = eta ? (
    <span className="pe" title={full || eta}>
      <Icon name={eta === tx("eta.paused") ? "pause-circle" : "clock"} />
      <span className="pe-full">{eta}</span>
    </span>
  ) : null;
  const hasWorkingBadge = needs === 0 && working > 0;
  let status: ReactNode;
  if (working > 0) {
    status = hasWorkingBadge ? (
      etaChip
    ) : (
      <>
        <span className="pst on">{tx("side.status.working", { n: working })}</span>
        {etaChip}
      </>
    );
  } else if (etaChip) {
    status = etaChip;
  } else if (watching > 0 && variance !== "stopped") {
    status = <span className="pst watching">{tx("side.status.watching", { n: watching })}</span>;
  } else if (variance === "stopped" || variance === "quiet") {
    status = <VarianceLabel variance={variance} />;
  } else if (overdue > 0) {
    status = <span className="pst amber">{tx("side.status.overdue", { n: overdue })}</span>;
  } else {
    status = <span className="pst">{tx("side.status.idle")}</span>;
  }
  return (
    <button
      type="button"
      className="row prow prow2"
      title={summary.title}
      aria-description={why}
      aria-current={selected}
      data-row={`project:${summary.slug}`}
      onClick={onSelect}
    >
      <ProjectAvatar glyph={summary.glyph} project={summary} />
      <span className="prow-body">
        <span className="prow-l1">
          <span className="t" title={summary.title}>
            {summary.title}
          </span>
          {needs > 0 ? (
            <span
              className="pneed"
              title={needs === 1 ? tx("side.needs_pill.one") : tx("side.needs_pill.other", { n: needs })}
            >
              {needs}
            </span>
          ) : working > 0 ? (
            <span
              className="pwork"
              title={
                working === 1
                  ? tx("side.working_pill_title.one")
                  : tx("side.working_pill_title.other", { n: working })
              }
            >
              <i className={motion ? "breath" : ""} aria-hidden="true" />
              {working}
            </span>
          ) : null}
        </span>
        <span className="prow-l2">
          {features.some((feature) => feature.progress !== "dropped") ? (
            <ProjectTrack features={project.features} slug={summary.slug} motion={motion} pulses={pulses} />
          ) : null}
          {status}
          <span className="pbadges">
            {variance === "rework" ? <VarianceLabel variance="rework" /> : null}
            {stale > 0 ? (
              <span className="pstale" role="img" aria-label={staleLabel} title={staleLabel}>
                <span aria-hidden="true">{tx("side.stale", { n: stale })}</span>
              </span>
            ) : null}
            {unverified ? (
              <span className="punv" title={why}>
                {tx("side.unverified", { d: lateText(unverified.limitS) })}
              </span>
            ) : null}
          </span>
        </span>
      </span>
    </button>
  );
}

export interface WorkingStep {
  project: ProjectState;
  feature: FeatureState;
}

export function workingSteps(projects: readonly ProjectState[]): WorkingStep[] {
  const fresh = byFreshness(() => undefined);
  return projects
    .flatMap((project) => movingStepsOf(project).map((feature) => ({ project, feature })))
    .sort((a, b) => fresh(a.feature, b.feature));
}

export type NowSection = "needs" | "moving" | "stalled";

function JumpRow({
  section,
  label,
  count,
  tone,
  motion,
  onJump,
}: {
  section: NowSection;
  label: string;
  count: number;
  tone: "need" | "live" | "plain";
  motion?: boolean | undefined;
  onJump: (section: NowSection) => void;
}) {
  const lead =
    tone === "live" ? (
      <i className={`wdot${motion ? " breath" : ""}`} aria-hidden="true" />
    ) : (
      <Icon name={tone === "need" ? "hand" : "pause-circle"} className="c2" />
    );
  return (
    <button
      type="button"
      className="row side-jump"
      data-jump={section}
      aria-label={tx("side.jump", { label, n: count })}
      title={tx("side.jump", { label, n: count })}
      onClick={() => onJump(section)}
    >
      {lead}
      <span className="t">{label}</span>
      <span className={tone === "need" ? "side-jump-n on" : "side-jump-n"}>{count}</span>
    </button>
  );
}

function WorkingNow({
  steps,
  anchor,
  motion,
  onOpen,
}: {
  steps: WorkingStep[];
  anchor: string;
  motion?: boolean;
  onOpen: (step: WorkingStep) => void;
}) {
  if (!steps.length) return null;
  const more = steps.length - WORKING_CAP;
  return (
    <div className="wnow" data-testid="working-now">
      <div className="gh" style={{ marginTop: 6 }}>
        {tx("side.working_now")} <span className="n">{steps.length}</span>
      </div>
      {steps.slice(0, WORKING_CAP).map((step) => {
        const last = lastActivity(step.feature);
        const when = Number.isNaN(last)
          ? etaText(step.feature, anchor)
          : formatAgo(new Date(last).toISOString(), anchor);
        return (
          <button
            type="button"
            key={`${step.project.summary.slug}/${step.feature.node}`}
            className="row wrow"
            title={`${step.feature.title} · ${step.project.summary.title}`}
            data-working={`${step.project.summary.slug}/${step.feature.node}`}
            onClick={() => onOpen(step)}
          >
            <i className={`wdot${motion ? " breath" : ""}`} aria-hidden="true" />
            <span className="wbody">
              <span className="t">{step.feature.title}</span>
              <span className="s">
                <span className="wproj">{step.project.summary.title}</span>
                {when ? <span className="wwhen">{when}</span> : null}
              </span>
            </span>
          </button>
        );
      })}
      {more > 0 ? <div className="wmore">{tx("side.working_more", { n: more })}</div> : null}
    </div>
  );
}

function InboxRow({ snapshot, selected, onSelect }: { snapshot: Snapshot; selected: boolean; onSelect: () => void }) {
  const { unread } = inboxCounts(inboxProjects(snapshot));
  return (
    <button type="button" className="row side-inbox" data-row="inbox" aria-current={selected} onClick={onSelect}>
      <Icon name="message-square" className="c2" />
      <span className="t">{tx("side.inbox")}</span>
      {unread ? (
        <span className="tr inbox-pill unread" title={tx("mb.unread_n", { n: unread })}>
          {unread}
        </span>
      ) : null}
    </button>
  );
}

interface SidebarProps {
  snapshot: Snapshot;
  selection: Selection | null;
  quietOpen: boolean;
  motion?: boolean;
  pulses?: ReadonlySet<string>;
  onSelect: (selection: Selection | null) => void;
  onJump?: (section: NowSection) => void;
  onSelectStep?: (project: string, node: string) => void;
  onToggleQuiet: () => void;
  onOpenSettings?: () => void;
  settingsOpen?: boolean;
}

export function Sidebar({
  snapshot,
  selection,
  quietOpen,
  motion,
  pulses,
  onSelect,
  onJump,
  onSelectStep,
  onToggleQuiet,
  onOpenSettings,
  settingsOpen = false,
}: SidebarProps) {
  const needs = shownNeeds(snapshot);
  const onNow = selection === null;
  const counts = boardCounts(snapshot);
  const snoozed = snoozedNeeds(snapshot);
  const [snoozedOpen, setSnoozedOpen] = useState(false);
  const closed = closedStepNeeds(snapshot);
  const [closedOpen, setClosedOpen] = useState(false);
  const projects = orderedProjects(snapshot);
  const shownProjects = projects.filter((summary) => !isQuiet(snapshot, summary));
  const quiet = projects.filter((summary) => isQuiet(snapshot, summary));
  const projectRow = (summary: ProjectSummary) => {
    const project = snapshot.state.projects[summary.slug];
    if (!project) return null;
    return (
      <ProjectRow
        key={summary.slug}
        project={project}
        anchor={snapshot.state.evaluated_at}
        selected={selection?.kind === "project" && selection.id === summary.slug}
        motion={motion}
        pulses={pulses}
        onSelect={() => onSelect({ kind: "project", id: summary.slug })}
      />
    );
  };
  const archived = Object.values(snapshot.state.projects)
    .filter((project) => project.summary.archived)
    .sort((a, b) => a.summary.title.localeCompare(b.summary.title));
  const [archivedOpen, setArchivedOpen] = useState(false);
  const live = projects
    .map((summary) => snapshot.state.projects[summary.slug])
    .filter((project): project is ProjectState => project !== undefined);
  const agents = agentsLine(totalAgents(live)) ?? tx("agents.none");
  const health = snapshot.local.health;
  const moving = projects.some((summary) => {
    const project = snapshot.state.projects[summary.slug];
    if (!project) return false;
    return Object.values(project.features).some(isRadarCandidate);
  });

  const jump = (section: NowSection) => onJump?.(section);

  return (
    <aside className="side" data-now={onNow ? "" : undefined}>
      <div className="side-drag" data-tauri-drag-region="deep" aria-hidden="true" />
      <div className="side-scroll">
        <nav className="side-nav" aria-label={tx("side.nav")}>
          <button
            type="button"
            className="row side-home"
            data-row="home"
            aria-current={selection === null}
            onClick={() => onSelect(null)}
          >
            <Icon name="radar" className="c2" />
            <span className="t">{tx("side.overview")}</span>
          </button>
          <InboxRow
            snapshot={snapshot}
            selected={selection?.kind === "inbox"}
            onSelect={() => onSelect({ kind: "inbox" })}
          />
          <button type="button" className="row" data-row="resources" aria-current={selection?.kind==="resources"}
            onClick={()=>onSelect({kind:"resources",id:"resources"})}>
            <Icon name="box" className="c2"/><span className="t">{tx("proj.tab.resources")}</span>
          </button>
        </nav>
        {onNow ? (needs.length || counts.stalledSteps ? (
          <div className="side-jumps" role="group" aria-label={tx("side.sections")} data-testid="side-jumps">
            {needs.length ? (
              <JumpRow section="needs" label={tx("side.needs")} count={needs.length} tone="need" onJump={jump} />
            ) : null}
            {counts.stalledSteps ? (
              <JumpRow section="stalled" label={tx("now.atRisk")} count={counts.stalledSteps} tone="plain" onJump={jump} />
            ) : null}
          </div>
        ) : null) : needs.length ? (
          <>
            <div className="gh">
              {tx("side.needs")} <span className="n on">{needs.length}</span>
            </div>
            {needs.map((item) => (
              <NeedRow
                key={item.id}
                item={item}
                snapshot={snapshot}
                selected={selection?.kind === "need" && selection.id === item.id}
                onSelect={() => onSelect({ kind: "need", id: item.id })}
              />
            ))}
          </>
        ) : (
          <div className="gh side-needs-empty" title={tx("side.nothing")}>
            {tx("side.needs")} <span className="n">· 0</span>
          </div>
        )}
        {snoozed.length ? (
          <>
            <button type="button" className="more" onClick={() => setSnoozedOpen((open) => !open)}>
              {snoozedOpen ? tx("side.snoozed_hide") : tx("side.snoozed", { n: snoozed.length })}
            </button>
            <DisclosureMotion open={snoozedOpen} mode="unmount" className="side-reveal m-disclosure">
              {snoozed.map((item) => (
                <NeedRow
                  key={item.id}
                  item={item}
                  snapshot={snapshot}
                  selected={selection?.kind === "need" && selection.id === item.id}
                  onSelect={() => onSelect({ kind: "need", id: item.id })}
                />
              ))}
            </DisclosureMotion>
          </>
        ) : null}
        {closed.length && !onNow ? (
          <>
            <button type="button" className="more" onClick={() => setClosedOpen((open) => !open)}>
              {closedOpen ? tx("side.closed_hide") : tx("side.closed", { n: closed.length })}
            </button>
            <DisclosureMotion open={closedOpen} mode="unmount" className="side-reveal m-disclosure">
              {closed.map((item) => (
                <NeedRow
                  key={item.id}
                  item={item}
                  snapshot={snapshot}
                  selected={selection?.kind === "need" && selection.id === item.id}
                  onSelect={() => onSelect({ kind: "need", id: item.id })}
                />
              ))}
            </DisclosureMotion>
          </>
        ) : null}
        {onNow ? null : (
          <WorkingNow
            steps={workingSteps(live)}
            anchor={snapshot.state.evaluated_at}
            motion={motion}
            onOpen={(step) =>
              onSelectStep
                ? onSelectStep(step.project.summary.slug, step.feature.node)
                : onSelect({ kind: "project", id: step.project.summary.slug })
            }
          />
        )}
        <div className="gh" style={{ marginTop: 6 }}>
          {tx("side.projects")} <span className="n">{projects.length}</span>
        </div>
        {shownProjects.map(projectRow)}
        <DisclosureMotion open={quietOpen && quiet.length > 0} mode="unmount" className="side-reveal m-disclosure">
          {quiet.map(projectRow)}
        </DisclosureMotion>
        {quiet.length ? (
          <button type="button" className="more" aria-expanded={quietOpen} onClick={onToggleQuiet}>
            {quietOpen ? tx("side.quiet_hide") : tx("side.quiet_more", { n: quiet.length })}
            <Icon name="chevron-right" className={quietOpen ? "more-chev open" : "more-chev"} />
          </button>
        ) : null}
        {archived.length ? (
          <>
            <button
              type="button"
              className="more"
              aria-expanded={archivedOpen}
              onClick={() => setArchivedOpen((open) => !open)}
            >
              {archivedOpen ? tx("side.archived_hide") : tx("side.archived", { n: archived.length })}
              <Icon name="chevron-right" className={archivedOpen ? "more-chev open" : "more-chev"} />
            </button>
            <DisclosureMotion open={archivedOpen} mode="unmount" className="side-reveal m-disclosure">
              {archived.map((project) => (
                <ProjectRow
                  key={project.summary.slug}
                  project={project}
                  anchor={snapshot.state.evaluated_at}
                  selected={selection?.kind === "project" && selection.id === project.summary.slug}
                  motion={false}
                  onSelect={() => onSelect({ kind: "project", id: project.summary.slug })}
                />
              ))}
            </DisclosureMotion>
          </>
        ) : null}
      </div>
      <div className="side-foot">
        <span className="foot-status">
          <span className="foot-item foot-agents" title={agents}>
            {moving ? <span className="radar" aria-hidden="true" /> : null}
            <span className="foot-text">{agents}</span>
          </span>
          <FootStatus snapshot={snapshot} onOpenAbout={() => onSelect({ kind: "settings", id: "about" })} />
          {health !== "healthy" ? <span className="foot-item c3">{health}</span> : null}
        </span>
        {onOpenSettings ? (
          <button
            type="button"
            className="settings-btn"
            aria-label={tx("side.settings")}
            title={tx("side.settings_title", { key: shortcut("mod+,") })}
            aria-current={settingsOpen ? "page" : undefined}
            onClick={onOpenSettings}
          >
            <Icon name="settings" />
          </button>
        ) : null}
      </div>
    </aside>
  );
}
