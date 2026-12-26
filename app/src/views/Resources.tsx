import { useState, type FormEvent } from "react";
import { formatAgo, formatRemaining, newRequestId } from "../api/format";
import { useClient } from "../api/store";
import type { ProjectState } from "../api/types";
import { amount, historyWithUnits, isHidden, isPercent, liveResources, poolReadings, type Resource, type ResourceAction, type ResourceMode, type ResourceWindow } from "../api/resources";
import { word as w } from "../components/DecisionPoints";
import { Icon } from "../components/Icon";
import { tx } from "../i18n";
import "../styles/resources.css";

const period = (value: ResourceWindow) => ({
  five_hours: w("5 hours","5 小时","5 小時"), week: w("Week","每周","每週"), lifetime: w("No reset","不重置"),
})[value] ?? value;
const date = (at: string) => new Date(at).toLocaleString(undefined, {month:"short",day:"numeric",hour:"2-digit",minute:"2-digit"});
const HOUR = 3600000;
function resetsIn(reset: string, now: string) {
  const left = Date.parse(reset) - Date.parse(now);
  const time = left >= 48*HOUR ? tx("time.day",{n:Math.floor(left/(24*HOUR))}) : left >= 10*HOUR ? tx("time.hour",{n:Math.floor(left/HOUR)}) : formatRemaining(reset,now);
  return w(`Resets in ${time}`,`${time}后重置`,`${time}後重置`);
}
const available = () => w("Available","可用");
const planned = () => w("Planned","计划","計畫");
const grant = () => w("Authorized","授权","授權");
const modeLabel = (mode: ResourceMode) => ({
  observe:w("Observe","观察","觀察"), propose:w("Propose","提议","提議"),
  adaptive:w("Adaptive","自适应","自適應"), delegated:w("Delegated","委托","委託"),
})[mode] ?? mode;

function warning(row: Resource) {
  if (row.conflicts.length) return w("Conflicting edits","编辑冲突","編輯衝突");
  if (row.overallocated) return w("Plans exceed availability","计划超过可用额度","計畫超過可用額度");
  if (row.stale) return w("Reading out of date","读数已过期","讀數已過期");
  return "";
}

export function ResourceSummary({project, pool, open}: {project: ProjectState; pool: ProjectState[]; open: () => void}) {
  const live = liveResources(project);
  const rows = live.map(([,row])=>row);
  if (!rows.length) return null;
  const risk = rows.find(warning);
  const row = risk ?? rows[0]!;
  const meter=live[0]![0];
  const readings=rows.length===1 ? poolReadings(pool.flatMap(p=>{
    const r=p.resources?.[meter];
    return r && !isHidden(r) && r.unit===row.unit && r.window===row.window ? [r] : [];
  })) : [];
  return <button type="button" className="link res-summary" onClick={open}>
    {tx("proj.tab.resources")} · {risk ? row.label + " · " + warning(row) : rows.length === 1 ?
      row.label + " · " + available() + " " + amount(readings.length===1 ? readings[0]?.remaining : null,row.unit) : rows.length} ›
  </button>;
}

function status(value?: string | null) {
  if (!value) return "—";
  const labels: Record<string,string> = {
    measured:w("Measured","实测","實測"), estimated:w("Estimated","估算"), partial:w("Partial","部分"),
    saved:w("Saved","已保存","已儲存"), received:w("Received","已收到"), applied:w("Applied","已应用","已套用"),
    unable:w("Unable to apply","无法应用","無法套用"), allocate:planned(), grant:grant(),
    declare:w("Details","详情","詳情"), observe:w("Reading","读数","讀數"), release:w("Released","已释放","已釋放"),
    receipt:w("Receipt","回执","回執"), consume:w("Used","已用"), resolve:w("Resolved","已解决","已解決"),
    remove:w("Removed","已移除"),
  };
  return labels[value] ?? value;
}

