import { tx, type MessageKey } from "../i18n";
import { useState } from "react";
import { PresenceSurface } from "../motion";
import { formatAgo } from "../api/format";
import { useClient } from "../api/store";
import type { BlobRef, Domain, ReportKind, ReportState } from "../api/types";
import { nextLimit, nextStep, remaining } from "../state/pagination";
import { Icon, type IconName } from "./Icon";
import { harnessName } from "./PresenceRows";
import { ReportPanel } from "./Report";

type Tone = "proposal" | "finding" | "plain";

const KIND: Record<ReportKind | "none", { icon: IconName; label: MessageKey; tone: Tone }> = {
  proposal: { icon: "columns-2", label: "rep.kind.proposal", tone: "proposal" },
  finding: { icon: "search", label: "rep.kind.finding", tone: "finding" },
  none: { icon: "file-text", label: "rep.kicker", tone: "plain" },
};

const DOMAIN: Record<Domain, MessageKey> = {
  arch: "rep.domain.arch",
  code: "rep.domain.code",
  ux: "rep.domain.ux",
};

function kindText(kind: ReportKind | undefined, domain: Domain | undefined): string {
  const label = tx(KIND[kind ?? "none"].label);
  return domain ? `${label} · ${tx(DOMAIN[domain])}` : label;
}

export function ReportKindLabel({ kind, domain }: { kind?: ReportKind | undefined; domain?: Domain | undefined }) {
  const meta = KIND[kind ?? "none"];
  return (
    <span className={`rkind rk-${meta.tone}`}>
      <Icon name={meta.icon} />
      {kindText(kind, domain)}
    </span>
  );
}

function useOpenReport(project: string, blob: BlobRef) {
  const client = useClient();
  const [failure, setFailure] = useState<string | null>(null);
  const [pending, setPending] = useState(false);
  async function open(): Promise<void> {
    setPending(true);
    setFailure(null);
    try {
      await client.openReport({ project, blob });
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : tx("rep.failed"));
    } finally {
      setPending(false);
    }
  }
  return { open: () => void open(), failure, pending };
}

export function ReportLink({
  project,
  blob,
  label = tx("rep.open"),
}: {
  project: string;
  blob: BlobRef;
  label?: string;
}) {
  const { open, failure, pending } = useOpenReport(project, blob);
  return (
    <span className="report-link">
      <button type="button" className="link" disabled={pending} onClick={open}>
        <Icon name="file-text" />
        {label}
      </button>
      {failure ? (
        <span className="c-red" role="alert">
          {failure}
        </span>
      ) : null}
    </span>
  );
}

export function AttachedReport({
  project,
  blob,
  info,
}: {
  project: string;
  blob: BlobRef;
  info?: ReportState | undefined;
}) {
  const { open, failure, pending } = useOpenReport(project, blob);
  const [reading, setReading] = useState(false);
  const title = info?.title ?? tx("rep.attached");
  const meta = KIND[info?.kind ?? "none"];
  const tone: Tone = meta.tone === "plain" ? "proposal" : meta.tone;
  return (
    <section className="report-att" aria-label={title}>
      <span className={`ra-ic rk-${tone}`} aria-hidden="true">
        <Icon name={meta.icon} size={20} />
      </span>
      <div className="ra-body">
        <span className={`ra-kicker rk-${tone}`}>{kindText(info?.kind, info?.domain)}</span>
        <span className="ra-title">{title}</span>
        {info?.summary ? <p className="ra-sum">{info.summary}</p> : null}
        {failure ? (
          <span className="c-red" role="alert">
            {failure}
          </span>
        ) : null}
      </div>
      <span className="ra-actions">
        <button
          type="button"
          className="btn ra-read"
          aria-haspopup="dialog"
          aria-label={tx("rep.read_label", { x: title })}
          onClick={() => setReading(true)}
        >
          <Icon name="file-text" />
          {tx("rep.read")}
        </button>
        <button type="button" className="link ra-open" disabled={pending} onClick={open}>
          {tx("rep.open")}
          <Icon name="arrow-up-right" />
        </button>
      </span>
      <PresenceSurface open={reading} preset="panel" panelSelector=".report" portal>
        {reading ? (
          <ReportPanel
            project={project}
            blob={blob}
            title={title}
            assets={info?.assets}
            onClose={() => setReading(false)}
            annotate={{ reportId: info?.id, session: info?.session }}
          />
        ) : null}
      </PresenceSurface>
    </section>
  );
}

