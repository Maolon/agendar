import { useState } from "react";
import { ChevronDown } from "lucide-react";
import { formatAgo } from "../api/format";
import { tx } from "../i18n";
import { lateText, windowText, type MovingStep } from "../state/now";
import type { Selection } from "../state/ui";
import { useOpenInbox } from "../state/mailbox";
import { harnessLabel } from "./NowCards";
import { ProjectAvatar } from "./ProjectAvatar";

interface Props {
  steps: MovingStep[];
  anchor: string;
  onSelect: (selection: Selection) => void;
}

function WorkRow({ step, anchor, onSelect }: Omit<Props, "steps"> & { step: MovingStep }) {
  const [open, setOpen] = useState(false);
  const inbox = useOpenInbox();
  const { feature, project, note, bar, lastWord, hostHeard, startedAt } = step;
  const started = startedAt && tx("now.started", { time: formatAgo(startedAt, anchor) });
  const quiet = lastWord && tx("dash.last_word", { ago: formatAgo(lastWord, anchor) });
  const host = hostHeard && tx("dash.host_heard", { ago: formatAgo(hostHeard, anchor) });
  const update = feature.claim?.last_word;
  const short = note && note.length <= 96 && !note.includes("\n") ? note : undefined;
  const summary = host || quiet || short || (update && tx("dash.last_word", { ago: formatAgo(update, anchor) })) || started;
  const timing = bar && (bar.paused ? tx("dash.paused") : bar.lateS > 0
    ? tx("dash.late", { d: lateText(bar.lateS) }) : windowText(bar, anchor));
  return (
    <div className="now-work-row">
      <button type="button" className="dash-move now-task" aria-expanded={open}
        data-feat={`${project.slug}/${feature.node}`} onClick={() => setOpen(!open)}>
        <span className={`dash-dot ${quiet || host ? "quiet" : "live"}`} aria-hidden="true" />
        <span className="now-body">
          <strong>{feature.title}</strong>
          {summary && <span>{summary}</span>}
        </span>
        <span className="now-owner">
          <span>{harnessLabel(step.harness)}</span>
          {timing && <span className={bar?.lateS ? "now-late" : undefined}>{timing}</span>}
        </span>
        <ChevronDown size={14} aria-hidden="true" />
      </button>
      {open && <div className="now-detail">
        <strong>{feature.title}</strong>
        <div>{[started, quiet, host, bar && windowText(bar)].filter(Boolean).join(" · ")}</div>
        {note && <p>{note}</p>}
        <button type="button" className="link" onClick={() => onSelect({ kind: "project", id: project.slug })}>{project.title} →</button>
        {inbox && <button type="button" className="link" onClick={() => inbox({ project: project.slug })}>{tx("now.threads")} →</button>}
      </div>}
    </div>
  );
}

export function NowWork({ steps, anchor, onSelect }: Props) {
  const groups = new Map<string, MovingStep[]>();
  for (const step of steps) {
    const slug = step.project.slug;
    if (!groups.has(slug)) groups.set(slug, []);
    groups.get(slug)!.push(step);
  }
  return <div className="now-work">{Array.from(groups, ([slug, rows]) => {
    const project = rows[0]!.project;
    return <div key={slug} data-project={slug}>
      <button type="button" className="now-project" onClick={() => onSelect({ kind: "project", id: slug })}>
        <ProjectAvatar glyph={project.glyph} project={project} size="sm" />
        {project.title} <span>{rows.length}</span>
      </button>
      {rows.map((step) => <WorkRow key={step.feature.node} step={step} anchor={anchor} onSelect={onSelect} />)}
    </div>;
  })}</div>;
}
