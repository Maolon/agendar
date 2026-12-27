import { MailFile } from "./MailFile";
import { Skeleton } from "./Skeleton";
import { useState } from "react";
import { PresenceSurface } from "../motion";
import type {
  AnnotationState,
  BlobRef,
  MailArtifact,
  MailThreadState,
  ProjectState,
  PulseEvidence,
  Snapshot,
} from "../api/types";
import { useBlob } from "../hooks/useBlob";
import { tx } from "../i18n";
import { useOpenDeepLink } from "../state/deepLinks";
import { parseDiffFiles, splitPath, type DiffHunk, type DiffLine } from "../state/diff";
import { HandoffCard } from "./Handoffs";
import { Icon } from "./Icon";
import { ThreadRefCard } from "./ThreadLinks";
import { StatusBadge } from "./AnnotationRail";
import { MediaViewer } from "./MediaViewer";
import { PulseEvidenceList } from "./PulseEvidenceView";
import { ReportPanel } from "./Report";
import { ReportKindLabel } from "./Reports";
import { VideoPlayer } from "./VideoPlayer";

type ReportArtifact = Extract<MailArtifact, { kind: "report" }>;
type VideoArtifact = Extract<MailArtifact, { kind: "video" }>;
type DiffArtifact = Extract<MailArtifact, { kind: "diff" }>;
type DecisionArtifact = Extract<MailArtifact, { kind: "decision" }>;
type AnnotationsArtifact = Extract<MailArtifact, { kind: "annotations" }>;
type RepliesArtifact = Extract<MailArtifact, { kind: "annotation_replies" }>;
type ThreadRefArtifact = Extract<MailArtifact, { kind: "thread_ref" }>;
type HandoffArtifact = Extract<MailArtifact, { kind: "handoff" }>;
type Card =
  | { kind: "file"; artifact: Extract<MailArtifact, { kind: "file" }>; key: string }
  | { kind: "report"; artifact: ReportArtifact; key: string }
  | { kind: "video"; artifact: VideoArtifact; key: string }
  | { kind: "diff"; artifact: DiffArtifact; key: string }
  | { kind: "decision"; artifact: DecisionArtifact; key: string }
  | { kind: "annotations"; artifact: AnnotationsArtifact; key: string }
  | { kind: "annotation_replies"; artifact: RepliesArtifact; key: string }
  | { kind: "thread_ref"; artifact: ThreadRefArtifact; key: string }
  | { kind: "handoff"; artifact: HandoffArtifact; key: string };

interface OpenReport {
  blob: BlobRef;
  title: string;
  reportId?: string | undefined;
  assets?: ReportArtifact["assets"] | undefined;
  rail?: boolean;
}

const MARK: Record<DiffLine["kind"], string> = { add: "+", del: "-", ctx: " ", note: "" };

const FOLD_OVER = 48;
const HEAD_LINES = 24;
const TAIL_LINES = 12;

interface MailArtifactsProps {
  project: ProjectState;
  snapshot?: Snapshot | undefined;
  artifacts?: MailArtifact[] | undefined;
  threadId?: string | undefined;
  onOpenEvidenceImage?: ((ordinal: number) => void) | undefined;
  thread?: MailThreadState | undefined;
  messageId?: string | undefined;
  canMutate?: boolean;
  onRefresh?: (() => Promise<void> | void) | undefined;
}

const NO_REFRESH = () => undefined;

