import { useContext, useRef, useState, type ReactNode } from "react";
import { Copy } from "lucide-react";
import { needQuestion } from "../i18n/msg";
import { shortcut } from "../state/shortcut";
import { tx, type MessageKey } from "../i18n";
import { formatAge, formatAgo, formatClockTime, newRequestId } from "../api/format";
import { ClientContext } from "../api/store";
import type {
  NeedsYouItem,
  Preferences,
  ProjectState,
  ProjectSummary,
  Snapshot,
  StudioMode,
  ThemePack,
} from "../api/types";
import { AgentStudio, localizedStudioLabels, type AgentStudioLabels } from "../components/AgentStudio";
import { ActivityFeed } from "../components/ActivityFeed";
import { NowWork } from "../components/NowWork";
import "../styles/now.css";
import { Icon } from "../components/Icon";
import { PresenceRows } from "../components/PresenceRows";
import { CorrectionMark } from "../components/CorrectionMark";
import { CopyText } from "../components/CopyText";
import { ProjectAvatar } from "../components/ProjectAvatar";
import { StepDrop } from "../components/StepDrop";
import { canReopen, StepReopen } from "../components/StepInspector";
import { WakeAction } from "../components/WakeAction";
import { isWatching } from "../state/moving";
import { liveProjects } from "../state/counts";
import { canDrop } from "../state/drop";
import {
  DONE_CAP,
  boardEmpty,
  dueText,
  lateText,
  nowBoard,
  stalledCount,
  type StalledGroup,
  type NeedRow,
  type StalledStep,
} from "../state/now";
import type { Selection } from "../state/ui";
import { useOpenInbox } from "../state/mailbox";

const AGENT_TEXT: Record<StalledStep["agent"], MessageKey> = {
  quiet: "dash.agent.quiet",
  lost: "dash.agent.lost",
  none: "dash.agent.none",
  paused: "dash.agent.paused",
  sent_back: "dash.agent.sent_back",
  silent: "dash.agent.silent",
  abandoned: "dash.agent.abandoned",
};

export function stalledText(step: StalledStep, anchor: string): string {
  if ((step.agent === "silent" || step.agent === "abandoned") && step.since) {
    const age = formatAge(step.since, anchor);
    if (step.agent === "abandoned" && age === tx("time.just_now")) return tx("dash.agent.abandoned_now");
    return tx(AGENT_TEXT[step.agent], { d: age });
  }
  return tx(step.agent === "silent" ? "dash.agent.quiet" : step.agent === "abandoned" ? "dash.agent.none" : AGENT_TEXT[step.agent]);
}

interface BriefProps {
  snapshot: Snapshot;
  onSelect: (selection: Selection) => void;
  motion?: boolean;
  canMutate?: boolean;
  onRefresh?: () => void;
  activePack?: ThemePack | undefined;
  onPreferences?: (preferences: Preferences) => void;
  hideStudio?: boolean;
}

function studioLabels(): AgentStudioLabels {
  return localizedStudioLabels();
}

function BriefStudio({
  snapshot,
  motion,
  canMutate,
  activePack,
  onSelect,
  onPreferences,
}: {
  snapshot: Snapshot;
  motion: boolean;
  canMutate: boolean;
  activePack?: ThemePack | undefined;
  onSelect: (selection: Selection) => void;
  onPreferences?: ((preferences: Preferences) => void) | undefined;
}) {
  const client = useContext(ClientContext);
  const openInbox = useOpenInbox();
  const pending = useRef(false);
  const mode = snapshot.preferences.studio_mode ?? "off";
  if (mode === "off") return null;
  async function changeMode(next: StudioMode): Promise<void> {
    if (!client || !canMutate || pending.current || next === mode) return;
    pending.current = true;
    try {
      const data = await client.setPreferences({
        request_id: newRequestId(),
        expected_revision: snapshot.preferences.revision,
        studio_mode: next,
      });
      onPreferences?.(data.preferences);
    } catch {
    } finally {
      pending.current = false;
    }
  }
  return (
    <AgentStudio
      mode={mode}
      snapshot={snapshot}
      motion={motion}
      activePack={activePack}
      onSelect={onSelect}
      onOpenInbox={
        openInbox ? (project, threadId) => openInbox(threadId ? { project, threadId } : { project }) : undefined
      }
      onModeChange={client && canMutate ? (next) => void changeMode(next) : undefined}
      labels={studioLabels()}
    />
  );
}

