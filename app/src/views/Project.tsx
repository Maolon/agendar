import { tx } from "../i18n";
import { useEffect, useMemo, useRef, useState } from "react";
import { formatAgo, newRequestId } from "../api/format";
import { useClient } from "../api/store";
import type { PresenceRow, ProjectState, Snapshot } from "../api/types";
import type { MotionPulse } from "../graph/motion";
import { playableUnblock } from "../graph/motion";
import type { AnswerAction } from "../state/answer";
import { liveAssumptions } from "../state/assumptions";
import { useProjectGraphs } from "../state/graph";
import type { InboxSelection, ProjectTab, UnblockPlay } from "../state/ui";
import { rememberedThreads, saveProjectPage } from "../state/lastPage";
import { Assumptions } from "../components/Assumptions";
import { ChangeAnswer, canChangeAnswer } from "../components/ChangeAnswer";
import { EvidenceCards } from "../components/EvidenceCard";
import { ArchiveToggle, FeatureEditor, GoalEditor } from "../components/Agenda";
import { graphNodeElementId } from "../components/Graph";
import { DecisionPoints, word } from "../components/DecisionPoints";
import { ActivityFeed, activityKey } from "../components/ActivityFeed";
import { StepInspector } from "../components/StepInspector";
import { ReportCards } from "../components/Reports";
import { Fold } from "../components/Fold";
import { pointLive } from "../state/points";
import { formatDurationCompact } from "../state/agentsAnalytics";
import { NeedButtons, NowCards, isNow } from "../components/NowCards";
import { useSnooze } from "../state/snooze";
import { isActiveNeed, isInfoNeed } from "../state/claim";
import { PlanMap } from "../components/PlanMap";
import { planOutline } from "../graph/lanes";
import { DemoGapNote } from "../components/DemoGapNote";
import { ProjectOverview } from "../components/ProjectOverview";
import { Corrections } from "../components/Corrections";
import { ProjectStatsRow, type StatKey } from "../components/ProjectStatsRow";
import { Icon } from "../components/Icon";
import { PolicyPanel } from "../components/PolicyPanel";
import { ProjectAvatar } from "../components/ProjectAvatar";
import { calibrationLine, etaClaims, gateLabel, planSteps, PROGRESS_LABEL } from "../state/project";
import { formatDeadline } from "../state/agenda";
import { droppedLabel } from "../state/drop";
import { InboxNavContext, useOpenInbox } from "../state/mailbox";
import { StepDrop } from "../components/StepDrop";
import { MailboxView } from "./MailboxView";
import { Resources, ResourceSummary } from "./Resources";
import { ProjectAgentsView } from "./ProjectAgentsView";
import { ProjectStage, useProjectTabChange } from "../motion/ProjectStage";

export interface ProjectProps {
  snapshot?: Snapshot;
  initialTab?: ProjectTab;
  pointFocus?: string | undefined;
  tab?: ProjectTab;
  onTabChange?: (tab: ProjectTab) => void;
  project: ProjectState;
  presence?: PresenceRow[];
  anchor: string;
  canMutate: boolean;
  agentsOpen: boolean;
  onToggleAgents: () => void;
  onOpenNeed?: (needId: string) => void;
  onRefresh?: () => void;
  selectedNode?: string | undefined;
  onSelectNode?: (node: string | null) => void;
  onOpenCard?: (needId: string) => void;
  action: AnswerAction;
  motion: boolean;
  pulses: MotionPulse[];
  pulseToken: number;
  pulseAges: Readonly<Record<string, string>>;
  unblock: UnblockPlay | null;
  onUnblockPlayed: (answerId: string) => void;
}