export function MailArtifacts({
  project: projectState,
  snapshot,
  artifacts,
  threadId,
  onOpenEvidenceImage,
  thread,
  messageId,
  canMutate = false,
  onRefresh = NO_REFRESH,
}: MailArtifactsProps) {
  const [openReport, setOpenReport] = useState<OpenReport | null>(null);
  const [openVideo, setOpenVideo] = useState<VideoArtifact | null>(null);
  if (!artifacts?.length) return null;
  const project = projectState.summary.slug;
  const reportFor = (doc: BlobRef, id?: string) =>
    (projectState.reports ?? []).find((report) => report.id === id || report.report.sha256 === doc.sha256);

  const cards: Card[] = [];
  const evidence: PulseEvidence[] = [];

  artifacts.forEach((artifact, index) => {
    if (artifact.kind === "file") {
      cards.push({ kind: "file", artifact, key: `file:${artifact.blob.sha256}:${index}` });
    } else if (artifact.kind === "report") {
      cards.push({ kind: "report", artifact, key: `r:${artifact.report_id ?? artifact.blob.sha256}:${index}` });
    } else if (artifact.kind === "video") {
      cards.push({ kind: "video", artifact, key: `v:${artifact.blob.sha256}:${index}` });
    } else if (artifact.kind === "diff") {
      cards.push({ kind: "diff", artifact, key: `d:${artifact.blob.sha256}:${index}` });
    } else if (artifact.kind === "decision") {
      cards.push({ kind: "decision", artifact, key: `a:${artifact.ask_id}:${index}` });
    } else if (artifact.kind === "annotations") {
      cards.push({ kind: "annotations", artifact, key: `n:${artifact.doc.sha256}:${index}` });
    } else if (artifact.kind === "annotation_replies") {
      cards.push({ kind: "annotation_replies", artifact, key: `nr:${artifact.to}:${index}` });
    } else if (artifact.kind === "thread_ref") {
      cards.push({ kind: "thread_ref", artifact, key: `t:${artifact.project}/${artifact.thread_id}:${index}` });
    } else if (artifact.kind === "handoff") {
      cards.push({ kind: "handoff", artifact, key: `h:${artifact.to_project}/${artifact.to_thread}:${index}` });
    } else {
      evidence.push(artifact.item);
    }
  });

  return (
    <div className="ma-list" aria-label={tx("mb.artifacts")}>
      {cards.map((entry) => {
        switch (entry.kind) {
          case "file":
            return <MailFile key={entry.key} project={project} messageId={messageId} blob={entry.artifact.blob} name={entry.artifact.name} />;
          case "report":
            return (
              <MailFile key={entry.key} project={project} messageId={messageId} blob={entry.artifact.blob}>
              <ReportArtifactCard
                artifact={entry.artifact}
                onOpen={() =>
                  setOpenReport({
                    blob: entry.artifact.blob,
                    title: entry.artifact.title,
                    reportId: entry.artifact.report_id,
                    assets: entry.artifact.assets ?? reportFor(entry.artifact.blob, entry.artifact.report_id)?.assets,
                  })
                }
              />
              </MailFile>
            );
          case "video":
            return (
              <MailFile key={entry.key} project={project} messageId={messageId} blob={entry.artifact.blob}>
              <div className="ma-video">
                <VideoPlayer
                  project={project}
                  blob={entry.artifact.blob}
                  poster={entry.artifact.poster}
                  caption={entry.artifact.caption}
                  durationMs={entry.artifact.duration_ms}
                  onExpand={() => setOpenVideo(entry.artifact)}
                />
              </div>
              </MailFile>
            );
          case "annotations": {
            const { doc, report_id: reportId, items } = entry.artifact;
            const title = reportFor(doc, reportId)?.title ?? tx("rep.attached");
            return (
              <AnnotationsChip
                key={entry.key}
                count={items.length}
                sha256={doc.sha256}
                onOpen={() => setOpenReport({ blob: doc, title, reportId, rail: true })}
              />
            );
          }
          case "annotation_replies":
            return <ReplyPills key={entry.key} artifact={entry.artifact} />;
          case "diff":
            return <MailFile key={entry.key} project={project} messageId={messageId} blob={entry.artifact.blob}>
              <DiffArtifactCard project={project} artifact={entry.artifact} />
            </MailFile>;
          case "decision":
            return (
              <DecisionArtifactCard key={entry.key} project={projectState} snapshot={snapshot} artifact={entry.artifact} />
            );
          case "thread_ref":
            return <ThreadRefCard key={entry.key} artifact={entry.artifact} snapshot={snapshot} />;
          case "handoff":
            return (
              <HandoffCard
                key={entry.key}
                project={project}
                snapshot={snapshot}
                thread={thread}
                messageId={messageId}
                artifact={entry.artifact}
                canMutate={canMutate}
                onRefresh={onRefresh}
              />
            );
        }
      })}
      {evidence.length ? (
        <div className="ma-ev">
          <PulseEvidenceList project={project} messageId={messageId} evidence={evidence} onOpenImage={onOpenEvidenceImage} />
        </div>
      ) : null}
      <PresenceSurface open={openReport !== null} preset="panel" panelSelector=".report" portal>
        {openReport ? (
          <ReportPanel
            project={project}
            blob={openReport.blob}
            title={openReport.title}
            assets={openReport.assets}
            onClose={() => setOpenReport(null)}
            annotate={threadId ? { threadId, reportId: openReport.reportId } : undefined}
            openRail={openReport.rail}
          />
        ) : null}
      </PresenceSurface>
      <PresenceSurface open={openVideo !== null} preset="modal" panelSelector=".mv-video-stage" portal>
        {openVideo ? (
          <MediaViewer
            project={project}
            items={[
              {
                kind: "video",
                blob: openVideo.blob,
                poster: openVideo.poster,
                title: openVideo.caption ?? "Video",
                durationMs: openVideo.duration_ms,
              },
            ]}
            start={0}
            onClose={() => setOpenVideo(null)}
          />
        ) : null}
      </PresenceSurface>
    </div>
  );
}