const unitName = (unit: string) => isPercent(unit) ? "%" : unit;
const formTitle = (kind: Editor) => ({
  observe:w("Update reading","更新读数","更新讀數"), allocate:w("Plan","计划","計畫"), grant:w("Authorization","授权","授權"),
  declare:w("Edit","编辑","編輯"), resolve:w("Resolve conflict","处理冲突","處理衝突"), remove:w("Remove","移除"), restore:w("Restore","恢复","復原"),
})[kind];
type Editor = "observe" | "declare" | "allocate" | "grant" | "resolve" | "remove" | "restore";
function Edit({project, meter, row, kind, done, link, taken}: {
  link?: Resource | undefined; taken?: Set<string>;
  project: ProjectState; meter: string; row?: Resource; kind: Editor; done: () => void;
}) {
  const client = useClient();
  const [base] = useState(row?.revision);
  const [error,setError] = useState("");
  const [saving,setSaving] = useState(false);
  const [unit,setUnit] = useState(row?.unit ?? "");
  const [span,setSpan] = useState<ResourceWindow>(row?.window ?? "lifetime");
  const [left,setLeft] = useState("");
  const resets = !!row && (unit.trim()!==row.unit || span!==row.window) &&
    (!!row.observation || row.limit!=null || row.planned!=null || row.actual!=null);
  const unused = !!row && isPercent(row.unit) && Number(left)===100;
  const stale = base !== row?.revision;
  async function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (stale || saving || !client.adjustResource) return;
    const form = new FormData(event.currentTarget);
    const field = (key: string) => String(form.get(key) ?? "").trim();
    if (kind==="declare" && !row && project.resources?.[field("meter")]?.removed) {
      setError(w("This ID was removed. Restore it under Removed.","该标识已移除，请在「已移除」中恢复。","此識別碼已移除，請在「已移除」中復原。"));
      return;
    }
    if (kind==="declare" && !row && !link && taken?.has(field("meter"))) {
      setError(w("This ID is in the pool. Link the existing resource.","该标识已在池中，请关联已有资源。","此識別碼已在池中，請連結現有資源。"));
      return;
    }
    const value = Math.round(Number(field("amount")) * 1000);
    let action: ResourceAction;
    switch (kind) {
      case "declare": action = link ? {kind,label:link.label,access:link.access,capability:link.capability,
        unit:link.unit,window:link.window} : {kind,label:field("label"),access:field("access"),capability:field("capability"),
        unit:unit.trim(),window:span}; break;
      case "restore": if (!row) return;
        action = {kind:"declare",label:row.label,access:row.access,capability:row.capability,unit:row.unit,window:row.window}; break;
      case "remove": action = {kind}; break;
      case "observe": action = {kind,remaining:value,source:field("source"),at:new Date().toISOString(),
        confidence:field("confidence") as "measured" | "estimated" | "partial",
        ...(field("reset") ? {reset:new Date(field("reset")).toISOString()} : {})}; break;
      case "grant": action = {kind,mode:field("mode") as ResourceMode,limit:value,...(field("session") ? {session:field("session")} : {})}; break;
      case "allocate": action = {kind,planned:value}; break;
      case "resolve": action = {kind,conflict:field("conflict")}; break;
    }
    setSaving(true);
    try {
      await client.adjustResource({project:project.summary.slug,request_id:newRequestId(),
        change:{meter:meter || field("meter"),...(base ? {base} : {}),reason:field("reason"),action}});
      done();
    } catch (e) {
      setError(e instanceof Error ? e.message : w("Could not save","保存失败","儲存失敗"));
      setSaving(false);
    }
  }
  return <form className="res-form" aria-label={formTitle(kind)} onSubmit={save} onKeyDown={(e)=>{if(e.key==="Escape"){e.stopPropagation();done();}}}>
    {kind === "declare" && !link && <>
      {!row && <label>{w("Stable meter ID","固定资源标识","固定資源識別碼")}<input name="meter" pattern="[-a-z0-9]+" maxLength={32} required /></label>}
      <label>{w("Name","名称","名稱")}<input name="label" required defaultValue={row?.label}/></label>
      <label>{w("Unit","单位","單位")}<input name="unit" required maxLength={16} value={unit} onChange={e=>setUnit(e.target.value)}/></label>
      <label>{w("Window","周期","週期")}<select name="window" value={span} onChange={e=>setSpan(e.target.value as ResourceWindow)}>{(["lifetime","five_hours","week"] as const).map(v=><option key={v} value={v}>{period(v)}</option>)}</select></label>
      <label>{w("Access method","访问方式","存取方式")}<input name="access" required defaultValue={row?.access}/></label>
      <label>{w("Capability","能力")}<input name="capability" required defaultValue={row?.capability}/></label>
    </>}
    {kind === "observe" && row && <>
      <label>{available()} · {unitName(row.unit)}<input type="number" min="0" step="0.001" required name="amount" value={left} onChange={e=>setLeft(e.target.value)}/></label>
      <label>{w("Source","来源","來源")}<input name="source" required /></label>
      <label>{w("Confidence","可信度")}<select name="confidence">
        {["measured","estimated","partial"].map(c=><option key={c} value={c}>{status(c)}</option>)}
      </select></label>
      {row.window!=="lifetime" && <label>{w("Next reset","下次重置")}<input name="reset" type="datetime-local" required={!unused}/></label>}
    </>}
    {kind === "grant" && <>
      <label>{w("Control","权限","權限")}<select name="mode" defaultValue={row?.mode}>
        {(["observe","propose","adaptive","delegated"] as const).map(m=><option key={m} value={m}>{modeLabel(m)}</option>)}
      </select></label>
      <label>{w("Session","会话","工作階段")}<select name="session" defaultValue={row?.session ?? ""}>
        <option value="">{w("Owner only","仅限本人","僅限本人")}</option>
        {Array.from(new Set([...Object.keys(project.sessions),...(row?.session ? [row.session] : [])])).map(id=>
          <option key={id} value={id}>{project.sessions[id]?.harness ?? "agent"} · {id.slice(-6)}</option>)}
      </select></label>
    </>}
    {row && (kind==="allocate" || kind==="grant") && <label>{kind==="grant"?grant():planned()} · {unitName(row.unit)}
      <input type="number" required min="0" step="0.001" name="amount" defaultValue={row[kind==="grant"?"limit":"planned"] == null ? "" : (kind==="grant"?row.limit!:row.planned!)/1000}/>
    </label>}
    {kind==="resolve" && <label>{w("Keep current and dismiss conflict","保留当前值并解除冲突","保留目前值並解除衝突")}
      <select name="conflict">{row?.conflicts.map(id=><option key={id}>{id}</option>)}</select>
    </label>}
    {kind==="declare" && resets && <span role="status">{w("Clears the reading, authorization and plan.","会清除读数、授权和计划。","會清除讀數、授權和計畫。")}</span>}
    <label>{w("Reason","原因")}<input name="reason" required maxLength={120}/></label>
    {(error || stale) && <span role="alert">{stale ? w("Changed elsewhere. Reopen to edit.","数据已更新，请重新编辑。","資料已更新，請重新編輯。") : error}</span>}
    <div className="res-submit">
      <button type="submit" className={kind==="remove" ? "btn sm danger" : "btn sm primary"} disabled={stale || saving}>{kind==="remove" || kind==="restore" ? formTitle(kind) : w("Save","保存","儲存")}</button>
      <button type="button" className="btn sm ghost" disabled={saving} onClick={done}>{w("Cancel","取消")}</button>
    </div>
  </form>;
}

