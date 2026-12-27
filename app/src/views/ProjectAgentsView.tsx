import { useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactNode } from "react";
import { PresenceSurface } from "../motion";
import { tx } from "../i18n";
import { formatClockTime } from "../api/format";
import type { PresenceRow, ProjectState, Snapshot } from "../api/types";
import { harnessLabel } from "../components/NowCards";
import { ProjectAvatar } from "../components/ProjectAvatar";
import { word } from "../components/DecisionPoints";
import { ProjectStatsRow, type StatKey } from "../components/ProjectStatsRow";
import { AgentsDrill, type DrillSelection } from "../components/AgentsDrill";
import { agentCounts } from "../state/project";
import {
  AGENTS_WINDOWS,
  buildAgentsTable,
  compactCount,
  contextPerRequest,
  defaultExpanded,
  formatDurationCompact,
  formatEstimate,
  formatRatio,
  formatUsd,
  headerNumbers,
  modelLines,
  newTokens,
  parseMs,
  priceChart,
  priceMix,
  ratios as buildRatios,
  shortId,
  shortModel,
  sourceHosts,
  stepLines,
  visibleRows,
  windowData,
  type AgentNow,
  type AgentRow,
  type AgentsWindow,
  type StepLine,
  type Usage,
} from "../state/agentsAnalytics";
import "../styles/agents-tab.css";

export interface ProjectAgentsViewProps {
  initialSession?: string | undefined;
  openResource?: ((key:string)=>void) | undefined;
  project: ProjectState;
  snapshot?: Snapshot;
  presence?: PresenceRow[];
  anchor: string;
  initialStat?: StatKey | null;
  jumpToken?: number;
  tabs: ReactNode;
  onOpenStep: (node: string) => void;
  onOpenThread: (target: { project?: string; threadId?: string }) => void;
  onOpenNeed?: (needId: string) => void;
  onBackToRadar: () => void;
}

type SectionId = "agents" | "price" | "steps";

const EMPTY = "—";
const STEPS_SHOWN = 8;

function sectionOf(stat: StatKey): SectionId {
  return stat === "agents" ? "agents" : stat === "tokens" ? "price" : "steps";
}

function windowName(win: AgentsWindow): string {
  return tx(win === "24h" ? "at.win.24h" : win === "7d" ? "at.win.7d" : "at.win.30d");
}

export function formatWhen(ms: number, anchorMs: number): string {
  const d = new Date(ms);
  if (d.toDateString() === new Date(anchorMs).toDateString()) return formatClockTime(d.toISOString());
  try {
    return new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" }).format(d);
  } catch {
    return d.toISOString().slice(5, 10);
  }
}

function priceText(u: Usage | undefined): string {
  if (u?.price === undefined) return EMPTY;
  return `${u.approx ? "≈ " : ""}${formatUsd(u.price)}`;
}

function rowLabel(row: AgentRow): string {
  if (row.unsessioned && row.depth > 0) return tx("at.row.no_session");
  if (row.kind === "rest") return tx("at.row.sessions", { n: row.sessionCount });
  if (row.kind === "session" && row.session) return tx("at.row.session", { id: shortId(row.session) });
  return harnessLabel(row.harness);
}

function NowCell({ now, anchorMs }: { now: AgentNow; anchorMs: number }) {
  switch (now.kind) {
    case "step":
      return (
        <>
          <span className="at-now-step">{now.title}</span>
          {now.sinceMs ? <span className="at-faint"> · {formatDurationCompact(Math.max(0, anchorMs - now.sinceMs))}</span> : null}
        </>
      );
    case "idle":
      return <span className="at-dim">{tx("at.row.idle")}</span>;
    case "ended":
      return <span className="at-faint">{tx("at.row.ended", { when: formatWhen(now.atMs, anchorMs) })}</span>;
    default:
      return <span className="at-faint">{EMPTY}</span>;
  }
}

function ModelCell({ models }: { models: readonly string[] }) {
  if (models.length === 0) return <span className="at-faint">{EMPTY}</span>;
  return (
    <>
      <span className="at-mono">{shortModel(models[0]!)}</span>
      {models.length > 1 ? <span className="at-faint"> {tx("at.row.more", { n: models.length - 1 })}</span> : null}
    </>
  );
}

