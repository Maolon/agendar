import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { DecisionPoint, PointAction, ProjectState } from "../api/types";
import { useClient } from "../api/store";
import { newRequestId } from "../api/format";
import { currentLanguage } from "../i18n";
import { harnessName } from "./PresenceRows";
import { pointLive, smallPoint } from "../state/points";
import "../styles/points.css";

export const word = (en: string, simplified: string, traditional = simplified) =>
  currentLanguage() === "en" ? en : currentLanguage() === "zh-Hant" ? traditional : simplified;

export function pointStatus(p: DecisionPoint, project: ProjectState) {
  if (!pointLive(project, p) && (!p.outcome || p.pending)) {
    return word("No confirmed outcome", "未确认结果", "未確認結果");
  }
  if (p.pending) return {
    pause: word("Pause requested", "已请求暂停", "已請求暫停"),
    resume: word("Resume requested", "已请求继续", "已請求繼續"),
    abort: word("Abort requested", "已请求终止", "已請求終止"),
    revert: word("Revert requested", "已请求撤销", "已請求撤銷"),
  }[p.pending];
  if (p.outcome) return {
    applied: word("Applied", "已应用", "已套用"),
    paused: word("Paused", "已暂停", "已暫停"),
    resumed: word("Resumed", "已继续", "已繼續"),
    changed: word("Work changed · review needed", "已变更，待确认", "已變更，待確認"),
    incomplete: word("Incomplete · review needed", "未完成，待确认", "未完成，待確認"),
    aborted: word("Aborted", "已终止", "已終止"),
    reverted: word("Reverted", "已撤销", "已撤銷"),
  }[p.outcome];
  return p.held ? word("Checkpoint", "检查点", "檢查點") : word("About to apply", "即将应用", "即將套用");
}

function live(project: ProjectState) {
  return Object.values(project.points ?? {}).filter((p) => pointLive(project, p))
    .sort((a, b) => Number(b.held) - Number(a.held) || b.ts.localeCompare(a.ts));
}

function group(points: DecisionPoint[], render: (p: DecisionPoint) => React.ReactNode) {
  const smaller = points.filter(smallPoint);
  return <>
    {points.filter((p) => !smallPoint(p)).map(render)}
    {smaller.length > 0 && <details className="dp-more">
      <summary>{word("Smaller choices", "较小的选择", "較小的選擇")} · {smaller.length}
        <span>{smaller.map((p) => p.report.choice).join(" · ")}</span>
      </summary>
      {smaller.map(render)}
    </details>}
  </>;
}

export function TrayPoints({project, onOpen}: {
  project: ProjectState; onOpen: ((slug: string, id: string) => void) | undefined;
}) {
  const points = live(project);
  if (!points.length || !onOpen) return null;
  return <div className="dp-tray">
    {group(points, (p) => <button key={p.id} type="button" onClick={() => onOpen(project.summary.slug, p.id)}>
      <small>{project.summary.title} · {pointStatus(p, project)}</small>
      <strong>{p.report.choice}</strong>
    </button>)}
  </div>;
}

type Props = {
  project: ProjectState;
  canMutate: boolean;
  onRefresh: (() => void) | undefined;
};

export function DecisionPoints({project, canMutate, focus, target, onRefresh}: Props & {
  focus: string | undefined; target: {id: string} | null;
}) {
  const points = live(project);
  const [selected, setSelected] = useState<string | null>(null);
  const card = useRef<HTMLDivElement>(null);
  const open = (id: string) => {
    if (id === selected) card.current?.focus();
    else setSelected(id);
  };
  useLayoutEffect(() => { if (selected) card.current?.focus(); }, [selected]);
  useEffect(() => { if (focus) open(focus); }, [focus]);
  useEffect(() => { if (target) open(target.id); }, [target]);
  const point = selected ? project.points?.[selected] : null;
  if (!points.length && !point) return null;
  return <section className="sec dp">
    <div className="sec-h"><h3>{word("Decision points","决策点","決策點")}</h3></div>
    {group(points, (p) => <button type="button" key={p.id} className="dp-row"
      aria-expanded={selected === p.id} onClick={() => selected === p.id ? setSelected(null) : open(p.id)}>
      <span><strong>{p.report.choice}</strong><small>{project.features[p.node]?.title} · {p.report.consequence}</small></span>
      <span className={p.held ? "dp-hold" : ""}>{pointStatus(p, project)}</span>
    </button>)}
    {point && <div ref={card} tabIndex={-1} className="dp-card">
      <button className="link dp-close" type="button" onClick={() => setSelected(null)}>{word("Close","关闭","關閉")}</button>
      <PointCard key={point.id} project={project} p={point} canMutate={canMutate} onRefresh={onRefresh} />
    </div>}
  </section>;
}