function ReportArtifactCard({ artifact, onOpen }: { artifact: ReportArtifact; onOpen: () => void }) {
  return (
    <button
      type="button"
      className="ma-card ma-report"
      aria-label={tx("mb.open_report", { title: artifact.title })}
      onClick={onOpen}
    >
      <span className="ma-ico" aria-hidden="true">
        <Icon name="file-text" size={14} />
      </span>
      <span className="ma-body">
        <span className="ma-top">
          <span className="ma-title">{artifact.title}</span>
          {artifact.report_kind || artifact.domain ? (
            <ReportKindLabel kind={artifact.report_kind} domain={artifact.domain} />
          ) : null}
        </span>
        {artifact.summary ? <span className="ma-sum">{artifact.summary}</span> : null}
      </span>
      <span className="ma-chev" aria-hidden="true">
        <Icon name="chevron-right" size={14} />
      </span>
    </button>
  );
}

function AnnotationsChip({ count, sha256, onOpen }: { count: number; sha256: string; onOpen: () => void }) {
  return (
    <button type="button" className="ma-card ma-annot" aria-label={tx("an.ma.open")} title={tx("an.ma.open")} onClick={onOpen}>
      <Icon name="message-square" size={13} />
      <span className="ma-annot-n">{count === 1 ? tx("an.ma.count_one") : tx("an.ma.count", { n: count })}</span>
      <code className="ma-annot-ref">{sha256.slice(0, 12)}</code>
      <Icon name="chevron-right" size={13} />
    </button>
  );
}

function ReplyPills({ artifact }: { artifact: RepliesArtifact }) {
  return (
    <ul className="ma-replies" aria-label={tx("an.ma.replies")}>
      {artifact.items.map((item) => (
        <li key={item.n} className="ma-reply" data-state={item.state satisfies AnnotationState} title={item.text || undefined}>
          <span className="ma-reply-n">{`#${item.n}`}</span>
          <StatusBadge status={item.state} />
          {item.text ? <span className="ma-reply-t">{item.text}</span> : null}
        </li>
      ))}
    </ul>
  );
}

type DecisionTone = "open" | "answered" | "withdrawn" | "missing";

export function decisionStatus(
  project: ProjectState,
  snapshot: Snapshot | undefined,
  askId: string,
): { tone: DecisionTone; question?: string; chose?: string } {
  const decision = project.decisions[askId];
  const needs = snapshot?.needs ?? project.needs_you;
  const waiting = needs.some(
    (need) =>
      need.project === project.summary.slug &&
      (need.source === askId || project.receipts[need.source]?.ask === askId),
  );
  if (waiting) return { tone: "open", ...(decision ? { question: decision.card.question } : {}) };
  if (!decision) return { tone: "missing" };
  const question = decision.card.question;
  if (decision.lifecycle === "withdrawn" || decision.withdrawn_by) return { tone: "withdrawn", question };
  const receipt = decision.effective_receipt ? project.receipts[decision.effective_receipt] : undefined;
  if (receipt || decision.lifecycle !== "open") {
    return { tone: "answered", question, ...(receipt ? { chose: receipt.chose.label } : {}) };
  }
  return { tone: "open", question };
}

const DECISION_BADGE: Record<DecisionTone, "mb.dec.open" | "mb.dec.answered" | "mb.dec.withdrawn" | "mb.dec.missing"> = {
  open: "mb.dec.open",
  answered: "mb.dec.answered",
  withdrawn: "mb.dec.withdrawn",
  missing: "mb.dec.missing",
};

function DecisionArtifactCard({
  project,
  snapshot,
  artifact,
}: {
  project: ProjectState;
  snapshot?: Snapshot | undefined;
  artifact: DecisionArtifact;
}) {
  const openLink = useOpenDeepLink();
  const status = decisionStatus(project, snapshot, artifact.ask_id);
  const question = status.question ?? artifact.question;
  const open = status.tone === "open";
  const content = (
    <>
      <span className="ma-ico" aria-hidden="true">
        <Icon name={open ? "help-circle" : status.tone === "answered" ? "badge-check" : "circle-dashed"} size={14} />
      </span>
      <span className="ma-body">
        <span className="ma-top">
          <span className="ma-badge">
            {status.tone === "answered" ? <Icon name="check" size={11} /> : null}
            {tx(DECISION_BADGE[status.tone])}
          </span>
          <span className="ma-kind">{tx("mb.dec.label")}</span>
        </span>
        <span className="ma-q">{question}</span>
        {status.chose ? <span className="ma-sum">{tx("mb.dec.chose", { option: status.chose })}</span> : null}
      </span>
      <span className="ma-go" aria-hidden="true">
        {open ? <span className="ma-go-t">{tx("mb.dec.review")}</span> : null}
        <Icon name={open ? "arrow-right" : "chevron-right"} size={13} />
      </span>
    </>
  );
  if (!openLink) {
    return (
      <div className="ma-card ma-decision" data-state={status.tone}>
        {content}
      </div>
    );
  }
  return (
    <button
      type="button"
      className="ma-card ma-decision"
      data-state={status.tone}
      aria-label={tx(open ? "mb.dec.review_aria" : "mb.open_decision", { question })}
      onClick={() => openLink({ kind: "decision", project: project.summary.slug, id: artifact.ask_id })}
    >
      {content}
    </button>
  );
}