interface Props {
  projects: ProjectState[];
  pool?: ProjectState[];
  canMutate: boolean;
  refresh: (()=>void) | undefined;
  openAgent?: (id:string)=>void;
  openProject?: (slug:string)=>void;
  focus?: string | undefined;
  now?: string | undefined;
}

function groupResources(projects: ProjectState[]) {
  const groups=new Map<string,{project:ProjectState;meter:string;row:Resource}[]>();
  for (const project of projects) for (const [meter,row] of liveResources(project)) {
    const key=JSON.stringify([meter,row.unit,row.window]);
    const rows=groups.get(key) ?? [];
    rows.push({project,meter,row});
    groups.set(key,rows);
  }
  return groups;
}

function Register({targets,pool,done}:{targets:ProjectState[]; pool:ReturnType<typeof groupResources>; done:()=>void}) {
  const [slug,selectProject]=useState(targets.length===1 ? targets[0]!.summary.slug : "");
  const [key,selectMeter]=useState("");
  const project=targets.find(p=>p.summary.slug===slug);
  const choices=Array.from(pool,([id,rows])=>({id,...rows[0]!}));
  const link=choices.find(c=>c.id===key && !Object.hasOwn(project?.resources ?? {},c.meter));
  return <>
    <div className="res-form">
      <label>{w("Project","项目","專案")}<select value={slug} onChange={e=>{selectProject(e.target.value);selectMeter("");}}>
        <option value="">{w("Choose a project","选择项目","選擇專案")}</option>
        {targets.map(({summary:p})=><option key={p.slug} value={p.slug}>{p.title} · {p.slug}</option>)}
      </select></label>
      {project && choices.length>0 && <label>{w("Resource pool","资源池","資源池")}<select value={key} onChange={e=>selectMeter(e.target.value)}>
        <option value="">{w("New resource","新建资源","新增資源")}</option>
        {choices.map(({id,meter,row})=><option key={id} value={id} disabled={Object.hasOwn(project.resources ?? {},meter) || !!row.conflicts.length}>
          {row.label} · {meter} · {row.unit} · {period(row.window)}
        </option>)}
      </select></label>}
      {(!project || (key && (!link || link.row.conflicts.length>0))) && <button type="button" className="btn sm ghost" onClick={done}>{w("Cancel","取消")}</button>}
    </div>
    {project && (!key || (link && !link.row.conflicts.length)) &&
      <Edit key={JSON.stringify([slug,key,link?.row.revision])} project={project} meter={link?.meter ?? ""} kind="declare"
        taken={new Set(choices.map(c=>c.meter))} link={link?.row} done={done}/>}
  </>;
}

