import { highlights, type Highlight } from "../state/highlights";
import { word, pointStatus } from "./DecisionPoints";
import { smallPoint } from "../state/points";
import { renderMsg } from "../i18n/msg";
import { currentLanguage, tx, type MessageKey } from "../i18n";
import { ReportLink } from "./Reports";
import { useEffect, useRef, useState } from "react";
import type { ActivityItem, DeliveryState, ProjectState, ReviewState } from "../api/types";
import { nextLimit, nextStep, remaining } from "../state/pagination";
import { reviewWaiting } from "../state/project";
import { Icon, type IconName } from "./Icon";
import { Thumbnail } from "./EvidenceCard";
import { squareState } from "./PlanMap";
import { PulseEvidenceList } from "./PulseEvidenceView";
import { useSlidingIndicator } from "../motion";

export const SHOWN = 6;
export const ACTIVITY_PAGE = 25;

export function clock(ts: string): string {
  const date = new Date(ts);
  return Number.isNaN(date.getTime())
    ? ""
    : date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });
}

function iconOf(name: string): IconName {
  const known: readonly string[] = [
    "check",
    "clock",
    "git-branch",
    "bot",
    "help-circle",
    "badge-check",
    "pause-circle",
    "radio",
    "target",
    "refresh-cw",
    "x",
    "user",
  ];
  return (known.includes(name) ? name : "circle-dot") as IconName;
}

export function activityKey(item: ActivityItem): string {
  return `${item.ts}|${item.msg?.key ?? ""}|${item.node ?? ""}`;
}

const DELIVERY_KEYS = new Set(["act.delivered", "act.accepted", "act.sent_back"]);
const DECISION_KEYS = new Set(["act.asked", "act.answered", "act.applied", "act.withdrew", "act.report"]);

export function isEvidenceItem(item: ActivityItem): boolean {
  return Boolean(item.evidence?.length || item.delivery || DELIVERY_KEYS.has(item.msg?.key ?? ""));
}

export function isDecisionItem(item: ActivityItem): boolean {
  return Boolean(item.point || item.report || DECISION_KEYS.has(item.msg?.key ?? ""));
}

export type ActivityFilter = "highlights" | "all" | "active" | "evidence" | "decisions" | "step";

const FILTERS: { id: Exclude<ActivityFilter, "step" | "highlights">; label: MessageKey }[] = [
  { id: "all", label: "tl.filter.all" },
  { id: "active", label: "tl.filter.active" },
  { id: "evidence", label: "tl.filter.evidence" },
  { id: "decisions", label: "tl.filter.decisions" },
];

type StepState = ReturnType<typeof squareState>;
const FINISHED: readonly StepState[] = ["done", "verified", "dropped"];

