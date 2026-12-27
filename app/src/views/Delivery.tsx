import { formatDurationCompact } from "../state/agentsAnalytics";
import { amount } from "../api/resources";
import { word as w } from "../components/DecisionPoints";
import { crossfade } from "../motion/crossfade";
import { tx } from "../i18n";
import { shortcut } from "../state/shortcut";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useStageEntry } from "../motion/ViewStage";
import { PresenceSurface } from "../motion";
import { errorCode } from "../api/client";
import { formatAgo, newRequestId } from "../api/format";
import { useClient } from "../api/store";
import type {
  BlobRef,
  DeliveryState,
  Demo,
  NeedsYouItem,
  ProjectState,
  ReviewAnchor,
  ReviewComment,
} from "../api/types";
import { featureNodeId, indexGraph, reviewNodeId, reviewUnblockText } from "../graph/traversal";
import { CheckPanel } from "../components/Checks";
import { CommentList } from "../components/Comments";
import { DemoTabs, DemoView, demoTabIds, useScreenshotGallery } from "../components/Demo";
import { DisclosureCaveats, DisclosureProven } from "../components/Disclosure";
import { Icon } from "../components/Icon";
import { NeedSnooze } from "../components/NeedSnooze";
import { ProjectAvatar } from "../components/ProjectAvatar";
import { ReportPanel, isMarkdownBlob } from "../components/Report";
import { SendBack, sendBackLabel } from "../components/SendBack";
import { NewTag, PreviousVersion, SameDemo, SinceSendBack } from "../components/SinceSendBack";
import { MAX_COMMENTS, type DemoComments } from "../state/comments";
import {
  checkProposals,
  demoBlob,
  dependents,
  disclosureCounts,
  isHtmlBlob,
  provenanceIcon,
  provenanceLabel,
  proposalKey,
  reasonProblem,
  reviewLabel,
  ruleIdFrom,
} from "../state/delivery";
import { useProjectGraphs } from "../state/graph";
import { compareDemos, compareDisclosure, demoLabel, redeliveryOf } from "../state/redelivery";
import { ruleRevision } from "../state/hash";

interface DeliveryProps {
  project: ProjectState;
  delivery: DeliveryState;
  need: NeedsYouItem;
  anchor: string;
  canMutate: boolean;
  sendBackOpen: boolean;
  onSendBackOpen: (open: boolean) => void;
  onResolved: (message: string) => void;
  onRefresh: () => void;
  primaryRef?: { current: (() => void) | null };
}

interface DeliveryError {
  message: string;
  hint?: string;
}

function titleParts(key: "dl.title" | "dl.title_review"): { before: string; lead: string; trail: string; after: string } {
  const mark = "\u0001";
  const [head = "", tail = ""] = tx(key, { x: mark }).split(mark);
  const before = head.trimEnd();
  const after = tail.trimStart();
  return { before, lead: head.slice(before.length), trail: tail.slice(0, tail.length - after.length), after };
}

function tabLabel(demo: Demo): string {
  if (demo.kind !== "cli_transcript") return demoLabel(demo);
  const blob = demoBlob(demo);
  if (isHtmlBlob(blob)) return tx("demo.html.label");
  if (isMarkdownBlob(blob)) return tx("demo.md.label");
  return demoLabel(demo);
}