type Entry = {project:ProjectState;meter:string;row:Resource};

const newest = (readings: ReturnType<typeof poolReadings>) => readings.slice().sort((a,b)=>Date.parse(b.at)-Date.parse(a.at))[0];

function Balance({row,readings,now}:{row:Resource;readings:ReturnType<typeof poolReadings>;now:string}) {
  const latest=newest(readings);
  const o=latest ?? row.observation;
  if (!o) return <span className="res-none">{w("No reading yet","暂无读数","暫無讀數")}</span>;
  const old=!latest;
  const percent=isPercent(row.unit) ? Math.min(100,o.remaining/1000) : null;
  const level=old ? "old" : o.remaining===0 ? "empty" : percent!==null && percent<=20 ? "low" : "ok";
  const when=old ? (!row.stale ? status(o.confidence) : o.reset && Date.parse(o.reset)<=Date.parse(now) ? w("Reset since","已重置，待更新","已重置，待更新") : formatAgo(o.at,now)) : o.reset ? resetsIn(o.reset,now)
    : row.window==="lifetime" ? formatAgo(o.at,now) : w("Not started","尚未开始","尚未開始");
  return <span className="res-balance" data-level={level}>
    <span className="res-bar" aria-hidden="true">{percent!==null && <i style={{inlineSize:percent+"%"}}/>}</span>
    <b>{amount(o.remaining,row.unit)}</b>
    <span className="res-when" title={o.reset ? date(o.reset) : undefined}>{when}</span>
  </span>;
}

function Share({entry,editable,openProject,openAgent,edit,setEdit,done}:{
  entry:Entry; editable:boolean; done:()=>void; edit:Editor|null; setEdit:(kind:Editor)=>void;
  openProject:Props["openProject"]; openAgent:Props["openAgent"];
}) {
  const {project,meter,row}=entry;
  const [past,setPast]=useState(false);
  const writable=editable && !project.summary.archived && ["week","five_hours","lifetime"].includes(row.window);
  const kinds: Editor[]=row.conflicts.length ? ["resolve"] : ["observe","grant",...(row.limit!=null ? ["allocate" as const] : []),"declare","remove"];
  const figures=([[grant(),row.limit],[planned(),row.planned],[w("Used","已用"),row.actual]] as const).filter(([,v])=>v!=null);
  return <div className="res-share">
    <div className="res-line">
      {openProject && <button type="button" className="link" onClick={()=>openProject(project.summary.slug)}>{project.summary.title}</button>}
      {figures.length ? <>
        <span className="res-figures">{figures.map(([label,v])=><span key={label}>{label} <b>{amount(v,row.unit)}</b></span>)}</span>
        <span>{modeLabel(row.mode)}{row.adjustment && <> · {status(row.adjustment)}</>}</span>
      </> : <span>{w("No authorization set","未设授权","未設授權")}</span>}
      {row.session && openAgent && <button type="button" className="link" onClick={()=>openAgent(row.session!)}>agent · {row.session.slice(-6)}</button>}
    </div>
    <div className="res-actions">
      {writable && kinds.map(kind=><button key={kind} type="button" className={kind==="remove" ? "btn sm ghost danger" : "btn sm ghost"} aria-pressed={edit===kind}
        onClick={()=>edit===kind ? done() : setEdit(kind)}>{formTitle(kind)}</button>)}
      <button type="button" className="btn sm ghost" aria-expanded={past} onClick={()=>setPast(!past)}>{w("History","历史","歷史")} {row.history.length}</button>
    </div>
    {writable && edit && <Edit key={edit} project={project} meter={meter} row={row} kind={edit} done={done}/>}
    {past && <ol className="res-history">
      {historyWithUnits(row).map(h=>{
        const a=h.change.action;
        const v=a.planned ?? a.limit ?? a.total ?? a.remaining;
        return <li key={h.id} data-conflict={h.conflict || undefined}>
          <time dateTime={h.at}>{date(h.at)}</time>
          <span>{status(a.kind)}{a.status && <> · {status(a.status)}</>}{v!=null && <> · {amount(v,h.unit)}</>}{h.conflict && <> · {w("Conflict","冲突","衝突")} {h.id.slice(-6)}</>}</span>
          <span>{h.change.reason}</span>
          <span>{h.session ? "agent · "+h.session.slice(-6) : w("You","你")}</span>
        </li>;
      })}
    </ol>}
  </div>;
}

