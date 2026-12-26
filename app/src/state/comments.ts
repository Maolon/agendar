import { tx } from "../i18n";
import type { Demo, ReviewAnchor, ReviewComment } from "../api/types";

export const MAX_COMMENTS = 20;
export const MAX_COMMENT_TEXT = 300;
const MAX_QUOTE = 200;

export interface Pin {
  n: number;
  comment: ReviewComment;
}

export interface DemoComments {
  demo: number;
  enabled: boolean;
  editable: boolean;
  pins: Pin[];
  onAdd: (anchor: ReviewAnchor, text: string) => void;
  onRemove: (index: number) => void;
  onEdit: (index: number, text: string) => void;
  past?: { open: number | null };
}

const nothing = () => {};

export function pastComments(comments: ReviewComment[], demo: number, open: number | null): DemoComments {
  return {
    demo,
    enabled: false,
    editable: false,
    pins: comments.map((comment, at) => ({ n: at + 1, comment })).filter(({ comment }) => comment.anchor.demo === demo),
    onAdd: nothing,
    onRemove: nothing,
    onEdit: nothing,
    past: { open },
  };
}

export function clipQuote(line: string): string {
  const chars = Array.from(line);
  return chars.length <= MAX_QUOTE ? line : `${chars.slice(0, MAX_QUOTE - 1).join("")}…`;
}

export function transcriptLines(text: string): string[] {
  const lines = text.split("\n");
  if (lines.length && lines[lines.length - 1] === "") lines.pop();
  return lines.map((line) => (line.endsWith("\r") ? line.slice(0, -1) : line));
}

export function diffPins(pins: Pin[], file: string, side: "old" | "new", line: number): Pin[] {
  return pins.filter(
    ({ comment: { anchor } }) =>
      anchor.kind === "diff_line" && anchor.file === file && anchor.side === side && anchor.line === line,
  );
}

export function linePins(pins: Pin[], line: number): Pin[] {
  return pins.filter(
    ({ comment: { anchor } }) => anchor.kind === "transcript_line" && anchor.line === line,
  );
}

const clamp = (value: number, low: number, high: number) => Math.min(high, Math.max(low, value));

export function regionFrom(
  a: { x: number; y: number },
  b: { x: number; y: number },
): { x: number; y: number; w: number; h: number } {
  const x0 = clamp(Math.round(Math.min(a.x, b.x) * 1000), 0, 999);
  const y0 = clamp(Math.round(Math.min(a.y, b.y) * 1000), 0, 999);
  const x1 = clamp(Math.round(Math.max(a.x, b.x) * 1000), x0 + 1, 1000);
  const y1 = clamp(Math.round(Math.max(a.y, b.y) * 1000), y0 + 1, 1000);
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

function baseName(path: string): string {
  const slash = path.lastIndexOf("/");
  return slash < 0 ? path : path.slice(slash + 1);
}

export function diffLineLabel(file: string, side: "old" | "new", line: number): string {
  const place = `${baseName(file)}:${line}`;
  return side === "old" ? tx("cm.loc.old", { x: place }) : place;
}

export function commentLabel(anchor: ReviewAnchor, demos: Demo[]): string {
  if (anchor.kind === "diff_line") return diffLineLabel(anchor.file, anchor.side, anchor.line);
  if (anchor.kind === "transcript_line") return tx("cm.loc.line", { n: anchor.line });
  const ordinal = demos.slice(0, anchor.demo + 1).filter((demo) => demo.kind === "screenshot").length;
  return tx("cm.loc.area", { n: Math.max(ordinal, 1) });
}