export function Project({
  snapshot,
  initialTab,
  pointFocus,
  tab: controlledTab,
  onTabChange,
  project,
  presence,
  anchor,
  canMutate,
  agentsOpen,
  onToggleAgents,
  onOpenNeed,
  onRefresh,
  selectedNode,
  onSelectNode,
  onOpenCard,
  action,
  motion,
  pulses,
  pulseToken,
  pulseAges,
  unblock,
  onUnblockPlayed,
}: ProjectProps) {
  const [pointTarget, setPointTarget] = useState<{ id: string } | null>(null);
  const snooze = useSnooze();
  const client = useClient();
  const [repo, setRepo] = useState("");
  const [linkState, setLinkState] = useState<{ text: string; error: boolean } | null>(null);
  const [marked, setMarked] = useState<{ node: string; key: string } | null>(null);
  const [edited, setEdited] = useState<
    Record<string, { fields: string[]; event: string }>
  >({});
  const summary = project.summary;
  const openInbox = useOpenInbox();
  const [localTab, setLocalTab] = useState<ProjectTab>(initialTab ?? "radar");
  const tab: ProjectTab = snapshot ? (controlledTab ?? localTab) : "radar";
  const [meter,setMeter] = useState<string>();
  const [agent,setAgent] = useState<string>();
  const [agentsJump, setAgentsJump] = useState<{ stat: StatKey; token: number } | null>(null);
  const radarScrollRef = useRef<number>(0);
  const setTab = (next: ProjectTab): void => {
    if (tab === "radar" && next !== "radar") {
      const scroller = document.querySelector<HTMLElement>(".main");
      if (scroller) radarScrollRef.current = scroller.scrollTop;
    }
    if (next !== "agents") setAgent(undefined);
    if (next !== "resources") setMeter(undefined);
    if (controlledTab === undefined) setLocalTab(next);
    onTabChange?.(next);
    if (next === "radar" && tab === "agents") {
      window.requestAnimationFrame?.(() => {
        const scroller = document.querySelector<HTMLElement>(".main");
        if (scroller) scroller.scrollTop = radarScrollRef.current;
      });
    }
  };
  const switchTab = useProjectTabChange(tab, setTab);
  const openAgentsFromStat = (stat: StatKey): void => {
    setAgentsJump((cur) => ({ stat, token: (cur?.token ?? 0) + 1 }));
    setTab("agents");
    selectNode(null);
  };
  const [threadSel, setThreadSel] = useState<InboxSelection>(() => rememberedThreads(summary.slug));
  useEffect(() => {
    saveProjectPage(summary.slug, { threadId: threadSel.threadId, tag: threadSel.tag });
  }, [summary.slug, threadSel.threadId, threadSel.tag]);
  const openProjectThreads = (target?: { project?: string; threadId?: string; compose?: boolean; composeNode?: string }) => {
    if (snapshot && (!target?.project || target.project === summary.slug)) {
      setThreadSel({ kind: "inbox", ...target, project: summary.slug });
      setTab("threads");
      selectNode(null);
      return;
    }
    openInbox?.(target);
  };
  const features = Object.values(project.features);
  const steps = planSteps(project.features);
  const decisions = Object.values(project.decisions);
  const [changing, setChanging] = useState<string | null>(null);
  const changingDecision = changing ? project.decisions[changing] : undefined;
  const pendingReview = Object.values(project.deliveries).filter(
    (delivery) => project.features[delivery.node]?.progress !== "dropped" && !delivery.superseded_by && delivery.review === "pending" &&
      !project.needs_you.some((n) => n.kind === "review" && n.source === delivery.id && (snooze?.dismissed(n.id) || !isActiveNeed(n))),
  );
  const sessions = Object.values(project.sessions);
  const graphs = useProjectGraphs(client, [summary.slug], anchor);
  const graph = graphs[summary.slug];
  const planGraph = useMemo(() => graph ?? planOutline(project.features), [graph, project.features]);
  const [untouchedSignal, setUntouchedSignal] = useState(0);
  const assumptions = liveAssumptions(project, anchor);
  const needs = project.needs_you.filter((n) => isActiveNeed(n) && !snooze?.dismissed(n.id) &&
    !pendingReview.some((d) => d.id === n.source) &&
    !assumptions.some((a) => a.decision.id === n.source || a.receipt.id === n.source));
  const attention = needs.length || pendingReview.length || assumptions.length ||
    Object.values(project.points ?? {}).some((p) => pointLive(project, p));
  const elapsed = project.stats?.running_elapsed_ms;
  const selectedFeature =
    selectedNode && selectedNode.startsWith("feature:")
      ? project.features[selectedNode.slice("feature:".length)]
      : undefined;
  const graphPlay = useMemo(() => {
    if (!unblock || unblock.played) return null;
    const playable = playableUnblock(unblock, summary.slug, Date.now());
    if (!playable) return null;
    return { ...playable, played: false };
  }, [summary.slug, unblock]);

  function selectNode(node: string | null): void {
    onSelectNode?.(node);
    if (!node) return;
    window.requestAnimationFrame?.(() => {
      document.getElementById(graphNodeElementId(node))?.scrollIntoView?.({ block: "nearest" });
    });
  }

  async function linkRepository(): Promise<void> {
    const path = repo.trim();
    if (!path) {
      setLinkState({ text: tx("proj.repo_choose"), error: true });
      return;
    }
    try {
      const data = await client.linkRepo({
        request_id: newRequestId(),
        repo: path,
        project: summary.slug,
      });
      setLinkState({ text: tx("proj.linked", { repo: data.repo, project: data.project }), error: false });
      setRepo("");
    } catch (cause) {
      setLinkState({
        text: cause instanceof Error ? cause.message : tx("proj.repo_failed"),
        error: true,
      });
    }
  }

  const tabs = snapshot ? (
    <div className="ptabs" role="tablist" aria-label={summary.title}>
      <button
        type="button"
        role="tab"
        className="ptab"
        data-project-tab="radar"
        aria-selected={tab === "radar"}
        onClick={(event) => switchTab(event.currentTarget, "radar")}
      >
        <Icon name="radar" size={13} />
        {tx("proj.tab.radar")}
      </button>
      <button
        type="button"
        role="tab"
        className="ptab"
        data-project-tab="threads"
        aria-selected={tab === "threads"}
        data-unread={summary.mail_unread_replies ? "true" : undefined}
        onClick={(event) => switchTab(event.currentTarget, "threads")}
      >
        <Icon name="message-square" size={13} />
        {tx("proj.tab.threads")}
        {summary.mail_unread_replies ? (
          <span className="ptab-pill unread">{summary.mail_unread_replies}</span>
        ) : null}
      </button>
      <button
        type="button"
        role="tab"
        className="ptab"
        data-project-tab="agents"
        aria-selected={tab === "agents"}
        onClick={(event) => switchTab(event.currentTarget, "agents")}
      >
        <Icon name="bot" size={13} />
        {tx("proj.tab.agents")}
      </button>
      <button type="button" role="tab" className="ptab" data-project-tab="resources" aria-selected={tab==="resources"}
        onClick={event=>switchTab(event.currentTarget,"resources")}>
        <Icon name="box" size={13}/>{tx("proj.tab.resources")}
      </button>
    </div>
  ) : null;

  if (snapshot && tab === "threads") {
    return (
      <ProjectStage tab={tab}>
      <div className="view pthreads">
        <MailboxView
          snapshot={snapshot}
          selection={{ ...threadSel, project: summary.slug }}
          canMutate={canMutate}
          embedded
          header={
            <>
              <ProjectAvatar glyph={summary.glyph} project={summary} />
              <h2 className="chan-title" title={summary.title}>
                {summary.title}
              </h2>
              {summary.archived ? <span className="archived-tag">Archived</span> : null}
              {tabs}
            </>
          }
          onNavigate={(next) => setThreadSel({ ...next, project: summary.slug })}
          onOpenProject={() => setTab("radar")}
          onOpenStep={(_slug, node) => {
            setTab("radar");
            selectNode(`feature:${node}`);
          }}
          onRefresh={() => onRefresh?.()}
        />
      </div>
      </ProjectStage>
    );
  }

  if (snapshot && tab === "resources") {
    return <ProjectStage tab={tab}><div className="view pradar">
      <div className="phead"><ProjectAvatar glyph={summary.glyph} project={summary}/><h2>{summary.title}</h2></div>
      {tabs}
      <Resources now={snapshot.state.evaluated_at} projects={[project]} pool={Object.values(snapshot.state.projects)} canMutate={canMutate} refresh={onRefresh} focus={meter}
        openAgent={id=>{setAgent(id);setTab("agents");}}/>
    </div></ProjectStage>;
  }
  if (snapshot && tab === "agents") {
    return (
      <ProjectStage tab={tab}>
        <ProjectAgentsView
          initialSession={agent}
          openResource={key=>{setMeter(key);setTab("resources");}}
          project={project}
          snapshot={snapshot}
          {...(presence?.length ? { presence } : {})}
          anchor={anchor}
          initialStat={agentsJump?.stat ?? null}
          jumpToken={agentsJump?.token ?? 0}
          tabs={tabs}
          onOpenStep={(node) => {
            setTab("radar");
            selectNode(`feature:${node}`);
          }}
          onOpenThread={(target) => openProjectThreads(target)}
          {...(onOpenNeed ? { onOpenNeed } : {})}
          onBackToRadar={() => setTab("radar")}
        />
      </ProjectStage>
    );
  }

  return (
    <ProjectStage tab={tab}>
    <div className={`view pradar${selectedFeature ? " inspecting" : ""}`}>
      <div className="phead">
        <ProjectAvatar glyph={summary.glyph} size="lg" project={summary} />
        <div>
          <h2>{summary.title}</h2>
          <p>{summary.brief || tx("proj.no_brief")}</p>
          <GoalEditor
            key={summary.slug}
            project={project}
            canMutate={canMutate}
            {...(edited.goal ? { editedEvent: edited.goal.event } : {})}
            onEdited={(event) =>
              setEdited((current) => ({ ...current, goal: { fields: ["goal"], event } }))
            }
            {...(onRefresh ? { onRefresh } : {})}
          />
        </div>
        <div className="phead-acts">
          {summary.archived ? <span className="archived-tag">Archived</span> : null}
          {!snapshot && openInbox ? (
            <button
              type="button"
              className="btn sm phead-inbox"
              data-unread={summary.mail_unread_replies ? "true" : undefined}
              title={summary.mail_unread_replies ? tx("mb.unread_n", { n: summary.mail_unread_replies }) : undefined}
              onClick={() => openInbox({ project: summary.slug })}
            >
              <Icon name="message-square" size={13} />
              {tx("side.inbox")}
              {summary.mail_unread_replies ? <i className="inbox-dot" aria-hidden="true" /> : null}
            </button>
          ) : null}
          <ArchiveToggle
            project={project}
            canMutate={canMutate}
            {...(onRefresh ? { onRefresh } : {})}
          />
        </div>
      </div>

      {tabs}

      <InboxNavContext.Provider value={openProjectThreads}>
      <div className="pband">
        <ProjectOverview
          project={project}
          motion={motion}
          {...(graph === null ? {} : { onOpenUntouched: () => setUntouchedSignal((n) => n + 1) })}
          extra={
            <Corrections
              project={project}
              anchor={anchor}
              canMutate={canMutate}
              onOpenNeed={onOpenNeed}
              onRefresh={onRefresh}
            />
          }
        />
        <ProjectStatsRow compactRail
          stats={project.stats}
          project={project}
          {...(snapshot ? { onSelectStat: openAgentsFromStat } : {})}
        />
        {elapsed !== undefined && elapsed >= 0 && <span className="ghint">
          {word("Elapsed since earliest active step", "当前在做步骤自最早开始已过", "目前進行中步驟自最早開始已過")} · {formatDurationCompact(elapsed)}
        </span>}
        {snapshot && <ResourceSummary project={project} pool={Object.values(snapshot.state.projects)} open={()=>setTab("resources")}/>}
        <DemoGapNote project={project} />
      </div>

      {attention ? <div className="sec">
        <div className="sec-h"><h3>{tx("dash.sec.needs")}</h3></div>
        {needs.length > 0 && <div className="now"><NeedButtons needs={needs} anchor={anchor} onOpenNeed={onOpenNeed} /></div>}
        {pendingReview.length ? (
          <div className="tl-pending" aria-label={tx("tl.pending_review")} role="group">
            <span className="tl-pending-h">
              <Icon name="eye" />
              {tx("tl.pending_review")}
            </span>
            <EvidenceCards
              project={summary.slug}
              deliveries={pendingReview}
              needs={project.needs_you}
              {...(onOpenNeed ? { onOpenNeed } : {})}
            />
          </div>
        ) : null}
      </div> : null}
      {assumptions.length ? (
        <div className="sec">
          <div className="sec-h">
            <h3>{tx("proj.assumptions")}</h3>
            <span className="ghint">{`${assumptions.length} to confirm`}</span>
          </div>
          <Assumptions project={project} anchor={anchor} canMutate={canMutate} action={action} />
        </div>
      ) : null}

      <DecisionPoints project={project} focus={pointFocus} target={pointTarget} canMutate={canMutate} onRefresh={onRefresh} />

      {features.some(isNow) || presence?.length ? (
      <div className="sec sec-now">
        <div className="sec-h">
          <h3>{tx("proj.now")}</h3>
        </div>
        <NowCards
          project={project}
          {...(presence?.length ? { observed: presence } : {})}
          anchor={anchor}
          needs={[]}
          stoppedRows={Object.fromEntries(
            project.needs_you
              .filter((need) => need.kind === "rescue" && need.node && (isInfoNeed(need) || snooze?.dismissed(need.id)))
              .map((need) => [need.node as string, need.id]),
          )}
          selected={selectedNode ?? null}
          onSelect={selectNode}
          pulseAges={pulseAges}
          motion={motion}
          canMutate={canMutate}
          onRefresh={onRefresh}
          onMark={(feature, item) => {
            setMarked({ node: feature.node, key: activityKey(item) });
            selectNode(`feature:${feature.node}`);
          }}
          {...(onOpenNeed ? { onOpenNeed } : {})}
        />
      </div>

      ) : null}

      {steps.length || unblock || selectedNode ? (
      <div className="sec">
        <div className="sec-h">
          <h3>{tx("proj.plan")}</h3>
          <span className="ghint">
            {selectedNode ? (
              <button type="button" className="link" onClick={() => selectNode(null)}>
                {tx("proj.show_all")}
              </button>
            ) : null}
          </span>
        </div>
        {graph === null ? (
          <>
            <div className="muted-note">The dependency graph is not available right now.</div>
            <ol className="steps">
              {steps.map(({ feature, depth }, index) => {
                const claims = etaClaims(feature, anchor);
                return (
                  <li
                    key={feature.node}
                    className="step"
                    data-step-node={feature.node}
                    data-depth={depth}
                    style={{ marginLeft: `${Math.min(depth, 5) * 14}px` }}
                  >
                    <span className="sn" aria-hidden="true">
                      {index + 1}
                    </span>
                    <span className="sbody">
                      <span className="stitle">
                        {feature.title}
                        <span className="node">{feature.node}</span>
                      </span>
                      <span className="smeta" title={claims.title}>
                        {feature.paused ? tx("proj.paused_pre") : ""}
                        {feature.progress === "dropped" ? droppedLabel(feature) : PROGRESS_LABEL[feature.progress]} ·{" "}
                        {gateLabel(feature.gate)}
                        {feature.deadline ? tx("proj.due", { d: formatDeadline(feature.deadline) }) : ""}
                        {claims.text ? ` · ${claims.text}` : ""} · priority {feature.priority}
                      </span>
                    </span>
                    <span className="step-acts">
                      <FeatureEditor
                        key={`${summary.slug}:${feature.node}:${feature.field_revisions.title ?? ""}:${
                          feature.field_revisions.deadline ?? ""
                        }:${feature.field_revisions.priority ?? ""}`}
                        project={project}
                        feature={feature}
                        canMutate={canMutate}
                        {...(edited[`feature:${feature.node}`]
                          ? { edited: edited[`feature:${feature.node}`]! }
                          : {})}
                        onEdited={(fields, event) =>
                          setEdited((current) => ({
                            ...current,
                            [`feature:${feature.node}`]: { fields, event },
                          }))
                        }
                        {...(onRefresh ? { onRefresh } : {})}
                      />
                      <StepDrop
                        key={`drop:${summary.slug}:${feature.node}`}
                        project={project}
                        feature={feature}
                        canMutate={canMutate}
                        onRefresh={onRefresh}
                      />
                    </span>
                  </li>
                );
              })}
            </ol>
          </>
        ) : (
          <PlanMap
            graph={planGraph}
            outline={!graph}
            project={project}
            selected={selectedNode ?? null}
            onSelect={selectNode}
            onOpenNeed={(needId) => (onOpenCard ?? onOpenNeed)?.(needId)}
            motion={motion}
            pulses={pulses}
            pulseToken={pulseToken}
            play={graphPlay}
            onPlayed={onUnblockPlayed}
            canMutate={canMutate}
            onRefresh={onRefresh}
            untouchedSignal={untouchedSignal}
          />
        )}
        {unblock && unblock.project === summary.slug ? (
          <div className="unblock-state" role="status">
            <Icon name={unblock.phase === "acked" ? "check" : "clock"} className="c2" />
            <span>
              {unblock.phase === "acked"
                ? tx("proj.acked")
                : tx("proj.awaiting_ack")}
            </span>
          </div>
        ) : null}
        <div className="calib">
          <Icon name="clock" />
          <span>{calibrationLine(summary.calibration)}</span>
        </div>
      </div>
      ) : null}

      {project.reports?.length ? (
        <div className="sec">
          <ReportCards project={summary.slug} reports={project.reports} anchor={anchor} heading={tx("proj.reports")} />
        </div>
      ) : null}

      {project.activity?.length ? (
      <div className="sec">
        <div className="sec-h">
          <h3>{tx("proj.activity")}</h3>
        </div>
        <ActivityFeed
          project={summary.slug}
          onOpenPoint={(id) => setPointTarget({ id })}
          items={project.activity}
          state={project}
          anchor={anchor}
          focus={selectedFeature?.node ?? null}
          onSelectNode={(node) => selectNode(`feature:${node}`)}
          {...(onOpenNeed ? { onOpenNeed } : {})}
        />
      </div>
      ) : null}

      <Fold
        title={tx("proj.more", { d: decisions.length, r: project.rules.length, a: sessions.length })}
      >
      <div className="sec">
          <div className="sec-h">
            <h3>{tx("proj.decisions")}</h3>
          </div>
          {decisions.length ? (
            <div className="stubs">
              {decisions.map((decision) => {
                const receipt = decision.effective_receipt
                  ? project.receipts[decision.effective_receipt]
                  : undefined;
                return (
                  <span className="stub" key={decision.id} data-decision-stub={decision.id}>
                    <span className="who">
                      <Icon name={receipt?.source === "human" ? "user" : "bot"} />
                    </span>
                    <span className="perf" />
                    <span className="what">{receipt?.chose.label ?? decision.card.question}</span>
                    {canChangeAnswer(decision) ? (
                      <button
                        type="button"
                        className="link stub-change"
                        aria-label={tx("chg.action_aria", { q: decision.card.question })}
                        aria-expanded={changing === decision.id}
                        disabled={!canMutate}
                        onClick={() =>
                          setChanging((open) => (open === decision.id ? null : decision.id))
                        }
                        data-change-open={decision.id}
                      >
                        {tx("chg.action")}
                      </button>
                    ) : null}
                  </span>
                );
              })}
            </div>
          ) : (
            <div className="muted-note">No decisions yet.</div>
          )}
          {changingDecision && canChangeAnswer(changingDecision) ? (
            <ChangeAnswer
              key={changingDecision.id}
              project={project}
              decision={changingDecision}
              canMutate={canMutate}
              action={action}
              onClose={() => setChanging(null)}
            />
          ) : null}
        </div>
  
        <div className="sec">
          <div className="sec-h">
            <h3>{tx("proj.rules")}</h3>
          </div>
          {project.rules.length ? (
            <div className="rules">
              {project.rules.map((rule) => (
                <div key={rule.value.rule_id}>
                  <Icon name="shield" />
                  <span>{rule.value.text}</span>
                  {rule.value.enabled ? null : <span className="muted">off</span>}
                </div>
              ))}
            </div>
          ) : (
            <div className="muted-note">No house rules yet.</div>
          )}
        </div>
  
        <div className="sec">
          <div className="sec-h">
            <h3>{tx("proj.policy")}</h3>
            <span className="ghint">
              Revision <span className="mono">{project.policy.revision.slice(0, 8)}</span>
            </span>
          </div>
          <PolicyPanel
            project={project}
            canMutate={canMutate}
            {...(onRefresh ? { onRefresh } : {})}
          />
        </div>
  
        <div className="sec">
          <div className="sec-h">
            <h3>{tx("proj.repos")}</h3>
          </div>
          <p className="muted-note">
            Link this project to a repository folder so CLI commands and hooks resolve it from the
            session directory instead of an environment variable.
          </p>
          <div className="form-row">
            <label htmlFor="link-repo">{tx("proj.repo_path")}</label>
            <input
              id="link-repo"
              type="text"
              placeholder={tx("proj.repo_placeholder")}
              value={repo}
              onChange={(event) => setRepo(event.target.value)}
            />
            <button type="button" className="btn" onClick={() => void linkRepository()}>
              <Icon name="link" />
              {tx("proj.link_repo")}
            </button>
          </div>
          {linkState ? (
            <p className="setup-note" role={linkState.error ? "alert" : "status"}>
              {linkState.text}
            </p>
          ) : null}
        </div>
  
        <div className="sec">
          <button type="button" className="agents-t" onClick={onToggleAgents} aria-expanded={agentsOpen}>
            <Icon name="terminal" />
            {sessions.length ? tx("proj.agents", { n: sessions.length }) : tx("proj.agents_none")}
            {sessions.length ? <Icon name="chevron-right" /> : null}
          </button>
          {agentsOpen && sessions.length ? (
            <div className="agents">
              {sessions.map((session) => (
                <div key={session.id}>
                  <Icon name={session.liveness === "live" ? "radio" : "eye-off"} className="c2" />
                  <span className="host">{session.host}</span>
                  <span>{session.harness.replace("_", " ")}</span>
                  <span>{session.current_node ?? tx("proj.no_node")}</span>
                  <span className="muted">
                    {tx("proj.last_event", { ago: formatAgo(session.last_event_ts, anchor) })}
                    {session.liveness === "lost" ? tx("proj.lost") : ""}
                  </span>
                </div>
              ))}
            </div>
          ) : null}
        </div>
      </Fold>

      {selectedFeature ? (
        <StepInspector
          onOpenPoint={(id) => { selectNode(null); setPointTarget({ id }); }}
          project={project}
          feature={selectedFeature}
          anchor={anchor}
          canMutate={canMutate}
          onClose={() => selectNode(null)}
          onSelectNode={(node) => selectNode(`feature:${node}`)}
          onRefresh={onRefresh}
          onOpenNeed={onOpenNeed}
          highlight={marked?.node === selectedFeature.node ? marked.key : null}
          editor={
            <FeatureEditor
              key={`${summary.slug}:${selectedFeature.node}:${selectedFeature.field_revisions.title ?? ""}:${
                selectedFeature.field_revisions.deadline ?? ""
              }:${selectedFeature.field_revisions.priority ?? ""}`}
              project={project}
              feature={selectedFeature}
              canMutate={canMutate}
              {...(edited[`feature:${selectedFeature.node}`]
                ? { edited: edited[`feature:${selectedFeature.node}`]! }
                : {})}
              onEdited={(fields, event) =>
                setEdited((current) => ({
                  ...current,
                  [`feature:${selectedFeature.node}`]: { fields, event },
                }))
              }
              {...(onRefresh ? { onRefresh } : {})}
            />
          }
        />
      ) : null}
      </InboxNavContext.Provider>
    </div>
    </ProjectStage>
  );
}