function ReadButton({ report, onRead }: { report: ReportState; onRead: (report: ReportState) => void }) {
  return (
    <button
      type="button"
      className="link rread"
      aria-haspopup="dialog"
      aria-label={tx("rep.read_label", { x: report.title })}
      onClick={() => onRead(report)}
    >
      {tx("rep.read")}
    </button>
  );
}

export const REPORT_PAGE = 20;

export function ReportCards({
  project,
  reports,
  anchor,
  heading,
}: {
  project: string;
  reports: ReportState[];
  anchor: string;
  heading?: string;
}) {
  const [expanded, setExpanded] = useState(false);
  const [limit, setLimit] = useState(REPORT_PAGE);
  const [reading, setReading] = useState<ReportState | null>(null);
  if (!reports.length) return null;
  const ordered = [...reports].sort((a, b) => Date.parse(b.ts) - Date.parse(a.ts));
  const latest = ordered[0]!;
  const panel = (
    <PresenceSurface open={reading !== null} preset="panel" panelSelector=".report" portal>
      {reading ? (
        <ReportPanel
          project={project}
          blob={reading.report}
          title={reading.title}
          assets={reading.assets}
          onClose={() => setReading(null)}
          annotate={{ reportId: reading.id, session: reading.session }}
        />
      ) : null}
    </PresenceSurface>
  );
  const toggle =
    ordered.length > 1 ? (
      <button
        type="button"
        className="link rtoggle"
        aria-expanded={expanded}
        onClick={() => {
          if (expanded) setLimit(REPORT_PAGE);
          setExpanded(!expanded);
        }}
      >
        {expanded ? tx("rep.less") : tx("rep.all", { n: ordered.length })}
      </button>
    ) : null;
  const header = heading ? (
    <div className="sec-h">
      <h3>
        {heading} <span className="sec-n">{ordered.length}</span>
      </h3>
      {toggle ? <span className="ghint">{toggle}</span> : null}
    </div>
  ) : null;
  if (!expanded) {
    const firstLine = latest.summary.split("\n").find((line) => line.trim()) ?? "";
    return (
      <>
      {header}
      <div className="rline">
        <ReportKindLabel kind={latest.kind} domain={latest.domain} />
        <span className="rl-text" title={`${latest.title} — ${latest.summary}`}>
          <b>{latest.title}</b>
          {firstLine ? <span className="rl-sum"> — {firstLine}</span> : null}
        </span>
        <span className="rmeta">
          {harnessName(latest.harness)} · {formatAgo(latest.ts, anchor)}
        </span>
        <ReadButton report={latest} onRead={setReading} />
        <ReportLink project={project} blob={latest.report} />
        {heading ? null : toggle}
      </div>
      {panel}
      </>
    );
  }
  const left = remaining(ordered.length, limit);
  const step = nextStep(ordered.length, limit, REPORT_PAGE);
  return (
    <>
    {header}
    <div className="reports">
      {ordered.slice(0, limit).map((report) => (
        <article key={report.id} className="rcard">
          <ReportKindLabel kind={report.kind} domain={report.domain} />
          <h4 className="rt">{report.title}</h4>
          <p className="rs">{report.summary}</p>
          <span className="rmeta">
            {harnessName(report.harness)} · {formatAgo(report.ts, anchor)}
            {report.node ? ` · ${report.node}` : ""}
          </span>
          <span className="ractions">
            <ReadButton report={report} onRead={setReading} />
            <ReportLink project={project} blob={report.report} />
          </span>
        </article>
      ))}
    </div>
    {left > 0 ? (
      <div className="rmore-row">
        <button
          type="button"
          className="link rmore"
          onClick={() => setLimit((value) => nextLimit(value, REPORT_PAGE, ordered.length))}
        >
          {tx("rep.more", { n: step, rest: left })}
        </button>
      </div>
    ) : null}
    {heading ? null : <div className="rtoggle-row">{toggle}</div>}
    {panel}
    </>
  );
}