function DiffArtifactCard({ project, artifact }: { project: string; artifact: DiffArtifact }) {
  const [open, setOpen] = useState(false);
  const filesLabel =
    artifact.files !== undefined && artifact.files > 0
      ? artifact.files === 1
        ? tx("mb.diff_file_one")
        : tx("mb.diff_files", { n: artifact.files })
      : null;

  return (
    <div className="ma-card ma-diff" data-open={open ? "true" : undefined}>
      <button
        type="button"
        className="ma-diff-h"
        aria-expanded={open}
        aria-label={tx("mb.diff_toggle", { title: artifact.title })}
        onClick={() => setOpen((was) => !was)}
      >
        <span className="ma-ico" aria-hidden="true">
          <Icon name="git-branch" size={14} />
        </span>
        <span className="ma-title">{artifact.title}</span>
        <span className="ma-stats">
          {filesLabel ? <span className="ma-stat-files">{filesLabel}</span> : null}
          {artifact.added !== undefined ? <span className="ma-stat-add">{`+${artifact.added}`}</span> : null}
          {artifact.removed !== undefined ? <span className="ma-stat-del">{`-${artifact.removed}`}</span> : null}
        </span>
        <span className="ma-chev" aria-hidden="true">
          <Icon name="chevron-right" size={14} />
        </span>
      </button>
      {open ? <DiffArtifactBody project={project} blob={artifact.blob} /> : null}
    </div>
  );
}

function DiffArtifactBody({ project, blob }: { project: string; blob: BlobRef }) {
  const view = useBlob(project, blob);
  if (view.phase === "loading") {
    return <Skeleton shape="list" label={tx("demo.diff.reading")} />;
  }
  if (view.phase === "error" || view.text === undefined) {
    return (
      <p className="ma-diff-note" role="note">
        {view.message ?? tx("demo.diff.failed")}
      </p>
    );
  }
  const sections = parseDiffFiles(view.text);
  if (!sections.length) {
    return <pre className="ma-diff-raw">{view.text}</pre>;
  }
  return (
    <div className="ma-diff-body">
      {sections.map((section, sectionIndex) => {
        const [dir, base] = section.path ? splitPath(section.path) : ["", ""];
        return (
          <section className="diff-hunk" key={`${section.path}:${sectionIndex}`}>
            {section.path ? (
              <div className="diff-path">
                <span className="dir">{dir}</span>
                <span className="base">{base}</span>
              </div>
            ) : null}
            {section.hunks.map((hunk, hunkIndex) => (
              <DiffHunkLines key={hunkIndex} hunk={hunk} />
            ))}
          </section>
        );
      })}
    </div>
  );
}

function DiffHunkLines({ hunk }: { hunk: DiffHunk }) {
  const [expanded, setExpanded] = useState(false);
  const fold = hunk.lines.length > FOLD_OVER && !expanded;
  const head = fold ? hunk.lines.slice(0, HEAD_LINES) : hunk.lines;
  const tail = fold ? hunk.lines.slice(hunk.lines.length - TAIL_LINES) : [];
  const hidden = hunk.lines.length - HEAD_LINES - TAIL_LINES;

  return (
    <div className="diff-lines">
      <div className="diff-row hdr">
        <span className="n" />
        <span className="n" />
        <span className="t">{hunk.header}</span>
      </div>
      {head.map((row, index) => (
        <div key={`h${index}`} className={`diff-row ${row.kind}`}>
          <span className="n">{row.old ?? ""}</span>
          <span className="n">{row.new ?? ""}</span>
          <span className="t">{`${MARK[row.kind]}${row.text}`}</span>
        </div>
      ))}
      {fold ? (
        <button type="button" className="diff-more" onClick={() => setExpanded(true)}>
          {tx("demo.diff.more", { n: hidden })}
        </button>
      ) : null}
      {tail.map((row, index) => (
        <div key={`t${index}`} className={`diff-row ${row.kind}`}>
          <span className="n">{row.old ?? ""}</span>
          <span className="n">{row.new ?? ""}</span>
          <span className="t">{`${MARK[row.kind]}${row.text}`}</span>
        </div>
      ))}
    </div>
  );
}