const START_COMMANDS: { command: string; hint: MessageKey }[] = [
  { command: "agendar bind --yes", hint: "dash.start.bind" },
  { command: "agendar init", hint: "dash.start.init" },
];

function FirstSteps({ first, onOpenAgents }: { first: boolean; onOpenAgents: () => void }) {
  return (
    <section className="dash-start" data-testid="first-steps" aria-labelledby="dash-start-title">
      <h3 className="dash-start-t" id="dash-start-title">
        {first ? tx("dash.start.title") : tx("agents.none")}
      </h3>
      <p className="dash-start-s">{tx("dash.start.body")}</p>
      <ol className="dash-start-steps" aria-label={tx("dash.start.steps")}>
        {START_COMMANDS.map((step, index) => (
          <li key={step.command}>
            <span className="dash-start-n" aria-hidden="true">
              {index + 1}
            </span>
            <CopyText
              value={step.command}
              className="dash-start-cmd"
              label={
                <>
                  <code>{step.command}</code>
                  <Copy size={13} aria-hidden="true" />
                </>
              }
            />
            <span className="dash-start-hint">{tx(step.hint)}</span>
          </li>
        ))}
      </ol>
      <div className="dash-start-foot">
        <span>{tx("dash.start.or")}</span>
        <button type="button" className="btn" onClick={onOpenAgents}>
          <Icon name="settings" />
          {tx("dash.start.open_agents")}
        </button>
      </div>
    </section>
  );
}

function StalledPause({
  need,
  title,
  canMutate,
  onRefresh,
}: {
  need: NeedsYouItem;
  title: string;
  canMutate: boolean;
  onRefresh?: (() => void) | undefined;
}) {
  const client = useContext(ClientContext);
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const request = useRef<string | null>(null);
  if (!client) return null;
  async function pause(): Promise<void> {
    if (!client || pending) return;
    setPending(true);
    setFailure(null);
    const id = request.current ?? newRequestId();
    request.current = id;
    try {
      await client.resolveRescue({
        request_id: id,
        item_id: need.id,
        expected_rescue_revision: need.revision,
        action: "pause",
      });
      request.current = null;
      onRefresh?.();
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : tx("tray.failed"));
      onRefresh?.();
    } finally {
      setPending(false);
    }
  }
  return (
    <>
      <button
        type="button"
        className="link step-act"
        aria-label={`${tx("dash.act.pause")} · ${title}`}
        disabled={!canMutate || pending}
        onClick={() => void pause()}
      >
        {pending ? tx("dash.act.pausing") : tx("dash.act.pause")}
      </button>
      {failure ? (
        <span className="error" role="alert">
          {failure}
        </span>
      ) : null}
    </>
  );
}

function GroupWake({
  snapshot,
  slug,
  canMutate,
  onRefresh,
}: {
  snapshot: Snapshot;
  slug: string;
  canMutate: boolean;
  onRefresh?: (() => void) | undefined;
}) {
  const client = useContext(ClientContext);
  const project = snapshot.state.projects[slug];
  if (!client || !project) return null;
  return (
    <WakeAction
      project={project}
      snapshot={snapshot}
      anchor={snapshot.state.evaluated_at}
      canMutate={canMutate}
      onRefresh={() => onRefresh?.()}
      className="dash-wake"
    />
  );
}

