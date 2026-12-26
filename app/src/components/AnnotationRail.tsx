import { useEffect, useRef, useState } from "react";
import type { AnnotationBatchView, AnnotationItemView, AnnotationStatus } from "../api/types";
import { tx, type MessageKey } from "../i18n";
import { MAX_ANNOTATIONS, MAX_SENT_QUOTE, scalarLength, type AnnotationDraft, type ReportAnchor } from "../state/annotations";
import { authorLabel } from "../state/mailbox";
import { Icon } from "./Icon";

export const MAX_ANNOTATION_TEXT = 300;

export interface RailEntry {
  id: string;
  label: string;
  anchor: ReportAnchor;
  text: string;
  status: AnnotationStatus;
  unlocated: boolean;
  draft?: AnnotationDraft;
  item?: AnnotationItemView;
  batch?: AnnotationBatchView;
}

const STATUS: Record<AnnotationStatus, MessageKey> = {
  open: "an.status.open",
  addressed: "an.status.addressed",
  declined: "an.status.declined",
  question: "an.status.question",
};

export function StatusBadge({ status }: { status: AnnotationStatus }) {
  return (
    <span className="an-status" data-status={status}>
      {tx(STATUS[status])}
    </span>
  );
}

export function anchorWhere(anchor: { line: number; section?: string[] | undefined }): string {
  const section = anchor.section?.length ? `§${anchor.section.join(" › ")}` : "";
  return [section, `L${anchor.line}`].filter(Boolean).join(" · ");
}

function excerpt(text: string): string {
  const folded = text.replace(/\s+/gu, " ").trim();
  const chars = [...folded];
  return chars.length <= MAX_SENT_QUOTE ? folded : `${chars.slice(0, MAX_SENT_QUOTE).join("")}…`;
}

export function AnnotationBox({
  initial = "",
  quote,
  onSave,
  onCancel,
}: {
  initial?: string;
  quote: string;
  onSave: (text: string) => void;
  onCancel: () => void;
}) {
  const [text, setText] = useState(initial);
  const length = scalarLength(text.trim());
  const over = length > MAX_ANNOTATION_TEXT;
  return (
    <div className="an-box" data-over={over ? "" : undefined}>
      {quote ? <blockquote className="an-quote">{excerpt(quote)}</blockquote> : null}
      <input
        autoFocus
        type="text"
        className="an-input"
        aria-label={tx("an.box")}
        aria-invalid={over || undefined}
        placeholder={tx("an.placeholder")}
        value={text}
        onChange={(event) => setText(event.target.value)}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "Enter") {
            event.preventDefault();
            const trimmed = text.trim();
            if (trimmed && !over) onSave(trimmed);
          } else if (event.key === "Escape") {
            event.preventDefault();
            event.stopPropagation();
            onCancel();
          }
        }}
      />
      <span className="an-count" aria-live="polite">
        {`${length}/${MAX_ANNOTATION_TEXT}`}
      </span>
    </div>
  );
}

interface AnnotationRailProps {
  entries: RailEntry[];
  editable: boolean;
  activeId: string | null;
  composing: ReportAnchor | null;
  posting: boolean;
  notice: { tone: "ok" | "error"; text: string } | null;
  onSelect: (id: string) => void;
  onSaveNew: (text: string) => void;
  onCancelNew: () => void;
  onEdit: (id: string, text: string) => void;
  onDelete: (id: string) => void;
  onSend: () => void;
}