export function Delivery({
  project,
  delivery,
  need,
  anchor,
  canMutate,
  sendBackOpen,
  onSendBackOpen,
  onResolved,
  onRefresh,
  primaryRef,
}: DeliveryProps) {
  const client = useClient();
  const [pending, setPending] = useState<"accept" | "send_back" | null>(null);
  const [error, setError] = useState<DeliveryError | null>(null);
  const [report, setReport] = useState<{ blob: BlobRef; title: string } | null>(null);
  const [previous, setPrevious] = useState<{ open: number | null } | null>(null);
  const [comments, setComments] = useState<ReviewComment[]>([]);
  const acceptRequest = useRef<string | null>(null);
  const [reviewed, setReviewed] = useState<string | null>(null);
  const live = canMutate && reviewed !== delivery.revision;
  const sendBackRequest = useRef<string | null>(null);

  const slug = project.summary.slug;
  const feature = project.features[delivery.node];
  const slice = feature?.slice ?? delivery.node;
  const receipt = delivery.receipt ? project.receipts[delivery.receipt] : undefined;
  const cardReport = receipt
    ? project.decisions[receipt.ask]?.card.report
    : undefined;
  const proposals = checkProposals(delivery);
  const disclosed = disclosureCounts(delivery.disclosure);
  const caveats = [
    disclosed.unproven ? tx("dl.caveat.unproven", { n: disclosed.unproven }) : "",
    disclosed.faked ? tx("dl.caveat.faked", { n: disclosed.faked }) : "",
  ].filter(Boolean);
  const guarded = caveats.length > 0;
  const caveatsRef = useRef<HTMLElement | null>(null);
  const [flash, setFlash] = useState(false);
  const showCaveats = () => {
    caveatsRef.current?.scrollIntoView?.({ block: "center", behavior: "smooth" });
    setFlash(true);
  };
  useEffect(() => {
    if (!flash) return;
    const timer = window.setTimeout(() => setFlash(false), 1400);
    return () => window.clearTimeout(timer);
  }, [flash]);
  const redelivery = redeliveryOf(project, delivery);
  const demoDelta = redelivery ? compareDemos(delivery.demos, redelivery.previous.demos) : null;
  const disclosureDelta = redelivery
    ? compareDisclosure(delivery.disclosure, redelivery.previous.disclosure)
    : undefined;
  const firstChanged = (): number => {
    const at = demoDelta ? demoDelta.marks.findIndex((mark) => mark !== "same") : 0;
    return at > 0 ? at : 0;
  };
  const [shown, setShown] = useState(firstChanged);
  const active = shown < delivery.demos.length ? shown : 0;
  const tabbed = delivery.demos.length > 1;
  const activePanel = useRef<HTMLDivElement>(null);
  useStageEntry(activePanel, String(active), "tab");
  const tabBase = `dl-${delivery.id}`;
  const graphs = useProjectGraphs(client, [slug], anchor);
  const graph = graphs[slug];
  const graphIndex = useMemo(() => (graph ? indexGraph(graph) : null), [graph]);
  const reachable = graphIndex
    ? reviewUnblockText(
        graphIndex,
        project,
        reviewNodeId(delivery.id),
        featureNodeId(delivery.node),
      )
    : null;
  const unblocks =
    reachable?.labels ??
    (need.unblocks.length ? need.unblocks : dependents(project, delivery.node)).map(
      (node) => project.features[node]?.title ?? node,
    );

  const addComment = useCallback((anchor: ReviewAnchor, text: string): void => {
    setComments((list) => (list.length >= MAX_COMMENTS ? list : [...list, { anchor, text }]));
  }, []);

  const removeComment = useCallback((index: number): void => {
    sendBackRequest.current = null;
    setComments((list) => list.filter((_, at) => at !== index));
  }, []);

  const editComment = useCallback((index: number, text: string): void => {
    sendBackRequest.current = null;
    setComments((list) => list.map((comment, at) => (at === index ? { ...comment, text } : comment)));
  }, []);

  const shots = useScreenshotGallery(slug, delivery.demos, demoComments);
  const closeShots = shots.close;

  useEffect(() => {
    setComments([]);
    setPrevious(null);
    setShown(firstChanged());
    closeShots();
  }, [delivery.id]);

  function demoComments(index: number): DemoComments {
    return {
      demo: index,
      enabled: live && pending === null && comments.length < MAX_COMMENTS,
      editable: live && pending === null,
      pins: comments
        .map((comment, at) => ({ n: at + 1, comment }))
        .filter(({ comment }) => comment.anchor.demo === index),
      onAdd: addComment,
      onRemove: removeComment,
      onEdit: editComment,
    };
  }

  function failure(cause: unknown, hint: string): DeliveryError {
    return {
      message: cause instanceof Error ? cause.message : tx("tray.failed"),
      hint: errorCode(cause) === "E_STALE_ANSWER" ? tx("dl.changed") : hint,
    };
  }

  const commented = comments.length > 0;
  const accept = useCallback((): void => {
    if (!live || pending || commented) return;
    void (async () => {
      setPending("accept");
      setError(null);
      const requestId = acceptRequest.current ?? newRequestId();
      acceptRequest.current = requestId;
      try {
        await client.reviewDelivery({
          request_id: requestId,
          delivery_id: delivery.id,
          expected_delivery_revision: delivery.revision,
          verdict: "accept",
        });
        acceptRequest.current = null;
        setReviewed(delivery.revision);
        setPending(null);
        onResolved(tx("dl.accepted_x", { x: delivery.name }));
        onRefresh();
      } catch (cause) {
        setPending(null);
        setError(failure(cause, tx("dl.accept_failed")));
        onRefresh();
      }
    })();
  }, [live, client, commented, delivery.id, delivery.name, delivery.revision, onRefresh, onResolved, pending]);

  useEffect(() => {
    if (!primaryRef) return;
    primaryRef.current = commented ? () => onSendBackOpen(true) : accept;
    return () => {
      primaryRef.current = null;
    };
  }, [accept, commented, onSendBackOpen, primaryRef]);

  function sendBack(note: string, saveRule: boolean): void {
    if (!live || pending) return;
    const sent = comments;
    const problem = sent.length && !note.trim() && !saveRule ? null : reasonProblem(note);
    if (problem) {
      setError({ message: problem });
      return;
    }
    void (async () => {
      setPending("send_back");
      setError(null);
      const requestId = sendBackRequest.current ?? newRequestId();
      sendBackRequest.current = requestId;
      try {
        await client.reviewDelivery({
          request_id: requestId,
          delivery_id: delivery.id,
          expected_delivery_revision: delivery.revision,
          verdict: "send_back",
          ...(note ? { reason: note } : {}),
          ...(sent.length ? { comments: sent } : {}),
        });
        sendBackRequest.current = null;
        setReviewed(delivery.revision);
        setComments([]);
        let ruleSaved = false;
        let ruleProblem: string | null = null;
        if (saveRule) {
          const ruleId = ruleIdFrom(note, delivery.id.slice(-8).toLowerCase());
          try {
            const expected = await ruleRevision(project.rules, slug, ruleId);
            await client.setRule({
              request_id: newRequestId(),
              project: slug,
              expected_revision: expected,
              rule: { rule_id: ruleId, text: note, enabled: true },
            });
            ruleSaved = true;
          } catch (cause) {
            ruleProblem = cause instanceof Error ? cause.message : tx("dl.rule_failed");
          }
        }
        setPending(null);
        onSendBackOpen(false);
        onResolved(
          ruleSaved
            ? tx("dl.sent_back_rule", { x: slug })
            : tx("dl.sent_back", { x: slug }),
        );
        if (ruleProblem) {
          setError({
            message: ruleProblem,
            hint: tx("dl.rule_only"),
          });
        }
        onRefresh();
      } catch (cause) {
        setPending(null);
        setError(failure(cause, tx("dl.send_failed")));
        onRefresh();
      }
    })();
  }

  const title = titleParts(delivery.receipt ? "dl.title" : "dl.title_review");
  const usage = project.stats?.delivery_usage?.[delivery.id];
  const canEdit = live && pending === null;

  return (
    <div className="view dl-view">
      <div className="dl-desk">
        <div className="dl-main">
          <header className="dl-head">
            <div className="crumb dl-crumb">
              <ProjectAvatar glyph={project.summary.glyph} size="sm" project={project.summary} />
              <span className="dl-crumb-t">{slug}</span>
              <span className="sep">›</span>
              <Icon name="flag" className="c3" />
              <span className="dl-crumb-t">{slice}</span>
              <span className="dl-crumb-end">
                <span className="dl-status">
                  <Icon name="package" />
                  <b>{reviewLabel(delivery.review)}</b>
                  {need.since ? ` · ${formatAgo(need.since, anchor)}` : ""}
                </span>
                <NeedSnooze id={need.id} />
              </span>
            </div>
            <h1 className="h dl-h">
              {title.before ? <span className="dl-tail">{title.before}</span> : null}
              {title.lead}
              <span className="dl-name">{delivery.name}</span>
              {title.trail}
              {title.after ? <span className="dl-tail">{title.after}</span> : null}
            </h1>
            {usage && <details className="res-delivery">
              <summary>{w("Attempt elapsed and reported use","本次执行耗时和已报告用量","本次執行耗時和已報告用量")}</summary>
              <p>{w("First delivery","首次交付")} · {formatDurationCompact(usage.first_ms)}
                {usage.accepted_ms != null && <> · {w("Accepted","验收","驗收")} · {formatDurationCompact(usage.accepted_ms)}</>}
              </p>
              {Object.entries(usage.actual).map(([key,value])=>{
                const r=project.resources?.[key];
                return r && <p key={key}>{r.label} · {key} · {amount(value,usage.units?.[key] ?? r.unit)}</p>;
              })}
              <small>{w("Includes waits. Only explicitly attributed use is shown. Coverage may be partial.","含等待。只显示明确归因的用量，覆盖可能不完整。","含等待。只顯示明確歸因的用量，涵蓋範圍可能不完整。")}</small>
            </details>}
            {unblocks.length ? (
              <div className="unblocks">
                <Icon name="git-branch" />
                <span>{tx("dl.unblocks", { list: unblocks.join(", ") })}</span>
              </div>
            ) : null}
          </header>

          {redelivery ? (
            <SinceSendBack
              delivery={delivery}
              redelivery={redelivery}
              anchor={anchor}
              onOpenPrevious={(comment) => setPrevious({ open: comment ?? null })}
            />
          ) : null}

          {delivery.demos.length || demoDelta?.dropped ? (
            <div className="dl-canvas" data-tabs={tabbed ? "" : undefined}>
              {tabbed ? (
                <DemoTabs
                  base={tabBase}
                  demos={delivery.demos}
                  active={active}
                  onSelect={(index) => index !== active && crossfade("demo", () => setShown(index))}
                  label={tabLabel}
                  tag={(index) => (demoDelta?.marks[index] === "new" ? <NewTag /> : null)}
                />
              ) : null}
              {delivery.demos.map((demo, index) => {
                const view = (
                  <DemoView
                    project={slug}
                    demo={demo}
                    comments={demoComments(index)}
                    onOpenScreenshot={shots.open(index)}
                    fill
                  />
                );
                const mark = demoDelta?.marks[index];
                const ids = demoTabIds(tabBase, index);
                return (
                  <div
                    key={`${delivery.id}-demo-${index}`}
                    className="dl-panel"
                    ref={index === active ? activePanel : undefined}
                    data-active={index === active ? "" : undefined}
                    {...(tabbed ? { role: "tabpanel", id: ids.panel, "aria-labelledby": ids.tab } : {})}
                  >
                    {mark === "same" ? (
                      <SameDemo demo={demo}>{view}</SameDemo>
                    ) : mark === "new" ? (
                      <div className="rd-demo-new">
                        <NewTag />
                        {view}
                      </div>
                    ) : (
                      view
                    )}
                  </div>
                );
              })}
              {demoDelta?.dropped ? (
                <p className="muted-note">
                  {demoDelta.dropped === 1
                    ? tx("rd.dropped.one")
                    : tx("rd.dropped.other", { n: demoDelta.dropped })}
                </p>
              ) : null}
            </div>
          ) : null}
        </div>

        <aside className="dl-rail" aria-label={tx("dl.rail")}>
          <div className="dl-rail-body">
            {receipt || delivery.criteria.length || cardReport ? (
              <section className="rc">
                <div className="rc-h">
                  <span>{receipt ? tx("dl.asked_h") : tx("dl.criteria_label")}</span>
                  {delivery.criteria.length ? (
                    <span className="rc-n">
                      {delivery.criteria.length === 1
                        ? tx("dl.criterion.one")
                        : tx("dl.criterion.other", { n: delivery.criteria.length })}
                    </span>
                  ) : null}
                </div>
                <div className="rc-card">
                  {receipt ? <div className="rc-chose">{receipt.chose.label}</div> : null}
                  {delivery.criteria.length ? (
                    <div className="crit" role="list" aria-label={tx("dl.criteria_label")}>
                      {delivery.criteria.map((entry) => {
                        const icon = provenanceIcon(entry.provenance);
                        const checks = proposals.filter((proposal) => proposal.criterion === entry.criterion.id);
                        return (
                          <div className="crit-item" role="listitem" key={entry.criterion.id}>
                            <div className="crit-row">
                              <span className={icon === "eye" ? "crit-ic" : "crit-ic c2"}>
                                <Icon name={icon} />
                              </span>
                              <span className="crit-text">
                                <span className={entry.provenance === "not_proven_yet" ? "muted" : undefined}>
                                  {entry.criterion.text}
                                </span>
                                <span className="crit-meta">
                                  {provenanceLabel(entry.provenance)}
                                  {entry.agent_result === "passed"
                                    ? tx("dl.agent_passed")
                                    : entry.agent_result === "failed"
                                      ? tx("dl.agent_failed")
                                      : tx("dl.agent_unproven")}
                                  {entry.seen_result ? tx("dl.app_observed", { r: entry.seen_result }) : ""}
                                </span>
                                {entry.conflict ? (
                                  <span className="crit-conflict">
                                    <Icon name="alert-triangle" className="c2" />
                                    {tx("dl.conflict")}
                                  </span>
                                ) : null}
                              </span>
                            </div>
                            {checks.map((proposal) => (
                              <CheckPanel
                                key={`${delivery.id}:${proposalKey(proposal)}`}
                                project={slug}
                                delivery={delivery}
                                criterion={entry}
                                proposal={proposal}
                                canMutate={canMutate}
                                onRefresh={onRefresh}
                              />
                            ))}
                          </div>
                        );
                      })}
                    </div>
                  ) : null}
                  {cardReport ? (
                    <div className="rc-foot">
                      <button
                        type="button"
                        className="btn sm"
                        onClick={() => setReport({ blob: cardReport, title: tx("dl.report_title", { x: delivery.name }) })}
                      >
                        <Icon name="file-text" />
                        {tx("dl.read_report")}
                      </button>
                    </div>
                  ) : null}
                </div>
              </section>
            ) : null}

            <DisclosureCaveats
              disclosure={delivery.disclosure}
              delta={disclosureDelta}
              innerRef={caveatsRef}
              flash={flash}
            />
            <DisclosureProven disclosure={delivery.disclosure} delta={disclosureDelta} collapsible />
          </div>

          <div className={sendBackOpen ? "dl-rail-foot sending" : "dl-rail-foot"}>
            {sendBackOpen ? (
              <SendBack
                project={slug}
                pending={pending === "send_back"}
                error={error}
                comments={comments}
                demos={delivery.demos}
                onRemoveComment={removeComment}
                onSubmit={sendBack}
                onCancel={() => onSendBackOpen(false)}
              />
            ) : (
              <>
                {commented ? (
                  <section className="dl-mine">
                    <div className="rc-h">
                      <span>{tx("cm.mine")}</span>
                      <span className="rc-n">{comments.length}</span>
                    </div>
                    <CommentList
                      comments={comments}
                      demos={delivery.demos}
                      disabled={!canEdit}
                      onRemove={removeComment}
                    />
                  </section>
                ) : null}
                {error ? (
                  <div className="alert" role="alert">
                    <Icon name="alert-triangle" />
                    <span className="body">
                      <span>{error.message}</span>
                      {error.hint ? <span className="hint">{error.hint}</span> : null}
                    </span>
                  </div>
                ) : null}
                {guarded ? (
                  <button
                    type="button"
                    className="dl-caveat"
                    data-testid="accept-caveat"
                    title={tx("dl.caveat.title")}
                    onClick={showCaveats}
                  >
                    <Icon name="alert-triangle" />
                    {caveats.join(" · ")}
                  </button>
                ) : null}
                <div className={commented ? "dl-verdict stack" : "dl-verdict"}>
                  {commented ? (
                    <>
                      <span className="btn-wrap" title={tx("cm.accept_blocked")}>
                        <button
                          type="button"
                          className="btn"
                          data-accept
                          disabled
                          aria-label={tx("dl.accept_x", { x: delivery.name })}
                          aria-describedby={`accept-blocked-${delivery.id}`}
                        >
                          <Icon name="check" />
                          {tx("dl.accept")}
                        </button>
                        <span id={`accept-blocked-${delivery.id}`} className="sr-only">
                          {tx("cm.accept_blocked")}
                        </span>
                      </span>
                      <button
                        type="button"
                        className="btn primary"
                        onClick={() => onSendBackOpen(true)}
                        disabled={!canEdit}
                      >
                        <Icon name="refresh-cw" />
                        {sendBackLabel(comments.length)}
                        <kbd>{shortcut("mod+enter")}</kbd>
                      </button>
                    </>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="btn"
                        onClick={() => onSendBackOpen(true)}
                        disabled={!canEdit}
                      >
                        {tx("dl.send_back_open")}
                      </button>
                      <button
                        type="button"
                        className={guarded ? "btn" : "btn primary"}
                        data-accept
                        aria-label={tx("dl.accept_x", { x: delivery.name })}
                        aria-describedby={guarded ? `accept-caveat-${delivery.id}` : undefined}
                        aria-busy={pending === "accept" || undefined}
                        onClick={accept}
                        disabled={!canEdit}
                      >
                        <Icon name="check" />
                        <span className="dl-accept-label" data-busy-label={tx("dl.accepting")}>
                          <span>{pending === "accept" ? tx("dl.accepting") : tx("dl.accept")}</span>
                        </span>
                        <kbd>{shortcut("mod+enter")}</kbd>
                      </button>
                    </>
                  )}
                </div>
              </>
            )}
            {guarded ? (
              <span id={`accept-caveat-${delivery.id}`} className="sr-only">
                {`${caveats.join(" · ")}. ${tx("dl.caveat.title")}`}
              </span>
            ) : null}
            {!canMutate ? <p className="muted-note dl-hint">{tx("dl.disabled")}</p> : null}
          </div>
        </aside>
      </div>

      <PresenceSurface open={Boolean(previous && redelivery)} preset="modal" panelSelector=".rd-prev" portal>
        {previous && redelivery ? (
          <PreviousVersion
            project={slug}
            previous={redelivery.previous}
            note={redelivery.note}
            open={previous.open}
            onClose={() => setPrevious(null)}
          />
        ) : null}
      </PresenceSurface>

      <PresenceSurface open={report !== null} preset="panel" panelSelector=".report" portal>
        {report ? (
          <ReportPanel
            project={slug}
            blob={report.blob}
            title={report.title}
            onClose={() => setReport(null)}
          />
        ) : null}
      </PresenceSurface>
      {shots.viewer}
    </div>
  );
}
