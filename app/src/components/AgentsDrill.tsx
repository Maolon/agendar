import { tx } from "../i18n";
import { formatClockTime } from "../api/format";
import { liveResources } from "../api/resources";
import type { HumanWait, ProjectState, StepRun } from "../api/types";
import { harnessLabel } from "./NowCards";
import { Icon } from "./Icon";
import {
  compactCount,
  contextPerRequest,
  findRow,
  formatDurationCompact,
  formatEstimate,
  formatUsd,
  parseMs,
  shortId,
  shortModel,
  stepWaits,
  type AgentRow,
  type AgentsTable,
  type MixKind,
  type Usage,
  type WindowData,
} from "../state/agentsAnalytics";

export interface DrillSelection {
  rowId: string;
  session?: string;
  step?: string;
}

interface Props {
  openResource?: ((key:string)=>void) | undefined;
  project: ProjectState;
  wd: WindowData;
  table: AgentsTable;
  waits: readonly HumanWait[];
  anchor: string;
  selection: DrillSelection;
  onSelect: (next: DrillSelection) => void;
  onClose: () => void;
  onOpenStep: (node: string) => void;
}

const EMPTY = "—";

function runKey(run: StepRun): string {
  return `${run.node}@${run.started_at}`;
}

function sessionRuns(wd: WindowData, session: string): StepRun[] {
  return [...wd.finished, ...wd.live]
    .filter((r) => r.session === session)
    .sort((a, b) => parseMs(b.started_at) - parseMs(a.started_at));
}

function money(u: Usage | undefined): string | undefined {
  return u?.price === undefined ? undefined : `${u.approx ? "≈ " : ""}${formatUsd(u.price)}`;
}

function Figure({ value, label }: { value: string; label: string }) {
  return (
    <div>
      <div className="at-dn">{value}</div>
      <div className="at-ds">{label}</div>
    </div>
  );
}

function Figures({ items }: { items: ({ value: string; label: string } | undefined)[] }) {
  const shown = items.filter((i): i is { value: string; label: string } => Boolean(i));
  if (shown.length === 0) return null;
  return (
    <div className="at-grid4">
      {shown.map((i) => (
        <Figure key={i.label} value={i.value} label={i.label} />
      ))}
    </div>
  );
}

function when(ms: number, anchorMs: number): string {
  const d = new Date(ms);
  if (d.toDateString() === new Date(anchorMs).toDateString()) return formatClockTime(d.toISOString());
  try {
    return new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hour12: false }).format(d);
  } catch {
    return d.toISOString().slice(5, 16).replace("T", " ");
  }
}

export function AgentsDrill({ openResource, project, wd, table, waits, anchor, selection, onSelect, onClose, onOpenStep }: Props) {
  const anchorMs = parseMs(anchor);
  const top = findRow(table.rows, selection.rowId);
  const sessionRow = selection.session ? findRow(table.rows, `s:${selection.session}`) : undefined;
  const runs = selection.session ? sessionRuns(wd, selection.session) : [];
  const run = selection.step ? runs.find((r) => runKey(r) === selection.step) : undefined;
  const agentLabel = top ? harnessLabel(top.harness) : "";

  const crumbs: { label: string; target?: DrillSelection }[] = [];
  if (top) crumbs.push({ label: agentLabel, target: { rowId: top.id } });
  if (selection.session) crumbs.push({ label: tx("at.row.session", { id: shortId(selection.session) }), target: { rowId: selection.rowId, session: selection.session } });
  if (run) crumbs.push({ label: run.node });

  return (
    <aside className="at-drawer" aria-label={tx("at.drill.label")} data-testid="agents-drill">
      <div className="at-crumb-row">
        <nav className="at-crumb" data-testid="agents-drill-crumb">
          {crumbs.map((c, i) => (
            <span key={`${c.label}-${i}`}>
              {i > 0 ? <span className="at-crumb-sep"> › </span> : null}
              {c.target && i < crumbs.length - 1 ? (
                <button type="button" className="at-link" onClick={() => onSelect(c.target!)}>
                  {c.label}
                </button>
              ) : (
                <b>{c.label}</b>
              )}
            </span>
          ))}
        </nav>
        <button type="button" className="at-x" aria-label={tx("at.drill.close")} onClick={onClose}>
          <Icon name="x" size={14} />
        </button>
      </div>
      {selection.session && openResource && liveResources(project).filter(([,r])=>r.session===selection.session).map(([key,r])=>
        <button type="button" className="at-link" key={key} onClick={()=>openResource(key)}>{r.label} · {key} ›</button>)}
      {run ? (
        <StepSheet
          project={project}
          run={run}
          runs={runs}
          waits={waits}
          anchorMs={anchorMs}
          links={table.links}
          onPick={(r) => onSelect({ ...selection, step: runKey(r) })}
          onOpenStep={onOpenStep}
        />
      ) : selection.session ? (
        <SessionSheet
          project={project}
          session={selection.session}
          row={sessionRow}
          runs={runs}
          anchorMs={anchorMs}
          links={table.links}
          onPick={(r) => onSelect({ ...selection, step: runKey(r) })}
        />
      ) : top ? (
        <AgentSheet row={top} wd={wd} anchorMs={anchorMs} onPick={(session) => onSelect({ rowId: top.id, session })} />
      ) : null}
    </aside>
  );
}