export function AnnotationRail({
  entries,
  editable,
  activeId,
  composing,
  posting,
  notice,
  onSelect,
  onSaveNew,
  onCancelNew,
  onEdit,
  onDelete,
  onSend,
}: AnnotationRailProps) {
  const drafts = entries.filter((entry) => entry.draft);
  const sent = entries.filter((entry) => !entry.draft);
  const ref = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!activeId) return;
    const card = ref.current?.querySelector(`[data-card-id="${activeId}"]`);
    card?.scrollIntoView?.({ behavior: "smooth", block: "nearest" });
  }, [activeId]);

  return (
    <aside className="report-rail an-rail" aria-label={tx("an.rail")} ref={ref}>
      {composing ? (
        <section className="an-sec">
          <h4 className="an-sec-h">{tx("an.new")}</h4>
          <p className="an-where">{anchorWhere(composing)}</p>
          <AnnotationBox quote={composing.quote} onSave={onSaveNew} onCancel={onCancelNew} />
        </section>
      ) : null}
      {editable && drafts.length ? (
        <section className="an-sec" aria-label={tx("an.drafts")}>
          <h4 className="an-sec-h">
            {tx("an.drafts")} <span className="sec-n">{drafts.length}</span>
          </h4>
          <ol className="an-cards">
            {drafts.map((entry) => (
              <DraftCard
                key={entry.id}
                entry={entry}
                active={entry.id === activeId}
                disabled={posting}
                onSelect={onSelect}
                onEdit={onEdit}
                onDelete={onDelete}
              />
            ))}
          </ol>
        </section>
      ) : null}
      {editable && (drafts.length || notice) ? (
        <div className="an-send">
          {notice ? (
            <p className={notice.tone === "error" ? "an-notice alert" : "an-notice"} role={notice.tone === "error" ? "alert" : "status"}>
              <Icon name={notice.tone === "error" ? "alert-triangle" : "check"} size={13} />
              <span>{notice.text}</span>
            </p>
          ) : null}
          {drafts.length ? (
            <button type="button" className="btn primary an-send-btn" disabled={posting} onClick={onSend}>
              {posting ? tx("an.sending") : drafts.length === 1 ? tx("an.send_one") : tx("an.send", { n: drafts.length })}
            </button>
          ) : null}
          {drafts.length >= MAX_ANNOTATIONS ? <p className="an-limit">{tx("an.limit", { n: MAX_ANNOTATIONS })}</p> : null}
        </div>
      ) : null}
      {sent.length ? (
        <section className="an-sec" aria-label={tx("an.sent")}>
          <h4 className="an-sec-h">
            {tx("an.sent")} <span className="sec-n">{sent.length}</span>
          </h4>
          <ol className="an-cards">
            {sent.map((entry) => (
              <SentCard key={entry.id} entry={entry} active={entry.id === activeId} onSelect={onSelect} />
            ))}
          </ol>
        </section>
      ) : null}
      {!composing && !drafts.length && !sent.length ? <p className="an-empty">{tx("an.empty")}</p> : null}
    </aside>
  );
}

function CardHead({ entry }: { entry: RailEntry }) {
  return (
    <span className="an-card-h">
      <span className="an-pin" data-status={entry.status} aria-hidden="true">
        {entry.label}
      </span>
      <span className="an-where">{anchorWhere(entry.anchor)}</span>
      {entry.unlocated ? <span className="an-unloc">{tx("an.unlocated")}</span> : null}
      {entry.draft ? null : <StatusBadge status={entry.status} />}
    </span>
  );
}

function DraftCard({
  entry,
  active,
  disabled,
  onSelect,
  onEdit,
  onDelete,
}: {
  entry: RailEntry;
  active: boolean;
  disabled: boolean;
  onSelect: (id: string) => void;
  onEdit: (id: string, text: string) => void;
  onDelete: (id: string) => void;
}) {
  const [editing, setEditing] = useState(false);
  return (
    <li className="an-card" data-card-id={entry.id} data-draft="" data-active={active ? "" : undefined}>
      <button
        type="button"
        className="an-card-main"
        aria-label={tx("an.show", { n: entry.label })}
        onClick={() => onSelect(entry.id)}
      >
        <CardHead entry={entry} />
        {entry.anchor.quote ? <span className="an-quote">{excerpt(entry.anchor.quote)}</span> : null}
        {editing ? null : <span className="an-text">{entry.text}</span>}
      </button>
      {editing ? (
        <AnnotationBox
          initial={entry.text}
          quote=""
          onSave={(text) => {
            onEdit(entry.id, text);
            setEditing(false);
          }}
          onCancel={() => setEditing(false)}
        />
      ) : (
        <span className="an-card-acts">
          <button type="button" className="link" disabled={disabled} onClick={() => setEditing(true)}>
            {tx("an.edit")}
          </button>
          <button
            type="button"
            className="link"
            disabled={disabled}
            aria-label={tx("an.delete_label", { n: entry.label })}
            onClick={() => onDelete(entry.id)}
          >
            {tx("an.delete")}
          </button>
        </span>
      )}
    </li>
  );
}

function SentCard({ entry, active, onSelect }: { entry: RailEntry; active: boolean; onSelect: (id: string) => void }) {
  const reply = entry.item?.reply;
  return (
    <li className="an-card" data-card-id={entry.id} data-status={entry.status} data-active={active ? "" : undefined}>
      <button
        type="button"
        className="an-card-main"
        aria-label={tx("an.show", { n: entry.label })}
        onClick={() => onSelect(entry.id)}
      >
        <CardHead entry={entry} />
        {entry.anchor.quote ? <span className="an-quote">{excerpt(entry.anchor.quote)}</span> : null}
        <span className="an-text">{entry.text}</span>
        {reply ? (
          <span className="an-reply">
            <span className="an-reply-by">{authorLabel({ role: "agent", agent: reply.agent })}</span>
            <span className="an-reply-t">{reply.text}</span>
          </span>
        ) : null}
      </button>
    </li>
  );
}