function StalledActions({
  step,
  project,
  need,
  canMutate,
  onRefresh,
}: {
  step: StalledStep;
  project: ProjectState;
  need: NeedsYouItem | undefined;
  canMutate: boolean;
  onRefresh?: (() => void) | undefined;
}) {
  const client = useContext(ClientContext);
  const feature = step.feature;
  const free = canReopen(feature);
  const pause = need !== undefined && !feature.paused;
  const drop = canDrop(feature);
  if (!client || (!free && !pause && !drop)) return null;
  return (
    <span className="dash-acts" role="group" aria-label={tx("dash.act.label", { x: feature.title })}>
      {free ? (
        <span title={tx("dash.act.free_title")}>
          <StepReopen
            project={project}
            feature={feature}
            canMutate={canMutate}
            onRefresh={() => onRefresh?.()}
            label={tx("dash.act.free")}
          />
        </span>
      ) : null}
      {pause ? <StalledPause need={need} title={feature.title} canMutate={canMutate} onRefresh={onRefresh} /> : null}
      {drop ? <StepDrop project={project} feature={feature} canMutate={canMutate} onRefresh={onRefresh} /> : null}
    </span>
  );
}

function Avatar({ project }: { project: ProjectSummary }) {
  return <ProjectAvatar glyph={project.glyph} project={project} size="sm" />;
}

function Section({ id, title, hint, children }: { id: string; title: string; hint?: string; children: ReactNode }) {
  return (
    <section className="dash-sec" data-dash={id}>
      <h3 className="dash-h">
        {title}
        {hint ? <span className="dash-hint">{hint}</span> : null}
      </h3>
      {children}
    </section>
  );
}

function NeedLine({ row, anchor, onSelect }: { row: NeedRow; anchor: string; onSelect: BriefProps["onSelect"] }) {
  const extra: string[] = [];
  if (row.holds.length) {
    const first = row.holds[0]!;
    extra.push(tx("dash.holds", { what: row.holds.length > 1 ? `${first} +${row.holds.length - 1}` : first }));
  }
  if (row.waiting.length) {
    const first = row.waiting[0]!;
    extra.push(tx("dash.waiting_answer", { what: row.waiting.length > 1 ? `${first} +${row.waiting.length - 1}` : first }));
  }
  if (row.defaultAt) {
    const t = formatClockTime(row.defaultAt);
    extra.push(row.defaultLabel ? tx("dash.default", { label: row.defaultLabel, t }) : tx("dash.default_rec", { t }));
  }
  return (
    <button
      type="button"
      className="dash-li"
      data-need={row.need.id}
      onClick={() => onSelect({ kind: "need", id: row.need.id })}
    >
      <span className="dash-you" aria-hidden="true">
        <Icon name="hand" />
      </span>
      <span className="dash-main">
        <span className="dash-t" title={needQuestion(row.need)}>
          {needQuestion(row.need)}
        </span>
        {extra.length ? <span className="dash-sub">{extra.join(" · ")}</span> : null}
      </span>
      <span className="dash-meta">
        {row.project ? `${row.project.title} · ` : ""}
        {formatAgo(row.need.since, anchor)}
      </span>
    </button>
  );
}

function StalledLine({
  step,
  slug,
  anchor,
  onSelect,
  actions,
}: {
  step: StalledStep;
  slug: string;
  anchor: string;
  onSelect: BriefProps["onSelect"];
  actions?: ReactNode;
}) {
  const correction = step.feature.correction;
  const dot = step.agent === "lost" ? "lost" : step.agent === "quiet" || step.agent === "silent" ? "quiet" : "none";
  return (
    <div className="dash-row" data-stalled={step.feature.node}>
      <button
        type="button"
        className={`dash-li stalled${step.agent === "abandoned" ? " abandoned" : ""}`}
        data-feat={`${slug}/${step.feature.node}`}
        data-agent={step.agent}
        onClick={() =>
          onSelect(step.needId ? { kind: "need", id: step.needId } : { kind: "project", id: slug })
        }
      >
        {dot === "none" ? (
          <span className={`dash-dot ${dot}`} aria-hidden="true" />
        ) : (
          <Icon name="alert-triangle" className={dot === "lost" ? "dash-warn stop" : "dash-warn"} />
        )}
        <span className="dash-tcell">
          <span className="dash-t" title={step.feature.title}>
            {step.feature.title}
          </span>
          {correction ? <CorrectionMark correction={correction} /> : null}
        </span>
        <span className="dash-badge">
          {step.lateS > 0 ? (
            <span className="chip dash-chip late">{tx("dash.late", { d: lateText(step.lateS) })}</span>
          ) : step.due ? (
            <span className="chip dash-chip">{tx("dash.due", { t: dueText(step.due, anchor) })}</span>
          ) : null}
        </span>
        <span className="dash-meta">{step.blocking ? `${tx("now.blocks")} · ` : ""}{stalledText(step, anchor)}</span>
      </button>
      {actions}
    </div>
  );
}