export function dayKey(ts: string): string {
  const date = new Date(ts);
  if (Number.isNaN(date.getTime())) return "";
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

export function dayLabel(ts: string, anchor: string): string {
  const date = new Date(ts);
  const now = new Date(anchor);
  if (Number.isNaN(date.getTime())) return "";
  if (!Number.isNaN(now.getTime())) {
    if (dayKey(ts) === dayKey(anchor)) return tx("tl.today");
    const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
    if (dayKey(ts) === dayKey(yesterday.toISOString())) return tx("tl.yesterday");
  }
  const sameYear = !Number.isNaN(now.getTime()) && now.getFullYear() === date.getFullYear();
  const language = currentLanguage();
  return date.toLocaleDateString(language === "en" ? "en-US" : language, {
    month: "short",
    day: "numeric",
    ...(sameYear ? {} : { year: "numeric" }),
  });
}

export interface ActivityDay {
  key: string;
  label: string;
  items: ActivityItem[];
}

export function groupByDay(items: ActivityItem[], anchor: string): ActivityDay[] {
  const days: ActivityDay[] = [];
  for (const item of items) {
    const key = dayKey(item.ts);
    const last = days[days.length - 1];
    if (last && last.key === key) last.items.push(item);
    else days.push({ key, label: dayLabel(item.ts, anchor), items: [item] });
  }
  return days;
}

function verdictOf(item: ActivityItem, delivery: DeliveryState): ReviewState {
  if (item.review_verdict === "accept") return "accepted";
  if (item.review_verdict === "send_back") return "sent_back";
  return delivery.review;
}

const VERDICT: Record<ReviewState, MessageKey> = {
  accepted: "tl.verdict.accepted",
  sent_back: "tl.verdict.sent_back",
  pending: "tl.verdict.pending",
};

export function VerdictPill({ review }: { review: ReviewState }) {
  return (
    <span className={`tl-verdict ${review}`} data-verdict={review}>
      {tx(VERDICT[review])}
    </span>
  );
}

export function DeliveryPreview({
  project,
  delivery,
  review,
  thumb,
  onOpen,
}: {
  project: string;
  delivery: DeliveryState;
  review: ReviewState;
  thumb: boolean;
  onOpen?: (() => void) | undefined;
}) {
  return (
    <span className={`adlv${thumb ? "" : " bare"}`} data-delivery={delivery.id} data-review={delivery.review}>
      {thumb ? (
        <span className="adlv-thumb">
          <Thumbnail project={project} delivery={delivery} />
        </span>
      ) : null}
      <span className="adlv-cap">
        <Icon name="package" />
        <span className="adlv-name">{delivery.name}</span>
        <VerdictPill review={review} />
        {onOpen ? (
          <button type="button" className="link" onClick={onOpen}>
            {tx("tray.open")}
          </button>
        ) : null}
      </span>
    </span>
  );
}

export function StepPill({
  state,
  node,
  onSelectNode,
}: {
  state: ProjectState;
  node: string;
  onSelectNode?: ((node: string) => void) | undefined;
}) {
  const feature = state.features[node];
  if (!feature) return null;
  const square = squareState(feature, reviewWaiting(state));
  const finished = square === "done" || square === "verified";
  const body = (
    <>
      {finished ? (
        <Icon name="check" className="astep-check" size={11} strokeWidth={2.6} />
      ) : square === "watching" ? (
        <Icon name="radio" className="astep-watch" size={11} strokeWidth={2.4} />
      ) : (
        <i className={`osw ${square}`} aria-hidden="true" />
      )}
      <span className="astep-t">{feature.title}</span>
    </>
  );
  return onSelectNode ? (
    <button
      type="button"
      className="astep"
      data-step-state={square}
      title={feature.node}
      aria-label={tx("tl.open_step", { x: feature.title })}
      onClick={() => onSelectNode(node)}
    >
      {body}
    </button>
  ) : (
    <span className="astep" data-step-state={square} title={feature.node}>
      {body}
    </span>
  );
}

interface EntryProps {
  onOpenPoint?: ((id: string) => void) | undefined;
  item: ActivityItem;
  project?: string | undefined;
  state?: ProjectState | undefined;
  onSelectNode?: ((node: string) => void) | undefined;
  onOpenNeed?: ((needId: string) => void) | undefined;
  showStep?: boolean;
  thumb?: boolean;
  highlighted?: boolean;
}

export function ActivityEntry({
  item,
  onOpenPoint,
  project,
  state,
  onSelectNode,
  onOpenNeed,
  showStep = true,
  thumb = true,
  highlighted = false,
}: EntryProps) {
  const ref = useRef<HTMLLIElement | null>(null);
  useEffect(() => {
    if (highlighted) ref.current?.scrollIntoView?.({ block: "nearest" });
  }, [highlighted]);
  const text = renderMsg(item.msg, item.text);
  const feature = item.node && state ? state.features[item.node] : undefined;
  const delivery = item.delivery && state ? state.deliveries[item.delivery] : undefined;
  const need =
    delivery && delivery.review === "pending"
      ? state?.needs_you.find((row) => row.kind === "review" && row.source === delivery.id)
      : undefined;
  const classes = [item.actor_kind === "human" ? "you" : "", highlighted ? "hl" : ""].filter(Boolean).join(" ");
  return (
    <li ref={ref} className={classes} data-activity={activityKey(item)}>
      <span className="adot" aria-hidden="true">
        <Icon name={iconOf(item.icon)} />
      </span>
      <span className="atext">
        <span className="aline">
          {item.node && onSelectNode && !feature ? (
            <button type="button" className="alink" onClick={() => onSelectNode(item.node!)}>
              {text}
            </button>
          ) : (
            <span>{text}</span>
          )}
          {item.point && onOpenPoint && (
            <button className="link" type="button" onClick={() => onOpenPoint(item.point!)}>
              {word("View decision", "查看决策", "查看決策")}
            </button>
          )}
          {feature && showStep && state ? (
            <StepPill state={state} node={feature.node} onSelectNode={onSelectNode} />
          ) : null}
        </span>
        {item.detail && item.detail !== feature?.title ? <span className="adetail">{item.detail}</span> : null}
        {item.report && project ? <ReportLink project={project} blob={item.report} /> : null}
        {item.evidence?.length && project ? <PulseEvidenceList project={project} evidence={item.evidence} /> : null}
        {delivery && project ? (
          <DeliveryPreview
            project={project}
            delivery={delivery}
            review={verdictOf(item, delivery)}
            thumb={thumb}
            {...(need && onOpenNeed ? { onOpen: () => onOpenNeed(need.id) } : {})}
          />
        ) : null}
      </span>
      <time dateTime={item.ts}>{clock(item.ts)}</time>
    </li>
  );
}

export function ActivityDays({
  items,
  anchor,
  highlight,
  ...entry
}: Omit<EntryProps, "item" | "thumb" | "highlighted"> & {
  items: ActivityItem[];
  anchor: string;
  highlight?: string | null | undefined;
}) {
  const thumbs = new Set<string>();
  return (
    <>
      {groupByDay(items, anchor).map((day, index) => (
        <div key={`${day.key}-${index}`} className="aday" role="group" aria-label={day.label}>
          <div className="aday-h">{day.label}</div>
          <ol className="afeed">
            {day.items.map((item, at) => {
              const thumb = item.delivery ? !thumbs.has(item.delivery) : false;
              if (item.delivery) thumbs.add(item.delivery);
              return (
                <ActivityEntry
                  key={`${item.ts}-${at}`}
                  item={item}
                  thumb={thumb}
                  highlighted={highlight === activityKey(item)}
                  {...entry}
                />
              );
            })}
          </ol>
        </div>
      ))}
    </>
  );
}

function HighlightRow({row, state, anchor, ...entry}: Omit<EntryProps, "item" | "state"> & {
  row: Highlight; state: ProjectState; anchor: string;
}) {
  const item = row.head;
  const point = item.point ? state.points?.[item.point] : undefined;
  const step = item.node && state.features[item.node];
  const message = item.msg?.args?.message;
  const title = point?.report.choice ?? (message?.t === "text" ? message.v : renderMsg(item.msg, item.text));
  const proof = row.history.flatMap((i) => i.evidence ?? []);
  const [expanded, setExpanded] = useState(false);
  return <article className="hl-row">
    <div>
      {row.failed.map((check, i) => <span key={i} className="hl-fail">
        {word("Check failed", "检查失败", "檢查失敗")} · {check.label}{check.summary && " — " + check.summary}
      </span>)}
      <strong>{title}</strong>
      {point && <><span>{pointStatus(point, state)} · {point.detail ?? point.report.consequence}</span>
        <button className="link" type="button" onClick={() => entry.onOpenPoint?.(point.id)}>
          {word("View decision", "查看决策", "查看決策")}
        </button></>}
      {!point && item.detail && item.detail !== (step && step.title) && <span>{item.detail}</span>}
      {item.node && step && <StepPill state={state} node={item.node} onSelectNode={entry.onSelectNode} />}
      {(row.history.length > 1 || proof.length > 0 || item.delivery || item.report) &&
        <details className="hl-history" onToggle={(event) => setExpanded(event.currentTarget.open)}>
          <summary>{word("Details","详情","詳情")} · {row.history.length} {word(row.history.length === 1 ? "event" : "events","条记录","條記錄")}
            {proof.length > 0 && " · " + proof.length + " " + word(proof.length === 1 ? "evidence item" : "evidence items","项证据","項證據")}
            {item.delivery && " · " + word("Demo", "演示", "展示")}
          </summary>
          {expanded && <ActivityDays items={row.history} anchor={anchor} state={state} showStep={false} {...entry} />}
        </details>}
    </div>
    <span className="hl-meta"><span>{item.actor}</span><time dateTime={item.ts}>{dayKey(item.ts) === dayKey(anchor) ? "" : dayLabel(item.ts, anchor) + " · "}{clock(item.ts)}</time></span>
  </article>;
}

export function ActivityFeed({
  items,
  onOpenPoint,
  onSelectNode,
  onOpenNeed,
  project,
  state,
  anchor,
  focus,
}: {
  items: ActivityItem[] | undefined;
  onOpenPoint?: (id: string) => void;
  onSelectNode?: (node: string) => void;
  onOpenNeed?: (needId: string) => void;
  project?: string;
  state?: ProjectState;
  anchor?: string;
  focus?: string | null | undefined;
}) {
  const [chosen, setChosen] = useState<ActivityFilter>(onOpenPoint && state ? "highlights" : "all");
  const focused = focus && state ? state.features[focus] : undefined;
  const filter: ActivityFilter = chosen === "step" && !focused ? "all" : chosen;
  const [paged, setPaged] = useState({ filter, limit: SHOWN });
  let limit = paged.limit;
  if (paged.filter !== filter) {
    limit = SHOWN;
    setPaged({ filter, limit });
  }
  const setLimit = (next: (value: number) => number) =>
    setPaged((current) => ({ ...current, limit: next(current.limit) }));
  const chipBar = useRef<HTMLDivElement | null>(null);
  const chipThumb = useSlidingIndicator({ containerRef: chipBar, activeKey: filter });
  if (!items?.length) return <div className="muted-note">{tx("act.none")}</div>;
  const now = anchor ?? new Date().toISOString();
  const waiting = state ? reviewWaiting(state) : undefined;
  const open = (item: ActivityItem) => {
    const feature = item.node && state ? state.features[item.node] : undefined;
    return Boolean(feature && !FINISHED.includes(squareState(feature, waiting)));
  };
  const matches = (item: ActivityItem) =>
    filter === "all" ||
    (filter === "active" && open(item)) ||
    (filter === "evidence" && isEvidenceItem(item)) ||
    (filter === "decisions" && isDecisionItem(item)) ||
    (filter === "step" && item.node === focused?.node);
  const grouped = state ? highlights(items, state) : [];
  const small = grouped.filter((row) => {
    const point = row.head.point && state?.points?.[row.head.point];
    return point && smallPoint(point);
  });
  const main = grouped.filter((row) => !small.includes(row));
  const filtered = filter === "highlights" ? main.map((row) => row.head) : items.filter(matches);
  const countOf = (id: Exclude<ActivityFilter, "step">) =>
    id === "all"
      ? items.length
      : items.filter((item) =>
          id === "active" ? open(item) : id === "evidence" ? isEvidenceItem(item) : isDecisionItem(item),
        ).length;
  const shown = filtered.slice(0, limit);
  const left = remaining(filtered.length, limit);
  const step = nextStep(filtered.length, limit, ACTIVITY_PAGE);
  const fewer = limit > SHOWN && filtered.length > SHOWN;
  return (
    <div className="atl">
      {state ? (
        <div className="tl-chips m-slider-track" role="group" aria-label={tx("tl.filter.label")} ref={chipBar}>
          {onOpenPoint && <button type="button" className="tl-chip" aria-pressed={filter === "highlights"}
            onClick={() => setChosen("highlights")}>{word("Highlights", "重点", "重點")}
            <span className="tl-chip-n" aria-hidden="true">{grouped.length}</span>
          </button>}
          {FILTERS.map((option) => (
            <button
              key={option.id}
              type="button"
              className="tl-chip"
              aria-pressed={filter === option.id}
              onClick={() => setChosen(option.id)}
            >
              {tx(option.label)}
              <span className="tl-chip-n" aria-hidden="true">
                {countOf(option.id)}
              </span>
            </button>
          ))}
          {focused ? (
            <button
              type="button"
              className="tl-chip step"
              aria-pressed={filter === "step"}
              onClick={() => setChosen(filter === "step" ? "all" : "step")}
            >
              <Icon name="target" />
              {tx("tl.filter.step", { x: focused.title })}
            </button>
          ) : null}
          <span ref={chipThumb} className="m-slider-thumb" aria-hidden="true" />
        </div>
      ) : null}
      {filter === "highlights" && state ? (
        <div className="hl-list">
          {main.slice(0, limit).map((row) => <HighlightRow key={row.key} row={row} state={state} anchor={now}
            project={project} onSelectNode={onSelectNode} onOpenNeed={onOpenNeed} onOpenPoint={onOpenPoint} />)}
          {small.length > 0 && <details className="dp-more"><summary>{word("Smaller choices","较小的选择","較小的選擇")} · {small.length}</summary>
            {small.map((row) => <HighlightRow key={row.key} row={row} state={state} anchor={now}
              project={project} onSelectNode={onSelectNode} onOpenPoint={onOpenPoint} />)}
          </details>}
        </div>
      ) : shown.length ? (
        <ActivityDays
          onOpenPoint={onOpenPoint}
          items={shown}
          anchor={now}
          project={project}
          state={state}
          onSelectNode={onSelectNode}
          onOpenNeed={onOpenNeed}
        />
      ) : (
        <div className="muted-note">{tx("tl.filter.none")}</div>
      )}
      {left > 0 || fewer ? (
        <div className="amore-row">
          {left > 0 ? (
            <button
              type="button"
              className="link amore"
              onClick={() => setLimit((value) => nextLimit(value, ACTIVITY_PAGE, filtered.length))}
            >
              {step === left ? tx("act.all", { n: filtered.length }) : tx("act.more", { n: step, rest: left })}
            </button>
          ) : null}
          {fewer ? (
            <button type="button" className="link amore" onClick={() => setLimit(() => SHOWN)}>
              {tx("act.fewer")}
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
