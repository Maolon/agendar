import { useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { formatHostTag, newRequestId } from "../api/format";
import { useClient } from "../api/store";
import type { ActivityItem, CloseReason, FeatureState, ProjectState } from "../api/types";
import { OverlayPortal } from "../motion";
import { tx } from "../i18n";
import { formatDeadline } from "../state/agenda";
import { useOpenInbox } from "../state/mailbox";
import { canDrop, DROP_NOTE_MAX, droppedLabel } from "../state/drop";
import { isWatching } from "../state/moving";
import { PROGRESS_LABEL, reviewWaiting } from "../state/project";
import { ActivityDays, activityKey, DeliveryPreview, StepPill } from "./ActivityFeed";
import { CopyText } from "./CopyText";
import { Icon } from "./Icon";
import { attemptItems, harnessLabel, Timeline, WatchSummary } from "./NowCards";
import { squareState } from "./PlanMap";
import { ReportLink } from "./Reports";
import { StepDrop } from "./StepDrop";

export const RECENT_SHOWN = 5;

export function canClose(feature: Pick<FeatureState, "progress">, reason: CloseReason): boolean {
  if (feature.progress === "planned" || feature.progress === "doing") return true;
  return feature.progress === "dropped" && reason === "completed";
}

export function canReopen(feature: Pick<FeatureState, "progress" | "owner_close" | "claim">): boolean {
  if (feature.progress === "dropped" || feature.owner_close) return true;
  return feature.progress === "doing" && feature.claim !== undefined && feature.claim.state !== "held";
}

export function stepRequests() {
  let last: { key: string; id: string } | null = null;
  return <T extends object>(body: T): T & { request_id: string } => {
    const key = JSON.stringify(body);
    if (last?.key !== key) last = { key, id: newRequestId() };
    return { request_id: last.id, ...body };
  };
}

export type StepOutcome = CloseReason | "reopened";

export function stepStatusLine(project: ProjectState, feature: FeatureState): string {
  const close = feature.owner_close;
  if (close) {
    const by = close.superseded_by ? (project.features[close.superseded_by]?.title ?? close.superseded_by) : "";
    const head =
      close.reason === "completed"
        ? tx("si.closed_done")
        : by
          ? tx("si.closed_superseded_by", { x: by })
          : tx("si.closed_superseded");
    return close.note ? `${head} · ${close.note}` : head;
  }
  if (feature.progress === "dropped") return droppedLabel(feature);
  if (isWatching(feature)) return tx("now.watching");
  const square = squareState(feature, reviewWaiting(project));
  const base =
    square === "stopped"
      ? feature.claim?.state === "free"
        ? tx("now.stale.abandoned")
        : tx("now.stale.lost")
      : PROGRESS_LABEL[feature.progress];
  const paused = feature.paused ? tx("proj.paused_pre") : "";
  const due = feature.deadline ? tx("proj.due", { d: formatDeadline(feature.deadline) }) : "";
  return `${paused}${base}${due}`;
}

interface ActionProps {
  project: ProjectState;
  feature: FeatureState;
  canMutate: boolean;
  onRefresh?: ((outcome: StepOutcome) => void) | undefined;
  compact?: boolean;
  only?: CloseReason;
}

function closeOnEscape(close: () => void, busy: boolean) {
  return (event: KeyboardEvent) => {
    if (event.key !== "Escape" || busy) return;
    event.preventDefault();
    close();
  };
}

export function StepClose({ project, feature, canMutate, onRefresh, compact = false, only }: ActionProps) {
  const client = useClient();
  const [mode, setMode] = useState<CloseReason | null>(null);
  const [note, setNote] = useState("");
  const [target, setTarget] = useState("");
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const request = useRef(stepRequests());
  const done = only !== "superseded" && canClose(feature, "completed");
  const superseded = only !== "completed" && canClose(feature, "superseded");
  if (!mode && !done && !superseded) return null;

  function leave(): void {
    setMode(null);
    setNote("");
    setTarget("");
    setFailure(null);
  }

  async function close(reason: CloseReason): Promise<void> {
    if (pending) return;
    setPending(true);
    setFailure(null);
    const trimmed = note.trim();
    try {
      await client.closeSteps(
        request.current({
          project: project.summary.slug,
          nodes: [feature.node],
          reason,
          ...(reason === "superseded" && target ? { superseded_by: target } : {}),
          ...(trimmed ? { note: trimmed } : {}),
        }),
      );
      leave();
      onRefresh?.(reason);
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : tx("sa.failed"));
    } finally {
      setPending(false);
    }
  }

  if (!mode) {
    return (
      <>
        {done ? (
          <button
            type="button"
            className="link step-act step-done"
            aria-label={tx("sa.mark_done_x", { x: feature.title })}
            disabled={!canMutate}
            onClick={() => setMode("completed")}
          >
            {compact ? tx("sa.done") : tx("sa.mark_done")}
          </button>
        ) : null}
        {superseded ? (
          <button
            type="button"
            className="link step-act step-superseded"
            aria-label={tx("sa.superseded_x", { x: feature.title })}
            disabled={!canMutate}
            onClick={() => setMode("superseded")}
          >
            {tx("sa.superseded")}
          </button>
        ) : null}
      </>
    );
  }

  const others = Object.values(project.features)
    .filter((step) => step.node !== feature.node)
    .sort((a, b) => a.title.localeCompare(b.title));
  return (
    <form
      className="drop-form close-form"
      aria-label={
        mode === "completed"
          ? tx("sa.mark_done_x", { x: feature.title })
          : tx("sa.superseded_x", { x: feature.title })
      }
      onSubmit={(event) => {
        event.preventDefault();
        void close(mode);
      }}
      onKeyDown={closeOnEscape(leave, pending)}
    >
      {mode === "superseded" ? (
        <select
          aria-label={tx("sa.superseded_by")}
          value={target}
          disabled={pending}
          onChange={(event) => setTarget(event.target.value)}
        >
          <option value="">{tx("sa.no_target")}</option>
          {others.map((step) => (
            <option key={step.node} value={step.node}>
              {step.title}
            </option>
          ))}
        </select>
      ) : null}
      <input
        type="text"
        aria-label={tx("plan.drop_note")}
        placeholder={tx("plan.drop_note")}
        value={note}
        maxLength={DROP_NOTE_MAX}
        disabled={pending}
        autoFocus={mode === "completed"}
        onChange={(event) => {
          setNote(event.target.value);
          setFailure(null);
        }}
      />
      <button type="button" className="link" onClick={leave} disabled={pending}>
        {tx("action.cancel")}
      </button>
      <button type="submit" className="btn sm" disabled={pending || !canMutate}>
        {mode === "completed" ? tx("sa.confirm_done") : tx("sa.confirm_superseded")}
      </button>
      {failure ? (
        <span className="error" role="alert">
          {failure}
        </span>
      ) : null}
    </form>
  );
}