export function Resources({projects,pool=projects,canMutate,refresh,openAgent,openProject,focus,now=new Date().toISOString()}:Props) {
  const client = useClient();
  const [edit,setEdit]=useState<{key:string;kind:Editor}|null>(null);
  const done=()=>{setEdit(null);refresh?.();};
  const groups=groupResources(projects);
  const catalog=pool===projects ? groups : groupResources(pool);
  const targets=projects.filter(p=>!p.summary.archived);
  const editable=canMutate && !!client.adjustResource;
  const removed=projects.flatMap(project=>Object.entries(project.resources ?? {}).filter(([,row])=>isHidden(row)).map(([meter,row])=>({project,meter,row})));
  const sorted=Array.from(groups).sort(([,a],[,b])=>a[0]!.row.label.localeCompare(b[0]!.row.label) || a[0]!.meter.localeCompare(b[0]!.meter));
  const [open,setOpen]=useState<string|null>(()=>sorted.find(([,rows])=>rows[0]!.meter===focus)?.[0] ?? null);
  return <div className="resources">
    <div className="sec-h"><h3>{tx("proj.tab.resources")} {groups.size>0 && <small>{groups.size}</small>}</h3>
      {editable && targets.length>0 && <button type="button" className="btn sm" onClick={()=>setEdit({key:"",kind:"declare"})}><Icon name="plus" size={13}/>{w("Add","添加","新增")}</button>}
    </div>
    {editable && targets.length>0 && edit?.key==="" && <Register targets={targets} pool={catalog} done={done}/>}
    {!groups.size && !edit && <p>{w("No resources yet. Add one, or ask an agent to report it.","还没有资源。可以自己添加，也可以让 agent 登记。","還沒有資源。可以自己新增，也可以讓 agent 登記。")}</p>}
    {sorted.length>0 && <ul className="res-list">{sorted.map(([key,rows])=>{
      const first=rows[0]!;
      const shown=open===key;
      const readings=poolReadings((catalog.get(key) ?? rows).map(r=>r.row));
      const risk=rows.map(r=>r.row).find(r=>r.conflicts.length || r.overallocated);
      const o=newest(readings) ?? first.row.observation;
      return <li key={key} data-open={shown || undefined}>
        <button type="button" className="res-head" aria-expanded={shown} onClick={()=>{setOpen(shown ? null : key);setEdit(null);}}>
          <Icon name="chevron-right" size={13} className="res-chevron"/>
          <span className="res-name"><span>{first.row.label}</span> <small>{period(first.row.window)}</small>
            {risk && <strong>{warning(risk)}</strong>}</span>
          <Balance row={first.row} readings={readings} now={now}/>
        </button>
        {shown && <div className="res-detail">
          <p>{[first.row.capability,first.row.access,first.meter].join(" · ")}
            {o && <> · {w(`Read ${formatAgo(o.at,now)} from ${o.source}`,`${formatAgo(o.at,now)}读自 ${o.source}`,`${formatAgo(o.at,now)}讀自 ${o.source}`)}{o.confidence!=="measured" && <> · {status(o.confidence)}</>}</>}</p>
          {rows.map(entry=>{
            const id=entry.project.summary.slug+"/"+entry.meter;
            return <Share key={id} entry={entry} editable={editable} openProject={openProject} openAgent={openAgent}
              edit={edit?.key===id ? edit.kind : null} setEdit={kind=>setEdit({key:id,kind})} done={done}/>;
          })}
        </div>}
      </li>;
    })}</ul>}
    {removed.length>0 && <details className="res-removed">
      <summary>{w("Removed","已移除")} · {removed.length}</summary>
      {removed.map(({project,meter,row})=>{
        const id=project.summary.slug+"/"+meter;
        return <div key={id} className="res-share">
          <div className="res-line"><span>{row.label} · {period(row.window)} · {meter}{openProject && <> · {project.summary.title}</>}</span>
            {editable && !project.summary.archived && <button type="button" className="btn sm ghost" onClick={()=>setEdit({key:id,kind:"restore"})}>{w("Restore","恢复","復原")}</button>}</div>
          {editable && edit?.key===id && <Edit key={edit.kind} project={project} meter={meter} row={row} kind={edit.kind} done={done}/>}
        </div>;
      })}
    </details>}
  </div>;
}