function AgentSheet({
  row,
  wd,
  anchorMs,
  onPick,
}: {
  row: AgentRow;
  wd: WindowData;
  anchorMs: number;
  onPick: (session: string) => void;
}) {
  const ctx = contextPerRequest(row.usage);
  const sessions: AgentRow[] = [];
  const walk = (list: readonly AgentRow[]) => {
    for (const r of list) {
      if (r.session) sessions.push(r);
      walk(r.children);
    }
  };
  walk([row]);
  const models = wd.models.filter((m) => m.harness === row.harness).sort((a, b) => (b.price?.total ?? -1) - (a.price?.total ?? -1));
  return (
    <>
      <h3 className="at-dh">{harnessLabel(row.harness)}</h3>
      <div className="at-pills">
        {row.role ? <span className="at-pill">{tx(`at.role.${row.role}`)}</span> : null}
        {row.hosts.map((h) => (
          <span className="at-pill" key={h}>
            {shortId(h)}
          </span>
        ))}
        {row.sessionCount > 1 ? <span className="at-pill">{tx("at.row.sessions", { n: row.sessionCount })}</span> : null}
      </div>
      <Figures
        items={[
          money(row.usage) ? { value: money(row.usage)!, label: tx("at.col.price") } : undefined,
          { value: String(row.steps), label: tx("at.col.steps") },
          row.activeMs > 0 ? { value: formatDurationCompact(row.activeMs), label: tx("at.drill.active") } : undefined,
          ctx !== undefined ? { value: compactCount(ctx), label: tx("at.drill.ctx") } : undefined,
        ]}
      />
      {sessions.length > 0 ? (
        <>
          <div className="at-h4">{tx("at.drill.sessions")}</div>
          <table className="at-dtable">
            <tbody>
              {sessions.map((s) => (
                <tr key={s.id} className="at-row" tabIndex={0} onClick={() => onPick(s.session!)} onKeyDown={(e) => e.key === "Enter" && onPick(s.session!)}>
                  <td className="at-session-id">
                    <span className="at-dot" data-state={s.state} /> {tx("at.row.session", { id: shortId(s.session!) })}
                  </td>
                  <td className="num at-dim">{s.steps}</td>
                  <td className="num at-dim at-session-now">
                    {s.now.kind === "ended" ? formatWhenShort(s.now.atMs, anchorMs) : s.now.kind === "step" ? s.now.title : ""}
                  </td>
                  <td className="num">{money(s.usage) ?? EMPTY}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      ) : null}
      {models.length > 0 ? (
        <>
          <div className="at-h4">{tx("at.drill.models")}</div>
          <table className="at-dtable">
            <tbody>
              {models.map((m) => (
                <tr key={m.model}>
                  <td className="at-mono">{m.model}</td>
                  <td className="num at-dim">{tx("at.mix.req", { n: m.requests.toLocaleString("en-US") })}</td>
                  <td className="num">{m.price ? `${m.price_approx ? "≈ " : ""}${formatUsd(m.price.total)}` : tx("at.mix.no_price")}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </>
      ) : null}
    </>
  );
}

function formatWhenShort(ms: number, anchorMs: number): string {
  return tx("at.row.ended", { when: when(ms, anchorMs) });
}

function SessionSheet({
  project,
  session,
  row,
  runs,
  anchorMs,
  links,
  onPick,
}: {
  project: ProjectState;
  session: string;
  row: AgentRow | undefined;
  runs: StepRun[];
  anchorMs: number;
  links: boolean;
  onPick: (run: StepRun) => void;
}) {
  const s = project.sessions[session];
  const harness = s?.harness ?? row?.harness ?? runs[0]?.harness ?? "";
  const host = s?.host ?? runs[0]?.host;
  const ctx = contextPerRequest(row?.usage);
  const model = row?.models[0];
  const kids = Object.values(project.sessions).filter((x) => x.parent === session).length;
  return (
    <>
      <h3 className="at-dh">{tx("at.row.session", { id: shortId(session) })}</h3>
      <div className="at-dsub">
        {row?.now.kind === "step"
          ? tx("at.drill.working_now", { step: row.now.title })
          : row?.now.kind === "ended"
            ? tx("at.drill.ended", { when: when(row.now.atMs, anchorMs) })
            : row?.now.kind === "idle"
              ? tx("at.row.idle")
              : ""}
      </div>
      <div className="at-pills">
        {model ? <span className="at-pill at-mono">{shortModel(model)}</span> : null}
        <span className="at-pill">{harnessLabel(harness)}</span>
        {host ? <span className="at-pill">{shortId(host)}</span> : null}
        {links ? (
          <span className="at-pill">{s?.parent ? tx("at.drill.parent", { id: shortId(s.parent) }) : tx("at.drill.no_parent")}</span>
        ) : null}
        {kids > 0 ? <span className="at-pill">{tx("at.drill.workers", { n: kids })}</span> : null}
        {s?.effort ? <span className="at-pill">{s.effort}</span> : null}
      </div>
      <Figures
        items={[
          money(row?.usage) ? { value: money(row?.usage)!, label: tx("at.col.price") } : undefined,
          { value: String(runs.filter((r) => r.finished_at).length), label: tx("at.col.steps") },
          row && row.activeMs > 0 ? { value: formatDurationCompact(row.activeMs), label: tx("at.drill.active") } : undefined,
          ctx !== undefined ? { value: compactCount(ctx), label: tx("at.drill.ctx") } : undefined,
        ]}
      />
      <StepList runs={runs} onPick={onPick} title={tx("at.drill.steps")} />
    </>
  );
}

function StepList({
  runs,
  current,
  title,
  onPick,
}: {
  runs: StepRun[];
  current?: StepRun;
  title: string;
  onPick: (run: StepRun) => void;
}) {
  if (runs.length === 0) return null;
  return (
    <>
      <div className="at-h4">{title}</div>
      <table className="at-dtable">
        <tbody>
          {runs.map((r) => (
            <tr
              key={runKey(r)}
              className="at-row"
              aria-selected={current && runKey(current) === runKey(r) ? true : undefined}
              tabIndex={0}
              onClick={() => onPick(r)}
              onKeyDown={(e) => e.key === "Enter" && onPick(r)}
            >
              <td>{r.node.split("/").slice(1).join("/") || r.node}</td>
              <td className="num at-dim">{formatDurationCompact(r.duration_ms)}</td>
              <td className="num">{r.usage?.price ? formatUsd(r.usage.price.total) : EMPTY}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}

const MIX_KINDS: MixKind[] = ["input", "cache_write", "cache_read", "output"];

function StepSheet({
  project,
  run,
  runs,
  waits,
  anchorMs,
  links,
  onPick,
  onOpenStep,
}: {
  project: ProjectState;
  run: StepRun;
  runs: StepRun[];
  waits: readonly HumanWait[];
  anchorMs: number;
  links: boolean;
  onPick: (run: StepRun) => void;
  onOpenStep: (node: string) => void;
}) {
  const feature = project.features[run.node];
  const est = feature?.eta?.agent_range;
  const startMs = parseMs(run.started_at);
  const endMs = run.finished_at ? parseMs(run.finished_at) : anchorMs;
  const span = Math.max(1, endMs - startMs);
  const asked = stepWaits(run, waits);
  const waitMs = asked.reduce((sum, w) => sum + w.wait_ms, 0);
  const delivery = Object.values(project.deliveries)
    .filter((d) => d.node === run.node && !d.superseded_by)
    .sort((a, b) => b.id.localeCompare(a.id))[0];
  const review = delivery ? (delivery.review === "accepted" ? "accepted" : delivery.review === "sent_back" ? "sent_back" : "pending") : "none";
  const usage = run.usage;
  const ctx = usage && usage.requests > 0 ? (usage.input + usage.cache_write + usage.cache_read) / usage.requests : undefined;
  const s = project.sessions[run.session];
  return (
    <>
      <h3 className="at-dh">{feature?.title ?? run.title}</h3>
      <div className="at-dsub">
        {when(startMs, anchorMs)} – {run.finished_at ? formatClockTime(run.finished_at) : "…"} · {tx(`at.rev.${review}`)}
      </div>
      <div className="at-pills">
        {s?.model ? <span className="at-pill at-mono">{shortModel(s.model)}</span> : null}
        <span className="at-pill">{harnessLabel(run.harness)}</span>
        <span className="at-pill">{shortId(run.host)}</span>
        {links ? (
          <span className="at-pill">{s?.parent ? tx("at.drill.parent", { id: shortId(s.parent) }) : tx("at.drill.no_parent")}</span>
        ) : null}
      </div>
      <Figures
        items={[
          usage?.price ? { value: `${usage.price_approx ? "≈ " : ""}${formatUsd(usage.price.total)}`, label: tx("at.col.price") } : undefined,
          {
            value: formatDurationCompact(run.duration_ms),
            label: est ? tx("at.drill.estimate", { range: formatEstimate(est.min_s, est.max_s) }) : tx("at.drill.no_estimate"),
          },
          usage ? { value: usage.requests.toLocaleString("en-US"), label: tx("at.drill.requests") } : undefined,
          ctx !== undefined ? { value: compactCount(ctx), label: tx("at.drill.ctx") } : undefined,
        ]}
      />
      <div className="at-h4">
        {tx("at.drill.band", {
          total: formatDurationCompact(span),
          work: formatDurationCompact(Math.max(0, span - waitMs)),
          wait: waitMs > 0 ? formatDurationCompact(waitMs) : "0",
        })}
      </div>
      <div className="at-life" data-testid="agents-drill-band">
        {asked.map((w) => {
          const left = ((parseMs(w.asked_at) - startMs) / span) * 100;
          const width = (w.wait_ms / span) * 100;
          return <i key={w.id} data-kind="wait" style={{ left: `${Math.max(0, left)}%`, width: `${Math.max(0.5, Math.min(100 - left, width))}%` }} />;
        })}
      </div>
      <div className="at-ticks">
        <span>{formatClockTime(run.started_at)}</span>
        {asked.slice(0, 1).map((w) => (
          <span key={w.id}>{tx("at.drill.asked", { time: formatClockTime(w.asked_at) })}</span>
        ))}
        {asked.slice(0, 1).map((w) => (
          <span key={`${w.id}a`}>{tx("at.drill.answered", { time: formatClockTime(w.answered_at) })}</span>
        ))}
        <span>{run.finished_at ? formatClockTime(run.finished_at) : ""}</span>
      </div>
      {usage ? (
        <>
          <div className="at-h4">{tx("at.drill.tokens")}</div>
          <table className="at-dtable at-dtok">
            <thead>
              <tr>
                <th />
                <th className="num">{tx("at.drill.col_tokens")}</th>
                <th className="num">{tx("at.drill.col_rate")}</th>
                <th className="num">{tx("at.drill.col_price")}</th>
              </tr>
            </thead>
            <tbody>
              {MIX_KINDS.map((kind) => {
                const tokens = usage[kind];
                const price = usage.price?.[kind];
                return (
                  <tr key={kind}>
                    <td>
                      {tx(`at.mix.${kind}`)}
                      {kind === "output" && usage.reasoning ? (
                        <span className="at-faint"> · {tx("at.mix.reasoning", { n: compactCount(usage.reasoning) })}</span>
                      ) : null}
                    </td>
                    <td className="num">{tokens > 0 ? compactCount(tokens) : EMPTY}</td>
                    <td className="num at-dim">{tokens > 0 && price !== undefined ? `$${((price / tokens) * 1e6).toFixed(2)}` : EMPTY}</td>
                    <td className="num">{tokens > 0 && price !== undefined ? formatUsd(price) : EMPTY}</td>
                  </tr>
                );
              })}
              <tr className="at-total">
                <td>{tx("at.drill.step_total")}</td>
                <td className="num">{compactCount(usage.input + usage.cache_write + usage.cache_read + usage.output)}</td>
                <td />
                <td className="num">{usage.price ? formatUsd(usage.price.total) : EMPTY}</td>
              </tr>
            </tbody>
          </table>
        </>
      ) : null}
      <StepList
        runs={runs}
        current={run}
        title={tx("at.drill.session_steps", { id: shortId(run.session), n: runs.filter((r) => r.finished_at).length })}
        onPick={onPick}
      />
      <button type="button" className="at-open" onClick={() => onOpenStep(run.node)}>
        {tx("at.drill.open_step")}
      </button>
    </>
  );
}