function riskPreview(groups: StalledGroup[], limit: number): StalledGroup[] {
  const impact = (step: StalledStep) => Number(step.blocking || step.missedDeadline || step.feature.kind === "watch");
  const top = new Set(groups.flatMap((group) => group.steps)
    .sort((a, b) => impact(b) - impact(a) || b.lateS - a.lateS).slice(0, limit));
  return groups.map((group) => ({ ...group, steps: group.steps.filter((step) => top.has(step)) }))
    .filter((group) => group.steps.length > 0);
}

export function Brief({
  snapshot,
  onSelect,
  motion = false,
  canMutate = false,
  onRefresh,
  activePack,
  onPreferences,
  hideStudio = false,
}: BriefProps) {
  const { preferences, state, local } = snapshot;
  const anchor = state.evaluated_at;
  const board = nowBoard(snapshot);
  const presence = snapshot.presence ?? [];
  const looked = preferences.last_looked_at ? formatAgo(preferences.last_looked_at, anchor) : "";
  const stalled = stalledCount(board);
  const accepted = board.done.filter((item) => item.kind === "accepted").length;
  const finished = board.done.length - accepted;
  const firstNeed = board.needs[0]?.need;
  const [closedOpen, setClosedOpen] = useState(false);
  const [allDone, setAllDone] = useState(false);
  const [allNeeds, setAllNeeds] = useState(false);
  const [allRisks, setAllRisks] = useState(false);
  const preview = 2;
  const needLimit = board.needs.length === preview + 1 ? board.needs.length : preview;
  const projects = liveProjects(snapshot);
  const watches = projects.flatMap((project) => Object.values(project.features)
    .filter(isWatching).map((feature) => ({ feature, project: project.summary })));
  const released = board.unattended.reduce((n, group) => n + group.steps.length, 0);
  const projectCount = new Set(board.moving.map((step) => step.project.slug)).size;

  const [activityOpen, setActivityOpen] = useState(false);
  const history = projects.filter((project) => project.activity?.length);
  const heading = <div className="now-heading">
    <h2 className="h">{tx("dash.title")}</h2>
    {history.length > 0 && <button type="button" className="btn" aria-expanded={activityOpen}
      onClick={() => setActivityOpen(!activityOpen)}>{tx("proj.activity")}</button>}
  </div>;
  const activity = activityOpen && history.length > 0 && <Section id="activity" title={tx("proj.activity")}>
    {history.map((project) => <details className="now-fold" key={project.summary.slug}>
      <summary>{project.summary.title}</summary>
      <ActivityFeed items={project.activity} project={project.summary.slug} state={project} anchor={anchor}
        onOpenNeed={(id) => onSelect({ kind: "need", id })}
        onOpenPoint={(point) => onSelect({ kind: "project", id: project.summary.slug, point })} />
    </details>)}
  </Section>;
  const studio = hideStudio ? null : (
    <BriefStudio
      snapshot={snapshot}
      motion={motion}
      canMutate={canMutate}
      activePack={activePack}
      onSelect={onSelect}
      onPreferences={onPreferences}
    />
  );

  if (boardEmpty(board) && !presence.length && !watches.length) {
    const connected = projects.some((project) => project.summary.active_agents > 0);
    return (
      <div className="view dash">
        {studio}
        <div>
          {heading}
          <p className="dash-quiet">
            {tx("dash.all_quiet")}
            {local.health !== "healthy" ? tx("brief.local", { health: local.health }) : ""}
          </p>
        </div>
        {activity}
        {connected || history.length ? (
          <p className="dash-quiet-sub">{tx("dash.quiet_connected")}</p>
        ) : (
          <FirstSteps
            first={projects.length === 0}
            onOpenAgents={() => onSelect({ kind: "settings", id: "agents" })}
          />
        )}
      </div>
    );
  }

  const parts: ReactNode[] = [];
  if (board.needs.length) parts.push(<b key="needs">{board.needs.length === 1 ? tx("dash.needs.one") : tx("dash.needs.other", { n: board.needs.length })}</b>);
  if (stalled) parts.push(<b key="risk" className="now-late">{tx("now.risk", { n: stalled })}</b>);
  if (board.moving.length) parts.push(<b key="moving">{tx(projectCount === 1 ? "now.oneProject" : "now.projects", { n: board.moving.length, p: projectCount })}</b>);
  else if (!presence.length && !watches.length) parts.push(<span key="idle">{tx("now.idle")}</span>);
  if (watches.length) parts.push(<span key="watch">{tx("now.watching")} · {watches.length}</span>);
  if (local.health !== "healthy") parts.push(<span key="health">{tx("brief.local", { health: local.health })}</span>);
  else if (!stalled && !board.needs.length) parts.push(<span key="clear">{tx("dash.needs.none")}</span>);
  if (accepted) parts.push(<span key="accepted">{tx("dash.accepted", { n: accepted })}</span>);
  if (finished) parts.push(<span key="finished">{tx("dash.finished", { n: finished })}</span>);

  const doneShown = allDone ? board.done : board.done.slice(0, DONE_CAP);
  const doneMore = board.done.length - DONE_CAP;

  return (
    <div className="view dash">
      {studio}
      <div>
        {heading}
        <p className="dash-sum" data-testid="dash-summary">
          {parts.flatMap((part, index) => (index ? [<span key={`sep${index}`}> · </span>, part] : [part]))}
        </p>
      </div>

      {activity}
      {board.needs.length ? (
        <Section id="needs" title={tx("dash.sec.needs")}>
          <div className="dash-list">
            {board.needs.slice(0, allNeeds ? undefined : needLimit).map((row) => (
              <NeedLine key={row.need.id} row={row} anchor={anchor} onSelect={onSelect} />
            ))}
          </div>
          {firstNeed ? (
            <div className="acts" style={{ justifyContent: "flex-start" }}>
              <button
                type="button"
                className="btn primary"
                onClick={() => onSelect({ kind: "need", id: firstNeed.id })}
              >
                {tx("brief.start")} <kbd>{shortcut("mod+enter")}</kbd>
              </button>
              {board.needs.length > needLimit && <button type="button" className="more" aria-expanded={allNeeds} onClick={() => setAllNeeds(!allNeeds)}>
                {allNeeds ? tx("rep.less") : tx("dash.more", { n: board.needs.length - needLimit })}
              </button>}
            </div>
          ) : null}
        </Section>
      ) : null}

      {board.closed.length ? (
        <div className="dash-closed">
          <button type="button" className="more" onClick={() => setClosedOpen((open) => !open)}>
            {closedOpen ? tx("side.closed_hide") : tx("side.closed", { n: board.closed.length })}
          </button>
          {closedOpen ? (
            <div className="dash-list">
              {board.closed.map((row) => (
                <NeedLine key={row.need.id} row={row} anchor={anchor} onSelect={onSelect} />
              ))}
            </div>
          ) : null}
        </div>
      ) : null}

      {stalled > 0 && <Section id="stalled" title={tx("now.atRisk")}>
        {attentionList(allRisks ? board.stalled : riskPreview(board.stalled, preview))}
        {stalled > preview && <button type="button" className="more" aria-expanded={allRisks} onClick={() => setAllRisks(!allRisks)}>
          {allRisks ? tx("rep.less") : tx("dash.more", { n: stalled - preview })}
        </button>}
      </Section>}

      {board.moving.length > 0 && <Section id="moving" title={tx("dash.sec.moving")}>
        <NowWork steps={board.moving} anchor={anchor} onSelect={onSelect} />
      </Section>}
      {presence.length > 0 && <Section id="presence" title={tx("pres.label")}>
        <PresenceRows rows={presence} snapshot={snapshot} anchor={anchor} />
      </Section>}

      {watches.length > 0 && <Section id="watching" title={tx("now.watching")}>
        {watches.map(({ feature, project }) => <button type="button" key={`${project.slug}/${feature.node}`} className="dash-li"
          onClick={() => onSelect({ kind: "project", id: project.slug })}>
          <Avatar project={project} />
          <span className="dash-main"><span className="dash-t">{feature.title}</span>
            {feature.watch_for && <span className="dash-sub">{tx("now.watch_condition", { cond: feature.watch_for })}</span>}
          </span>
          <span className="dash-meta">{project.title}</span>
        </button>)}
      </Section>}
      {board.done.length ? (
        <Section id="done" title={tx("dash.sec.done")} {...(looked ? { hint: tx("dash.looked", { ago: looked }) } : {})}>
          <div className="dash-list">{doneRows()}</div>
          {doneMore > 0 && <button type="button" className="more" aria-expanded={allDone} onClick={() => setAllDone(!allDone)}>
            {allDone ? tx("rep.less") : tx("dash.more", { n: doneMore })}
          </button>}
        </Section>
      ) : null}

      {released > 0 && <details className="now-fold" data-dash="unattended">
        <summary>{tx("now.backlog", { n: released, p: board.unattended.length })}</summary>
        {attentionList(board.unattended)}
      </details>}
      {board.next.length > 0 && <details className="now-fold" data-dash="next">
        <summary>{tx("dash.sec.next")}</summary>
        <div className="dash-list">{nextRows()}</div>
      </details>}
    </div>
  );

  function attentionList(groups: StalledGroup[]) {
    return <div className="dash-list">
            {groups.map((group) => (
              <div key={group.project.slug} className="dash-grp" data-project={group.project.slug}>
                <div className="dash-grp-row">
                  <button
                    type="button"
                    className="dash-grp-h"
                    onClick={() => onSelect({ kind: "project", id: group.project.slug })}
                  >
                    <Avatar project={group.project} />
                    <span className="dash-grp-t">{group.project.title}</span>
                    {group.risks.map((risk) => (
                      <span key={risk.text} className={`chip dash-chip ${risk.level}`} title={risk.why}>
                        {risk.text}
                      </span>
                    ))}
                  </button>
                  <GroupWake snapshot={snapshot} slug={group.project.slug} canMutate={canMutate} onRefresh={onRefresh} />
                </div>
                {group.steps.map((step) => {
                  const project = state.projects[group.project.slug];
                  return (
                    <StalledLine
                      key={step.feature.node}
                      step={step}
                      slug={group.project.slug}
                      anchor={anchor}
                      onSelect={onSelect}
                      actions={
                        project ? (
                          <StalledActions
                            step={step}
                            project={project}
                            need={step.needId ? snapshot.needs.find((need) => need.id === step.needId) : undefined}
                            canMutate={canMutate}
                            onRefresh={onRefresh}
                          />
                        ) : null
                      }
                    />
                  );
                })}
              </div>
            ))}
          </div>;
  }

  function doneRows() {
    return doneShown.map((item) => (
              <button
                type="button"
                key={item.key}
                className="dash-li"
                onClick={() => onSelect({ kind: "project", id: item.project.slug })}
              >
                <span className="dash-check" aria-hidden="true">
                  <Icon name="check" />
                </span>
                <span className="dash-t" title={item.title}>
                  {item.title}
                </span>
                <span className="dash-meta">
                  {item.project.title} ·{" "}
                  {item.kind === "accepted"
                    ? item.ts
                      ? tx("dash.accepted_ago", { ago: formatAgo(item.ts, anchor) })
                      : tx("dash.accepted_plain")
                    : item.ts
                      ? tx("dash.finished_ago", { ago: formatAgo(item.ts, anchor) })
                      : tx("dash.finished_plain")}
                </span>
              </button>
            ));
  }

  function nextRows() {
    return board.next.map((item) => (
              <button
                type="button"
                key={item.project.slug}
                className="dash-li"
                data-feat={`${item.project.slug}/${item.feature.node}`}
                onClick={() => onSelect({ kind: "project", id: item.project.slug })}
              >
                <Avatar project={item.project} />
                <span className="dash-t" title={item.feature.title}>
                  {item.feature.title}
                </span>
                <span className="dash-meta">
                  {item.project.title}
                  {item.more ? ` · +${item.more}` : ""}
                </span>
              </button>
            ));
  }
}
