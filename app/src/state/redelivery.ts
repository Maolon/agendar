import { tx } from "../i18n";
import type {
  DeliveryState,
  Demo,
  Disclosure,
  ProjectState,
  ReviewAnchor,
  ReviewComment,
  SentBackNote,
} from "../api/types";
import { commentLabel, diffLineLabel } from "./comments";
import { demoAlt, demoUrl } from "./delivery";

export interface Redelivery {
  previous: DeliveryState;
  note: SentBackNote;
}

export function redeliveryOf(project: ProjectState, delivery: DeliveryState): Redelivery | null {
  if (!delivery.supersedes) return null;
  const previous = project.deliveries[delivery.supersedes];
  const note = previous?.sent_back;
  return previous && note ? { previous, note } : null;
}

function sha(value: unknown): string {
  if (!value || typeof value !== "object") return "";
  const digest = (value as Record<string, unknown>).sha256;
  return typeof digest === "string" ? digest : "";
}

export function demoKey(demo: Demo): string {
  const body = demo.body ?? {};
  const parts: string[] = [demo.kind];
  if (demo.kind === "preview_url") parts.push(typeof body.url === "string" ? body.url : "");
  else parts.push(sha(body.blob));
  if (demo.kind === "recording") parts.push(sha(body.poster));
  if (demo.kind === "diff") parts.push(typeof body.commit === "string" ? body.commit : "");
  return parts.join("|");
}

export interface DemoDelta {
  marks: ("same" | "new")[];
  dropped: number;
}

export function compareDemos(current: Demo[], previous: Demo[]): DemoDelta {
  const left = previous.map(demoKey);
  const marks = current.map((demo) => {
    const at = left.indexOf(demoKey(demo));
    if (at < 0) return "new" as const;
    left.splice(at, 1);
    return "same" as const;
  });
  return { marks, dropped: left.length };
}

export interface ColumnDelta {
  added: number[];
  removed: string[];
}

export type DisclosureDelta = Record<keyof Disclosure, ColumnDelta>;

function compareColumn(current: string[], previous: string[]): ColumnDelta {
  const left = [...previous];
  const added: number[] = [];
  current.forEach((line, index) => {
    const at = left.indexOf(line);
    if (at < 0) added.push(index);
    else left.splice(at, 1);
  });
  return { added, removed: left };
}

export function compareDisclosure(current: Disclosure, previous: Disclosure): DisclosureDelta {
  const column = (key: keyof Disclosure) => compareColumn(current[key] ?? [], previous[key] ?? []);
  return {
    proven: column("proven"),
    not_proven_yet: column("not_proven_yet"),
    faked_for_now: column("faked_for_now"),
  };
}

export interface SinceRow {
  kind: "reason" | "comment" | "note";
  n?: number;
  comment?: ReviewComment;
  text: string;
  reply?: string;
}

export function sinceRows(note: SentBackNote, replies: DeliveryState["replies"]): SinceRow[] {
  const list = replies ?? [];
  const overall = list.find((reply) => reply.comment === undefined)?.text;
  const rows: SinceRow[] = [];
  const reason = note.reason?.trim();
  if (reason) rows.push({ kind: "reason", text: reason, reply: overall });
  (note.comments ?? []).forEach((comment, index) => {
    const n = index + 1;
    rows.push({
      kind: "comment",
      n,
      comment,
      text: comment.text,
      reply: list.find((reply) => reply.comment === n)?.text,
    });
  });
  if (!reason && overall) rows.push({ kind: "note", text: "", reply: overall });
  return rows;
}

export function placeLabel(anchor: ReviewAnchor, demos: Demo[]): string {
  if (anchor.kind === "diff_line") return diffLineLabel(anchor.file, anchor.side, anchor.line);
  if (anchor.kind === "transcript_line") {
    const ordinal = demos
      .slice(0, anchor.demo + 1)
      .filter((demo) => demo.kind === "cli_transcript").length;
    return tx("rd.loc.tline", { n: Math.max(ordinal, 1), line: anchor.line });
  }
  return commentLabel(anchor, demos);
}

export function anchorQuote(anchor: ReviewAnchor): string | undefined {
  return anchor.kind === "region" ? undefined : anchor.quote.trim() || undefined;
}

export function demoLabel(demo: Demo): string {
  const body = demo.body ?? {};
  if (demo.kind === "screenshot") return demoAlt(demo);
  if (demo.kind === "cli_transcript") return tx("mv.transcript");
  if (demo.kind === "diff") {
    const commit = typeof body.commit === "string" ? body.commit.slice(0, 7) : "";
    return commit ? `${tx("mv.diff")} · ${commit}` : tx("mv.diff");
  }
  if (demo.kind === "preview_url") return demoUrl(demo) ?? demo.kind;
  return demo.kind;
}