function PointCard({ project, p, canMutate, onRefresh }: Props & {p: DecisionPoint}) {
  const client = useClient();
  const [message, setMessage] = useState("");
  const [preview, setPreview] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [sentRevision, setSentRevision] = useState<string>();
  const [error, setError] = useState(false);
  const step = project.features[p.node];
  const owner = step?.session;
  const active = pointLive(project, p);
  const report = p.report;
  const subject = Array.from(report.choice).slice(0, 85).join("") + " · " + p.id;
  const thread = Object.values(project.mail ?? {}).find((t) =>
    t.node === p.node && t.subject === subject && t.messages[0]?.author.role === "human");
  const locked = busy || !canMutate || !active || !owner;
  const waiting = !!p.pending || sentRevision === p.revision;
  const change = p.applied ? "revert" : "abort";
  const verb = p.applied ? word("Revert","撤销","撤銷") : word("Abort","终止","終止");
  const dependents = (step?.unblocks ?? []).map((n) => project.features[n])
    .filter((f) => f && (f.progress === "doing" || f.progress === "planned")).map((f) => f?.title);
  async function send(action?: PointAction) {
    if (locked || !owner || (action && waiting)) return;
    setBusy(true);
    setError(false);
    try {
      const common = {project: project.summary.slug, request_id: newRequestId()};
      if (action) {
        await client.requestPoint({...common, owner, action, id: p.id, revision: p.revision});
        setSentRevision(p.revision);
        setPreview(undefined);
      } else {
        await client.mailPost({...common, body: message.trim(), ...(thread ? {thread_id: thread.id} :
          {node: p.node, target_session: owner, subject})});
        setMessage("");
      }
    } catch {
      setError(true);
    } finally {
      setBusy(false);
      onRefresh?.();
    }
  }
  return <>
    <small>{harnessName(p.agent.harness)} · {step?.title ?? p.node} · {pointStatus(p, project)}</small>
    <h3>{report.choice}</h3>
    <small>{[
      report.scope_change && word("Scope change","范围变更","範圍變更"),
      report.user_visible && word("User-visible","用户可见","使用者可見"),
      report.costly && word("Costly to reverse","撤销成本高","撤銷成本高"),
    ].filter(Boolean).join(" · ")}</small><p>{report.consequence}</p>
    <dl>
      <dt>{word("Why","原因")}</dt><dd>{report.reason}</dd>
      {report.alternative && <><dt>{word("Alternative","备选","備選")}</dt><dd>{report.alternative}</dd></>}
      <dt>{word("Next","下一步")}</dt><dd>{report.next}</dd>
      {p.detail && <><dt>{word("Agent report","代理报告","代理報告")}</dt><dd>{p.detail}</dd></>}
      {active && <><dt>{word("Pause affects","暂停范围","暫停範圍")}</dt><dd>{[step?.title, ...dependents].join(" · ")}</dd></>}
    </dl>
    {active && p.held && <p className="dp-hold">
      {word("This branch is on hold. Independent steps can continue.","此分支等待中，独立步骤可继续。","此分支等待中，獨立步驟可繼續。")}
    </p>}
    {thread?.messages.map((m) => <p key={m.id}><b>{m.author.role === "human" ? word("You","你") : harnessName(m.author.agent.harness)}</b> {m.body}</p>)}
    {active && <>
      <textarea rows={2} disabled={locked} aria-label={word("Discuss this choice","讨论此选择","討論此選擇")}
        placeholder={word("Discuss this choice without pausing work…","讨论此选择，不暂停工作…","討論此選擇，不暫停工作…")}
        value={message} onChange={(e) => setMessage(e.target.value)} />
      <div className="dp-actions">
        <button type="button" disabled={locked || waiting} onClick={() => void send(p.held ? "resume" : "pause")}>
          {p.held ? word("Continue step","继续步骤","繼續步驟") : word("Pause step","暂停步骤","暫停步驟")}
        </button>
        <button type="button" disabled={locked || waiting} onClick={() => setPreview(p.revision)}>{verb}</button>
        <button type="button" disabled={locked || !message.trim()} onClick={() => void send()}>{word("Send","发送","傳送")}</button>
      </div>
      {waiting && <small role="status">{word("Requested · waiting for agent confirmation","已请求，等待代理确认","已請求，等待代理確認")}</small>}
      {preview === p.revision && !waiting && <div className="dp-confirm">
        <p>{p.applied ? word("Restore only this choice and its effects. Preserve unrelated work.","仅撤销此选择和相关影响。","僅撤銷此選擇和相關影響。") :
          word("Stop this choice before it takes effect. No rollback is authorized.","仅终止尚未应用的选择，不授权回滚。","僅終止尚未套用的選擇，不授權還原。")}</p>
        <p>{report.choice} · {p.detail ?? report.next}</p>
        <button type="button" disabled={locked} onClick={() => void send(change)}>{word("Request","请求","請求")} {verb}</button>
        <button type="button" onClick={() => setPreview(undefined)}>{word("Cancel","取消")}</button>
      </div>}
    </>}
    {error && <p role="alert">{word("Couldn’t send. Check the latest decision before retrying.","发送失败，请检查最新状态。","傳送失敗，請檢查最新狀態。")}</p>}
  </>;
}