export function StepReopen({
  project,
  feature,
  canMutate,
  onRefresh,
  label,
}: Omit<ActionProps, "compact" | "only"> & { label?: string }) {
  const client = useClient();
  const [open, setOpen] = useState(false);
  const [note, setNote] = useState("");
  const [pending, setPending] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const request = useRef(stepRequests());
  if (!canReopen(feature)) return null;

  function leave(): void {
    setOpen(false);
    setNote("");
    setFailure(null);
  }

  async function reopen(): Promise<void> {
    if (pending) return;
    setPending(true);
    setFailure(null);
    const trimmed = note.trim();
    try {
      await client.reopenSteps(
        request.current({
          project: project.summary.slug,
          nodes: [feature.node],
          ...(trimmed ? { note: trimmed } : {}),
        }),
      );
      leave();
      onRefresh?.("reopened");
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : tx("sa.failed"));
    } finally {
      setPending(false);
    }
  }

  if (!open) {
    return (
      <button
        type="button"
        className="link step-act step-reopen"
        aria-label={tx("sa.reopen_x", { x: feature.title })}
        disabled={!canMutate}
        onClick={() => setOpen(true)}
      >
        {label ?? tx("sa.reopen")}
      </button>
    );
  }
  return (
    <form
      className="drop-form reopen-form"
      aria-label={tx("sa.reopen_x", { x: feature.title })}
      onSubmit={(event) => {
        event.preventDefault();
        void reopen();
      }}
      onKeyDown={closeOnEscape(leave, pending)}
    >
      <input
        type="text"
        aria-label={tx("plan.drop_note")}
        placeholder={tx("plan.drop_note")}
        value={note}
        maxLength={DROP_NOTE_MAX}
        disabled={pending}
        autoFocus
        onChange={(event) => {
          setNote(event.target.value);
          setFailure(null);
        }}
      />
      <button type="button" className="link" onClick={leave} disabled={pending}>
        {tx("action.cancel")}
      </button>
      <button type="submit" className="btn sm" disabled={pending || !canMutate}>
        {tx("sa.return_planned")}
      </button>
      {failure ? (
        <span className="error" role="alert">
          {failure}
        </span>
      ) : null}
    </form>
  );
}