function UsageCells({ usage, steps, perStep }: { usage: Usage | undefined; steps: number; perStep?: number | undefined }) {
  const ctx = contextPerRequest(usage);
  const each = perStep ?? (usage?.price !== undefined && steps > 0 ? usage.price / steps : undefined);
  return (
    <>
      <td className="num c-new">{usage ? compactCount(newTokens(usage)) : EMPTY}</td>
      <td className="num c-cr">{usage ? compactCount(usage.cache_read) : EMPTY}</td>
      <td className="num c-ctx">{ctx !== undefined ? compactCount(ctx) : EMPTY}</td>
      <td className="num c-price">{priceText(usage)}</td>
      <td className="num c-per">{each !== undefined ? formatUsd(each) : EMPTY}</td>
    </>
  );
}

export function ProjectAgentsView({
  project,
  anchor,
  initialStat,
  initialSession, openResource,
  jumpToken = 0,
  tabs,
  onOpenStep,
  onBackToRadar,
}: ProjectAgentsViewProps) {
  const summary = project.summary;
  const stats = project.stats;
  const analytics = stats?.analytics;
  const anchorMs = parseMs(anchor);
  const [usage, setUsage] = useState(initialStat === "tokens");
  const [win, setWin] = useState<AgentsWindow>("7d");
  const [expanded, setExpanded] = useState<Set<string> | null>(null);
  const [drill, setDrill] = useState<DrillSelection | null>(initialSession ? {session:initialSession,rowId:"s:"+initialSession} : null);
  const [allSteps, setAllSteps] = useState(false);
  const sectionRefs = useRef<Record<SectionId, HTMLElement | null>>({ agents: null, price: null, steps: null });

  const wd = useMemo(() => windowData(analytics, stats?.tokens, win, anchor), [analytics, stats?.tokens, win, anchor]);
  const table = useMemo(() => buildAgentsTable(project, wd), [project, wd]);
  const open = useMemo(() => expanded ?? defaultExpanded(table.rows), [expanded, table.rows]);
  const rows = useMemo(() => visibleRows(table.rows, open), [table.rows, open]);
  const counts = agentCounts(project);
  const head = useMemo(() => headerNumbers(project, wd, table, counts.working), [project, wd, table, counts.working]);
  const chart = useMemo(() => priceChart(wd), [wd]);
  const mix = useMemo(() => priceMix(wd), [wd]);
  const models = useMemo(() => modelLines(wd), [wd]);
  const steps = useMemo(() => stepLines(project, wd, analytics?.waits ?? []), [project, wd, analytics?.waits]);
  const strip = useMemo(() => buildRatios(project, wd, table), [project, wd, table]);
  const hosts = useMemo(() => sourceHosts(project, analytics), [project, analytics]);

  useEffect(() => {
    if (!initialStat) return;
    const id = sectionOf(initialStat);
    const raf = window.requestAnimationFrame?.(() => sectionRefs.current[id]?.scrollIntoView?.({ block: "start" }));
    return () => {
      if (raf !== undefined) window.cancelAnimationFrame?.(raf);
    };
  }, [initialStat, jumpToken]);

  useEffect(() => {
    function onKey(event: KeyboardEvent): void {
      if (event.key !== "Escape") return;
      const target = event.target as HTMLElement | null;
      if (target && ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName)) return;
      event.preventDefault();
      if (drill) setDrill(null);
      else onBackToRadar();
    }
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [drill, onBackToRadar]);

  function chooseWindow(next: AgentsWindow): void {
    setWin(next);
    setExpanded(null);
  }

  function toggle(row: AgentRow): void {
    const next = new Set(open);
    if (next.has(row.id)) next.delete(row.id);
    else next.add(row.id);
    setExpanded(next);
  }

  function topOf(session: string | undefined, fallback: string): string {
    if (!session) return fallback;
    return table.rows.find((r) => r.sessions.includes(session))?.id ?? fallback;
  }

  function openRow(row: AgentRow): void {
    if (row.session) setDrill({ rowId: topOf(row.session, row.id), session: row.session });
    else setDrill({ rowId: topOf(row.sessions[0], row.id) === row.id ? row.id : topOf(row.sessions[0], row.id) });
  }

  function openStepLine(line: StepLine): void {
    setDrill({ rowId: topOf(line.run.session, `s:${line.run.session}`), session: line.run.session, step: line.key });
  }

  function onRowKey(event: ReactKeyboardEvent, action: () => void): void {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      action();
    }
  }

  const selectedRow = drill ? (drill.session ? `s:${drill.session}` : drill.rowId) : undefined;
  const shownSteps = allSteps ? steps : steps.slice(0, STEPS_SHOWN);
  const hiddenSteps = steps.slice(STEPS_SHOWN);
  const hiddenPrice = hiddenSteps.reduce((sum, l) => sum + (l.price ?? 0), 0);
  const stepsPriced = steps.some((l) => l.price !== undefined);
  const maxStepPrice = Math.max(0, ...steps.map((l) => l.price ?? 0));
  const chartMax = Math.max(0, ...chart.buckets.map((b) => b.total));
  const mixTotal = mix.reduce((sum, l) => sum + (l.price ?? 0), 0);
  const mixTokens = mix.reduce((sum, l) => sum + l.tokens, 0);
  const priceTable = analytics?.price_table;

  return (
    <div className="view pagents" data-mode={usage ? "usage" : "execution"} data-testid="agents-tab-view" data-drill={drill ? "open" : undefined}>
      <header className="at-bar">
        <div className="at-bar-lead">
          <ProjectAvatar glyph={summary.glyph} project={summary} />
          <h2 className="chan-title" title={summary.title}>
            {summary.title}
          </h2>
          {summary.archived ? <span className="archived-tag">Archived</span> : null}
          {tabs}
        </div>
      </header>
      <div className="at-controls">
        <div className="at-win-seg" role="group" aria-label={tx("proj.tab.agents")}>
          <button type="button" className="at-win-btn" aria-pressed={!usage} onClick={() => setUsage(false)}>{word("Execution","执行","執行")}</button>
          <button type="button" className="at-win-btn" aria-pressed={usage} onClick={() => setUsage(true)}>{word("Usage","用量")}</button>
        </div>
        <div className="at-win-seg" role="group" aria-label={tx("at.win.label")}>
          {AGENTS_WINDOWS.map((w) => (
            <button key={w} type="button" className="at-win-btn" aria-pressed={win === w} onClick={() => chooseWindow(w)}>
              {windowName(w)}
            </button>
          ))}
        </div>
      </div>

      <div className="at-body">
        <div className="at-scroll">
          {usage && <div className="at-usage-summary">
            <p>{word("Equivalent API prices are estimates. They do not count against a budget.", "API 等价价格为估算值，不扣减预算。", "API 等價價格為估算值，不扣減預算。")}</p>
            <ProjectStatsRow stats={stats} project={project} />
          </div>}
          <div className="at-stats" data-testid="agents-header">
            <div className="at-stat">
              <div className="at-big">
                {head.working}
                {" "}
                <small>{tx("at.h.working")}</small>
              </div>
              <div className="at-sub">
                {tx("at.h.working_sub", { onStep: head.onStep, sessions: head.sessions, window: windowName(win) })}
              </div>
            </div>
            <div className="at-stat" data-testid="agents-header-price">
              {head.price !== undefined ? (
                <>
                  <div className="at-big">
                    ≈ {formatUsd(head.price)}
                    {" "}
                    <small>{tx("at.h.price")}</small>
                  </div>
                  <div className="at-sub">
                    {tx("at.h.price_sub", {
                      tokens: compactCount(head.tokens ?? 0),
                      requests: (head.requests ?? 0).toLocaleString("en-US"),
                    })}
                  </div>
                </>
              ) : (
                <>
                  <div className="at-big">
                    {head.tokens !== undefined ? compactCount(head.tokens) : EMPTY}
                    {" "}
                    <small>{tx("at.h.tokens")}</small>
                  </div>
                  <div className="at-sub">{tx("at.h.no_price_sub")}</div>
                </>
              )}
            </div>
            <div className="at-stat">
              <div className="at-big">
                {usage && head.perStep !== undefined ? (
                  <>
                    ≈ {formatUsd(head.perStep)}
                    {" "}
                    <small>{tx("at.h.per_step")}</small>
                  </>
                ) : (
                  <>
                    {head.finished}
                    {" "}
                    <small>{tx("at.h.finished")}</small>
                  </>
                )}
              </div>
              <div className="at-sub">
                {tx("at.h.per_step_sub", {
                  finished: head.finished,
                  accepted: head.reviews.accepted,
                  sent_back: head.reviews.sentBack,
                })}
              </div>
            </div>
            <div className="at-stat">
              <div className="at-big">
                {head.waitMedianMs !== undefined ? formatDurationCompact(head.waitMedianMs) : EMPTY}
                {" "}
                <small>{tx("at.h.waiting")}</small>
              </div>
              <div className="at-sub">
                {head.answers > 0
                  ? tx("at.h.waiting_sub", { n: head.answers, max: formatDurationCompact(head.waitLongestMs ?? 0) })
                  : tx("at.h.no_answers")}
              </div>
            </div>
          </div>

          <section
            className="at-sec"
            data-section="agents"
            ref={(el) => {
              sectionRefs.current.agents = el;
            }}
          >
            <h3 className="at-h">
              {tx("at.agents.title")}
              <span>{tx("at.agents.sub")}</span>
            </h3>
            {table.rows.length === 0 ? (
              <p className="at-muted">{tx("at.agents.empty")}</p>
            ) : null}
            <div className="at-table-wrap">
              <table className="at-tree" data-testid="agents-tree">
                <thead>
                  <tr>
                    <th className="c-agent">{tx("at.col.agent")}</th>
                    <th className="c-model">{tx("at.col.model")}</th>
                    <th className="c-host">{tx("at.col.host")}</th>
                    <th className="c-now">{tx("at.col.now")}</th>
                    <th className="num c-steps">{tx("at.col.steps")}</th>
                    <th className="num c-active">{tx("at.col.active")}</th>
                    <th className="num c-new">{tx("at.col.new")}</th>
                    <th className="num c-cr">{tx("at.col.cache_read")}</th>
                    <th className="num c-ctx">{tx("at.col.ctx")}</th>
                    <th className="num c-price">{tx("at.col.price")}</th>
                    <th className="num c-per">{tx("at.col.per_step")}</th>
                    <th className="num c-vs">{tx("at.col.vs_est")}</th>
                  </tr>
                </thead>
                <tbody>
                  {rows.map((row) => {
                    const hasKids = row.children.length > 0;
                    const isOpen = open.has(row.id);
                    const last = isLastChild(table.rows, row);
                    return (
                      <tr
                        key={row.id}
                        className="at-row"
                        data-kind={row.kind}
                        data-depth={row.depth}
                        data-row={row.id}
                        data-nostep={row.noStep && row.usage?.price !== undefined ? "true" : undefined}
                        aria-selected={selectedRow === row.id ? true : undefined}
                        tabIndex={0}
                        onClick={() => openRow(row)}
                        onKeyDown={(e) => onRowKey(e, () => openRow(row))}
                      >
                        <td className="c-agent">
                          <span className="at-agent" style={{ paddingLeft: `${row.depth * 18}px` }}>
                            {hasKids ? (
                              <button
                                type="button"
                                className="at-caret"
                                aria-expanded={isOpen}
                                aria-label={tx("at.row.toggle")}
                                onClick={(e) => {
                                  e.stopPropagation();
                                  toggle(row);
                                }}
                              />
                            ) : row.depth > 0 ? (
                              <span className="at-twig" aria-hidden="true">
                                {last ? "└" : "├"}
                              </span>
                            ) : (
                              <span className="at-caret-gap" aria-hidden="true" />
                            )}
                            <span className="at-dot" data-state={row.state} />
                            <span className={row.depth === 0 ? "at-name at-strong" : "at-name"}>{rowLabel(row)}</span>
                            {row.role && row.kind === "agent" && !row.unsessioned ? (
                              <span className="at-chip">{tx(`at.role.${row.role}`)}</span>
                            ) : null}
                            {row.unsessioned && row.depth === 0 ? <span className="at-chip">{tx("at.row.no_session")}</span> : null}
                            {row.kind === "agent" && !row.session && row.sessionCount > 1 ? (
                              <span className="at-faint at-sessions">{tx("at.row.sessions", { n: row.sessionCount })}</span>
                            ) : null}
                            {row.noStep && !row.unsessioned ? <span className="at-chip at-chip-warn">{tx("at.row.no_step")}</span> : null}
                          </span>
                        </td>
                        <td className="c-model">
                          <ModelCell models={row.models} />
                        </td>
                        <td className="c-host">{row.hosts.map(shortId).join(" ") || EMPTY}</td>
                        <td className="c-now">
                          <NowCell now={row.now} anchorMs={anchorMs} />
                        </td>
                        <td className="num c-steps">{row.steps}</td>
                        <td className="num c-active">{row.activeMs > 0 ? formatDurationCompact(row.activeMs) : EMPTY}</td>
                        <UsageCells usage={row.usage} steps={row.steps} />
                        <td className={`num c-vs${row.vsEst !== undefined && row.vsEst > 1.5 ? " at-warn" : ""}`}>
                          {row.vsEst !== undefined ? formatRatio(row.vsEst) : EMPTY}
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
                <tfoot>
                  <tr className="at-foot at-total" data-testid="agents-foot-total">
                    <td className="c-agent">{summary.title}</td>
                    <td className="c-model" />
                    <td className="c-host" />
                    <td className="c-now" />
                    <td className="num c-steps">{table.total.steps}</td>
                    <td className="num c-active">
                      {table.total.activeMs > 0 ? formatDurationCompact(table.total.activeMs) : EMPTY}
                    </td>
                    <UsageCells usage={table.total.usage} steps={table.total.steps} perStep={table.total.perStep} />
                    <td className="num c-vs" />
                  </tr>
                  {table.unattributed ? (
                    <tr className="at-foot at-rest" data-testid="agents-foot-unattributed">
                      <td className="c-agent">
                        {tx("at.foot.unattributed")}
                        {table.unattributed.host ? <span className="at-faint"> · {shortId(table.unattributed.host)}</span> : null}
                      </td>
                      <td className="c-model">
                        <ModelList models={table.unattributed.models} />
                      </td>
                      <td className="c-host">{table.unattributed.host ? shortId(table.unattributed.host) : EMPTY}</td>
                      <td className="c-now" />
                      <td className="num c-steps" />
                      <td className="num c-active" />
                      <UsageCells usage={table.unattributed.usage} steps={0} />
                      <td className="num c-vs" />
                    </tr>
                  ) : null}
                  {table.noPrice ? (
                    <tr className="at-foot at-rest" data-testid="agents-foot-no-price">
                      <td className="c-agent">
                        {tx("at.foot.no_price")}
                        <span className="at-faint"> · {table.noPrice.harnesses.map((h) => harnessLabel(h)).join(", ")}</span>
                      </td>
                      <td className="c-model">
                        <ModelList models={table.noPrice.models} />
                      </td>
                      <td className="c-host" />
                      <td className="c-now" />
                      <td className="num c-steps" />
                      <td className="num c-active" />
                      <UsageCells usage={table.noPrice.usage} steps={0} />
                      <td className="num c-vs" />
                    </tr>
                  ) : null}
                </tfoot>
              </table>
            </div>
          </section>

          <section
            className="at-sec at-two"
            data-section="price"
            ref={(el) => {
              sectionRefs.current.price = el;
            }}
          >
            <div className="at-panel" data-testid="agents-price-chart">
              <h3 className="at-h">
                {tx(win === "24h" ? "at.day.title_hour" : "at.day.title")}
                {chart.hasPrice && <span>{tx("at.day.sub", { price: formatUsd(chart.total), window: windowName(win) })}</span>}
              </h3>
              {chart.hasPrice && <div className="at-chart" data-count={chart.buckets.length} style={{ ["--cols" as string]: chart.buckets.length }}>
                {chart.buckets.map((b, i) => (
                  <div className="at-col" key={b.startMs} title={b.total > 0 ? formatUsd(b.total) : undefined}>
                    {chart.buckets.length <= 10 && b.total > 0 ? <span className="at-col-v">{formatUsd(b.total)}</span> : null}
                    {b.parts
                      .map((part, s) => ({ part, s }))
                      .reverse()
                      .map(({ part, s }) =>
                        part > 0 ? (
                          <span
                            key={s}
                            className="at-col-seg"
                            data-series={Math.min(s, 3)}
                            style={{ height: `${chartMax > 0 ? Math.max(1.5, (part / chartMax) * 100) : 0}%` }}
                          />
                        ) : null,
                      )}
                    {b.total === 0 ? <span className="at-col-zero" /> : null}
                    <span className="at-col-x" data-show={showTick(i, chart.buckets.length) ? "true" : undefined}>
                      {bucketLabel(b.startMs, win)}
                      <b>{b.finished > 0 || chart.buckets.length <= 10 ? (i === 0 && b.finished > 0 ? tx("at.day.finished_n", { n: b.finished }) : b.finished) : ""}</b>
                    </span>
                  </div>
                ))}
              </div>}
              {!chart.hasPrice ? <p className="at-muted">{tx("at.day.no_price")}</p> : null}
              <div className="at-key">
                {chart.series.map((h, s) => (
                  <span key={h}>
                    <i data-series={Math.min(s, 3)} />
                    {harnessLabel(h)}
                  </span>
                ))}
                <span className="at-ok">{tx("at.day.finished")}</span>
              </div>
            </div>

            <div className="at-panel" data-testid="agents-price-mix">
              <h3 className="at-h">
                {tx("at.mix.title")}
                <span>{tx("at.mix.sub")}</span>
              </h3>
              {mix.length > 0 ? (
                <>
                  <div className="at-mix">
                    {mix.map((line) => {
                      const part = mixTotal > 0 ? (line.price ?? 0) / mixTotal : mixTokens > 0 ? line.tokens / mixTokens : 0;
                      return part > 0 ? <i key={line.kind} data-kind={line.kind} style={{ flexGrow: part }} /> : null;
                    })}
                  </div>
                  <div className="at-kv">
                    {mix.map((line) => (
                      <div className="at-kv-row" key={line.kind}>
                        <i data-kind={line.kind} />
                        <span>
                          {tx(`at.mix.${line.kind}`)}
                          {line.reasoning ? <span className="at-faint"> · {tx("at.mix.reasoning", { n: compactCount(line.reasoning) })}</span> : null}
                        </span>
                        <span className="num at-dim">{compactCount(line.tokens)}</span>
                        <span className="num">{line.price !== undefined ? formatUsd(line.price) : EMPTY}</span>
                      </div>
                    ))}
                  </div>
                </>
              ) : (
                <p className="at-muted">{EMPTY}</p>
              )}
              {models.length > 0 ? (
                <>
                  <div className="at-h4">{tx("at.mix.by_model")}</div>
                  <div className="at-models">
                    {models.slice(0, 6).map((m) => (
                      <div className="at-model-row" key={`${m.harness}:${m.model}`}>
                        <span className="at-mono" title={harnessLabel(m.harness)}>
                          {m.model}
                        </span>
                        <span className="num at-dim">{tx("at.mix.req", { n: m.requests.toLocaleString("en-US") })}</span>
                        <span className="num">
                          {m.price !== undefined ? `${m.approx ? "≈ " : ""}${formatUsd(m.price)}` : <span className="at-faint">{tx("at.mix.no_price")}</span>}
                        </span>
                      </div>
                    ))}
                  </div>
                </>
              ) : null}
            </div>
          </section>

          <section
            className="at-sec"
            data-section="steps"
            ref={(el) => {
              sectionRefs.current.steps = el;
            }}
          >
            <h3 className="at-h">
              {tx("at.steps.title")}
              <span>{tx(usage && stepsPriced ? "at.steps.sub_price" : "at.steps.sub_time", { n: steps.length })}</span>
            </h3>
            {steps.length === 0 ? (
              <p className="at-muted">{tx("at.steps.empty")}</p>
            ) : (
              <div className="at-table-wrap">
                <table className="at-steps" data-testid="agents-steps">
                  <thead>
                    <tr>
                      <th className="c-step">{tx("at.steps.col_step")}</th>
                      <th className="c-sagent">{tx("at.steps.col_agent")}</th>
                      <th className="num c-took">{tx("at.steps.col_took")}</th>
                      <th className="num c-est">{tx("at.steps.col_est")}</th>
                      <th className="num c-waited">{tx("at.steps.col_waited")}</th>
                      <th className="num c-req">{tx("at.steps.col_requests")}</th>
                      <th className="num c-snew">{tx("at.steps.col_new")}</th>
                      <th className="num c-sprice">{tx("at.steps.col_price")}</th>
                      <th className="num c-review">{tx("at.steps.col_review")}</th>
                    </tr>
                  </thead>
                  <tbody>
                    {shownSteps.map((line) => (
                      <tr
                        key={line.key}
                        className="at-row"
                        tabIndex={0}
                        aria-selected={drill?.step === line.key ? true : undefined}
                        onClick={() => openStepLine(line)}
                        onKeyDown={(e) => onRowKey(e, () => openStepLine(line))}
                      >
                        <td className="c-step" title={line.run.node}>
                          {line.run.node}
                        </td>
                        <td className="c-sagent">
                          {harnessLabel(line.run.harness)} · {shortId(line.run.session)}
                        </td>
                        <td className={`num c-took${line.over ? " at-warn" : ""}`}>{formatDurationCompact(line.tookMs)}</td>
                        <td className="num c-est">{line.estimate ? formatEstimate(line.estimate.min_s, line.estimate.max_s) : EMPTY}</td>
                        <td className="num c-waited">{line.waitedMs ? formatDurationCompact(line.waitedMs) : EMPTY}</td>
                        <td className="num c-req">{line.run.usage ? line.run.usage.requests.toLocaleString("en-US") : EMPTY}</td>
                        <td className="num c-snew">{line.run.usage ? compactCount(newTokens(line.run.usage)) : EMPTY}</td>
                        <td className="num c-sprice">
                          {line.price !== undefined ? (
                            <>
                              {formatUsd(line.price)}
                              <span className="at-track">
                                <i style={{ width: `${maxStepPrice > 0 ? (line.price / maxStepPrice) * 100 : 0}%` }} />
                              </span>
                            </>
                          ) : (
                            EMPTY
                          )}
                        </td>
                        <td className={`num c-review at-rev-${line.review}`}>{tx(`at.rev.${line.review}`)}</td>
                      </tr>
                    ))}
                    {hiddenSteps.length > 0 ? (
                      <tr className="at-more">
                        <td colSpan={7}>
                          <button type="button" className="at-link" onClick={() => setAllSteps((v) => !v)}>
                            {allSteps ? tx("at.steps.less") : tx("at.steps.more", { n: hiddenSteps.length })}
                          </button>
                        </td>
                        <td className="num c-sprice">{!allSteps && hiddenPrice > 0 ? formatUsd(hiddenPrice) : ""}</td>
                        <td />
                      </tr>
                    ) : null}
                  </tbody>
                </table>
              </div>
            )}

            <div className="at-flow" data-testid="agents-ratios">
              {usage && strip.perAccepted ? (
                <div>
                  <div className="at-n">
                    {formatUsd(strip.perAccepted.price)}
                    {" "}
                    <small>{tx("at.r.per_accepted")}</small>
                  </div>
                  <div className="at-s">{tx("at.r.accepted", { n: strip.perAccepted.accepted })}</div>
                </div>
              ) : null}
              <div>
                <div className="at-n">
                  {tx("at.r.sent_back_n", { n: strip.sentBack.sentBack, m: strip.sentBack.reviewed })}
                  {" "}
                  <small>{tx("at.r.sent_back")}</small>
                </div>
                <div className="at-s">{tx("at.r.awaiting", { n: strip.sentBack.pending })}</div>
              </div>
              {strip.outsideSteps ? (
                <div>
                  <div className={`at-n${strip.outsideSteps.share >= 0.25 ? " at-warn" : ""}`}>
                    {Math.round(strip.outsideSteps.share * 100)}%{" "}<small>{tx("at.r.outside")}</small>
                  </div>
                  <div className="at-s">
                    {tx("at.r.outside_sub", { price: formatUsd(strip.outsideSteps.price), n: strip.outsideSteps.sessions })}
                  </div>
                </div>
              ) : null}
              {strip.cacheRead ? (
                <div>
                  <div className="at-n">
                    {(strip.cacheRead.share * 100).toFixed(1)}%{" "}<small>{tx("at.r.cache")}</small>
                  </div>
                  <div className="at-s">
                    {strip.cacheRead.contextPerRequest !== undefined
                      ? tx("at.r.ctx", { n: compactCount(strip.cacheRead.contextPerRequest) })
                      : ""}
                  </div>
                </div>
              ) : null}
              {strip.parallel ? (
                <div>
                  <div className="at-n">
                    {strip.parallel.ratio.toFixed(1)}×{" "}<small>{tx("at.r.parallel")}</small>
                  </div>
                  <div className="at-s">{tx("at.r.peak", { n: strip.parallel.peak })}</div>
                </div>
              ) : null}
            </div>
          </section>

          <div className="at-cov" data-testid="agents-sources">
            {hosts.length > 0 ? (
              <span>
                <b>{tx("at.src.logs")}</b>{" "}
                {hosts
                  .map((h) =>
                    h.hasLogs && h.through
                      ? tx("at.src.through", { host: shortId(h.host), time: formatWhen(parseMs(h.through), anchorMs) })
                      : h.hasLogs
                        ? shortId(h.host)
                        : tx("at.src.none", { host: shortId(h.host) }),
                  )
                  .join(" · ")}
              </span>
            ) : null}
            {priceTable && wd.price ? (
              <span>
                <b>{tx("at.src.prices")}</b> {tx("at.src.table", { date: priceTable.date.slice(0, 10) })}
                {wd.price.models_by_alias > 0 ? ` · ${tx("at.src.alias", { n: wd.price.models_by_alias })}` : ""}
                {wd.price.models_no_price > 0 ? ` · ${tx("at.src.no_price", { n: wd.price.models_no_price })}` : ""}
              </span>
            ) : null}
          </div>
        </div>

        <PresenceSurface open={drill !== null} preset="drawer">
          {drill ? (
            <AgentsDrill openResource={openResource}
              project={project}
              wd={wd}
              table={table}
              waits={analytics?.waits ?? []}
              anchor={anchor}
              selection={drill}
              onSelect={setDrill}
              onClose={() => setDrill(null)}
              onOpenStep={onOpenStep}
            />
          ) : null}
        </PresenceSurface>
      </div>
    </div>
  );
}

function ModelList({ models }: { models: readonly string[] }) {
  if (models.length === 0) return null;
  const shown = models.slice(0, 2).map(shortModel);
  return (
    <span className="at-mono">
      {shown.join(" · ")}
      {models.length > 2 ? <span className="at-faint"> · {tx("at.row.more", { n: models.length - 2 })}</span> : null}
    </span>
  );
}

function isLastChild(rows: readonly AgentRow[], row: AgentRow): boolean {
  const walk = (list: readonly AgentRow[]): boolean | undefined => {
    for (const r of list) {
      const i = r.children.indexOf(row);
      if (i >= 0) return i === r.children.length - 1;
      const hit = walk(r.children);
      if (hit !== undefined) return hit;
    }
    return undefined;
  };
  return walk(rows) ?? true;
}

function showTick(i: number, n: number): boolean {
  if (n <= 10) return true;
  const every = n > 24 ? 5 : 6;
  return (n - 1 - i) % every === 0;
}

function bucketLabel(ms: number, win: AgentsWindow): string {
  const d = new Date(ms);
  try {
    if (win === "24h") return new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", hour12: false }).format(d);
    return new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric" }).format(d);
  } catch {
    return d.toISOString().slice(win === "24h" ? 11 : 5, win === "24h" ? 16 : 10);
  }
}