export interface StepInspectorProps {
  onOpenPoint?: ((id: string) => void) | undefined;
  project: ProjectState;
  feature: FeatureState;
  anchor: string;
  canMutate: boolean;
  onClose: () => void;
  onSelectNode: (node: string) => void;
  onRefresh?: (() => void) | undefined;
  onOpenNeed?: ((needId: string) => void) | undefined;
  highlight?: string | null | undefined;
  editor?: ReactNode;
}

export function StepInspector(props: StepInspectorProps) {
  const { feature, project, onClose } = props;
  const square = squareState(feature, reviewWaiting(project));
  function onKeyDown(event: KeyboardEvent<HTMLElement>): void {
    if (event.key !== "Escape" || event.defaultPrevented) return;
    const target = event.target as HTMLElement;
    if (target.closest("input, textarea, select, [contenteditable='true']")) return;
    event.preventDefault();
    onClose();
  }

  return (
    <OverlayPortal>
      <aside
        className="sinsp"
        data-graph-detail={feature.node}
        data-step-state={square}
        aria-label={tx("si.title_x", { x: feature.title })}
        onKeyDown={onKeyDown}
      >
        <StepContents key={feature.node} {...props} square={square} />
      </aside>
    </OverlayPortal>
  );
}

function StepContents({
  project,
  feature,
  anchor,
  canMutate,
  onClose,
  onSelectNode,
  onRefresh,
  onOpenPoint,
  onOpenNeed,
  highlight,
  editor,
  square,
}: StepInspectorProps & { square: ReturnType<typeof squareState> }) {
  const [local, setLocal] = useState<string | null>(null);
  const [earlierOpen, setEarlierOpen] = useState(false);
  const openInbox = useOpenInbox();
  const slug = project.summary.slug;
  const marked = local ?? highlight ?? null;
  const session = feature.session ? project.sessions[feature.session] : undefined;

  const stepItems = (project.activity ?? []).filter((item) => item.node === feature.node);
  const onAttempt = attemptItems(project.activity, feature);
  const current = onAttempt.length ? onAttempt : stepItems.slice(0, RECENT_SHOWN);
  const inCurrent = new Set<ActivityItem>(current);
  const earlier = stepItems.filter((item) => !inCurrent.has(item));
  const showEarlier = earlierOpen || earlier.some((item) => activityKey(item) === marked);

  const reports = (project.reports ?? []).filter((report) => report.node === feature.node);
  const mentioned = new Set(stepItems.map((item) => item.delivery).filter(Boolean));
  const unlisted = Object.values(project.deliveries).filter(
    (delivery) => delivery.node === feature.node && !delivery.superseded_by && !mentioned.has(delivery.id),
  );
  const upstream = feature.depends_on.filter((node) => project.features[node]);
  const downstream = feature.unblocks.filter((node) => project.features[node]);
  const timeline = feature.progress === "doing" && feature.eta !== undefined;
  const refresh = () => onRefresh?.();
  const lines = {
    project: slug,
    state: project,
    anchor,
    showStep: false,
    highlight: marked,
    onOpenPoint,
    onOpenNeed,
  };

  return (
    <>
      <header className="sinsp-h">
        <i className={`osw ${square}`} aria-hidden="true" />
        <div className="sinsp-ht">
          <h3 className="gd-title">{feature.title}</h3>
          <div className="sinsp-sub">
            <CopyText className="node" value={feature.node} />
            {feature.milestone ? <span className="sinsp-ms">{feature.milestone}</span> : null}
            {session ? (
              <span className="chip" title={session.host || undefined}>
                <Icon name="bot" />
                {harnessLabel(session.harness)}
                {session.host ? ` · ${formatHostTag(session.host)}` : ""}
              </span>
            ) : null}
          </div>
        </div>
        <button type="button" className="icon-btn sinsp-x" aria-label={tx("si.close")} onClick={onClose}>
          <Icon name="x" />
        </button>
      </header>

      <div className="sinsp-body">
        <section className="sinsp-sec sinsp-now" aria-label={tx("si.status")}>
          {feature.kind === "watch" ? (
            <WatchSummary feature={feature} anchor={anchor} />
          ) : timeline ? (
            <Timeline
              feature={feature}
              anchor={anchor}
              items={project.activity}
              interactive
              onMark={(item) => setLocal(activityKey(item))}
            />
          ) : null}
          {!timeline || feature.owner_close || feature.progress === "dropped" ? (
            <p className={`sinsp-state ${feature.progress === "dropped" ? "gd-dropped" : ""}`}>
              {stepStatusLine(project, feature)}
            </p>
          ) : null}
          <div className="sinsp-acts">
            {editor}
            {openInbox ? (
              <button
                type="button"
                className="link sinsp-mail"
                onClick={() => openInbox({ project: slug, composeNode: feature.node })}
              >
                <Icon name="message-square" size={13} />
                {tx("si.message_agent")}
              </button>
            ) : null}
            <StepReopen project={project} feature={feature} canMutate={canMutate} onRefresh={refresh} />
            <StepClose project={project} feature={feature} canMutate={canMutate} onRefresh={refresh} />
            {canDrop(feature) ? (
              <span className="step-act-danger">
                <StepDrop project={project} feature={feature} canMutate={canMutate} onRefresh={refresh} />
              </span>
            ) : null}
          </div>
        </section>

        <section className="sinsp-sec" aria-label={tx("si.timeline")}>
          <h4>{onAttempt.length ? tx("si.current") : tx("si.recent")}</h4>
          {current.length ? (
            <ActivityDays items={current} {...lines} />
          ) : (
            <div className="muted-note">{tx("si.no_events")}</div>
          )}
          {earlier.length ? (
            <>
              <button
                type="button"
                className="sinsp-fold"
                aria-expanded={showEarlier}
                onClick={() => setEarlierOpen(!showEarlier)}
              >
                <Icon name="chevron-right" />
                {tx("si.earlier", { n: earlier.length })}
              </button>
              {showEarlier ? <ActivityDays items={earlier} {...lines} /> : null}
            </>
          ) : null}
        </section>

        {unlisted.length ? (
          <section className="sinsp-sec" aria-label={tx("si.deliveries")}>
            <h4>{tx("si.deliveries")}</h4>
            <div className="sinsp-dlvs">
              {unlisted.map((delivery) => {
                const need =
                  delivery.review === "pending"
                    ? project.needs_you.find((row) => row.kind === "review" && row.source === delivery.id)
                    : undefined;
                return (
                  <DeliveryPreview
                    key={delivery.id}
                    project={slug}
                    delivery={delivery}
                    review={delivery.review}
                    thumb
                    {...(need && onOpenNeed ? { onOpen: () => onOpenNeed(need.id) } : {})}
                  />
                );
              })}
            </div>
          </section>
        ) : null}

        {upstream.length || downstream.length ? (
          <section className="sinsp-sec sinsp-deps">
            {upstream.length ? (
              <div className="sinsp-dep" role="group" aria-label={tx("si.depends_on")}>
                <span className="sinsp-lbl">{tx("si.depends_on")}</span>
                {upstream.map((node) => (
                  <StepPill key={node} state={project} node={node} onSelectNode={onSelectNode} />
                ))}
              </div>
            ) : null}
            {downstream.length ? (
              <div className="sinsp-dep" role="group" aria-label={tx("si.unblocks")}>
                <span className="sinsp-lbl">{tx("si.unblocks")}</span>
                {downstream.map((node) => (
                  <StepPill key={node} state={project} node={node} onSelectNode={onSelectNode} />
                ))}
              </div>
            ) : null}
          </section>
        ) : null}

        {reports.length ? (
          <section className="sinsp-sec" aria-label={tx("si.reports")}>
            <h4>{tx("si.reports")}</h4>
            {reports.map((report) => (
              <ReportLink key={report.id} project={slug} blob={report.report} label={report.title} />
            ))}
          </section>
        ) : null}
      </div>
    </>
  );
}
