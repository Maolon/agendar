import type { Language } from "../i18n";
import { inlineText, parseInline, type MdBlock } from "./markdown";

export interface ReportAnchor {
  doc: string;
  block: string;
  line: number;
  quote: string;
  prefix: string;
  suffix: string;
  start: number;
  end: number;
  section: string[];
}

export interface AnnotationDraft {
  id: string;
  anchor: ReportAnchor;
  text: string;
  createdAt: number;
}

export type AnnotationStatus = "open" | "addressed" | "declined" | "question";

export interface LocatedMark {
  id: string;
  label: string;
  start: number;
  end: number;
  status: AnnotationStatus;
  draft?: boolean;
  active?: boolean;
  flash?: boolean;
}

export interface BlockMeta {
  path: string;
  line: number;
  text: string;
  section: string[];
}

export const MAX_QUOTE = 200;
export const MAX_CONTEXT = 32;
export const MAX_SENT_QUOTE = 120;
export const MAX_MAIL_BODY = 4000;
export const MAX_ANNOTATIONS = 20;

export function scalarLength(text: string): number {
  let count = 0;
  for (const _ of text) count += 1;
  return count;
}

export function scalarSlice(text: string, start: number, end?: number): string {
  return [...text].slice(Math.max(0, start), end === undefined ? undefined : Math.max(0, end)).join("");
}

function scalarIndex(text: string, utf16: number): number {
  return scalarLength(text.slice(0, utf16));
}

function truncate(text: string, max: number, ellipsis = ""): string {
  const chars = [...text];
  return chars.length <= max ? text : chars.slice(0, max).join("") + ellipsis;
}

export const CELL_SEP = " | ";

export function inlinePlain(text: string): string {
  return inlineText(parseInline(text));
}

export function rowPlain(cells: string[]): string {
  return cells.map(inlinePlain).join(CELL_SEP);
}

export function indexBlocks(blocks: MdBlock[]): BlockMeta[] {
  const out: BlockMeta[] = [];
  const headings: { level: number; text: string }[] = [];
  blocks.forEach((block, index) => {
    if (block.kind === "h") {
      while (headings.length && headings[headings.length - 1]!.level >= block.level) headings.pop();
      headings.push({ level: block.level, text: inlinePlain(block.text) });
    }
    walk(block, String(index), headings.map((heading) => heading.text), out);
  });
  return out;
}

function walk(block: MdBlock, path: string, section: string[], out: BlockMeta[]): void {
  const push = (at: string, line: number, text: string) => out.push({ path: at, line, text, section });
  switch (block.kind) {
    case "p":
    case "h":
      push(path, block.line, inlinePlain(block.text));
      return;
    case "code":
      push(path, block.line, block.text);
      return;
    case "hr":
      push(path, block.line, "");
      return;
    case "quote":
      push(path, block.line, "");
      block.blocks.forEach((child, index) => walk(child, `${path}.${index}`, section, out));
      return;
    case "ul":
    case "ol":
      push(path, block.line, "");
      block.items.forEach((item, index) => {
        const at = `${path}.${index}`;
        push(at, item.line, inlinePlain(item.text));
        item.children.forEach((child, nested) => walk(child, `${at}.${nested}`, section, out));
      });
      return;
    case "table":
      push(path, block.line, "");
      push(`${path}.h`, block.line, rowPlain(block.headers));
      block.rows.forEach((row, index) => push(`${path}.r${index}`, block.rowLines[index] ?? block.line, rowPlain(row)));
      return;
  }
}

export function blockMetaMap(metas: BlockMeta[]): Map<string, BlockMeta> {
  return new Map(metas.map((meta) => [meta.path, meta]));
}

function anchorAt(doc: string, meta: BlockMeta, start: number, end: number): ReportAnchor {
  const { text } = meta;
  return {
    doc,
    block: meta.path,
    line: meta.line,
    quote: scalarSlice(text, start, end),
    prefix: scalarSlice(text, start - MAX_CONTEXT, start),
    suffix: scalarSlice(text, end, end + MAX_CONTEXT),
    start,
    end,
    section: [...meta.section],
  };
}

export function createBlockAnchor(
  doc: string,
  block: string,
  blockText: string,
  line: number,
  section: string[],
): ReportAnchor {
  const chars = [...blockText];
  let start = 0;
  let end = chars.length;
  while (start < end && /\s/u.test(chars[start]!)) start += 1;
  while (end > start && /\s/u.test(chars[end - 1]!)) end -= 1;
  end = Math.min(end, start + MAX_QUOTE);
  return anchorAt(doc, { path: block, line, text: blockText, section }, start, end);
}

const BLOCK_ATTR = "data-md-block";
const CHROME = "[data-md-chrome]";

function elementOf(node: Node): Element | null {
  return node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;
}

function countedTextNodes(scope: Element, block: Element): Text[] {
  const doc = scope.ownerDocument;
  const walker = doc.createTreeWalker(scope, NodeFilter.SHOW_TEXT, {
    acceptNode(node) {
      const parent = node.parentElement;
      if (!parent || parent.closest(CHROME)) return NodeFilter.FILTER_REJECT;
      return parent.closest(`[${BLOCK_ATTR}]`) === block ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
    },
  });
  const nodes: Text[] = [];
  for (let node = walker.nextNode(); node; node = walker.nextNode()) nodes.push(node as Text);
  return nodes;
}

function scalarsBefore(nodes: Text[], container: Node, offset: number): number {
  const doc = container.ownerDocument ?? document;
  const point = doc.createRange();
  point.setStart(container, offset);
  point.collapse(true);
  let total = 0;
  for (const node of nodes) {
    if (node === container) return total + scalarLength(node.data.slice(0, offset));
    if (point.comparePoint(node, node.data.length) <= 0) total += scalarLength(node.data);
    else break;
  }
  return total;
}

function offsetIn(block: Element, container: Node, offset: number, length: number): number {
  const host = elementOf(container);
  const span = host?.closest("[data-o]");
  if (container.nodeType === Node.TEXT_NODE && span && block.contains(span) && span.closest(`[${BLOCK_ATTR}]`) === block) {
    const base = Number(span.getAttribute("data-o")) || 0;
    const cap = span.hasAttribute("data-l") ? Number(span.getAttribute("data-l")) : length - base;
    const within = scalarsBefore(countedTextNodes(span, block), container, offset);
    return Math.min(length, base + Math.min(within, cap));
  }
  if (container.nodeType !== Node.TEXT_NODE) {
    const doc = block.ownerDocument;
    const point = doc.createRange();
    point.setStart(container, offset);
    point.collapse(true);
    const next = countedTextNodes(block, block).find((node) => point.comparePoint(node, 0) >= 0);
    if (!next) return length;
    if (next.parentElement?.closest("[data-o]")) return offsetIn(block, next, 0, length);
  }
  return Math.min(length, scalarsBefore(countedTextNodes(block, block), container, offset));
}

export function extractAnchorFromSelection(
  root: Element,
  selection: Pick<Selection, "rangeCount" | "getRangeAt"> | null,
  docSha256: string,
  blockMeta: ReadonlyMap<string, BlockMeta>,
): ReportAnchor | null {
  if (!selection || selection.rangeCount === 0) return null;
  const range = selection.getRangeAt(0);
  if (range.collapsed) return null;
  const startEl = elementOf(range.startContainer);
  if (!startEl || !root.contains(startEl) || startEl.closest(CHROME)) return null;
  let block = startEl.closest(`[${BLOCK_ATTR}]`) ?? (startEl === root || root.contains(startEl) ? startEl : null);
  if (block && !blockMeta.get(block.getAttribute(BLOCK_ATTR) ?? "")?.text) {
    block = firstTextBlockAfter(block, range, blockMeta);
  }
  if (!block || !root.contains(block)) return null;
  const meta = blockMeta.get(block.getAttribute(BLOCK_ATTR) ?? "");
  if (!meta) return null;
  const length = scalarLength(meta.text);

  let start = offsetIn(block, range.startContainer, range.startOffset, length);
  const endEl = elementOf(range.endContainer);
  const sameBlock = endEl?.closest(`[${BLOCK_ATTR}]`) === block;
  let end = sameBlock ? offsetIn(block, range.endContainer, range.endOffset, length) : length;

  const chars = [...meta.text];
  while (start < end && /\s/u.test(chars[start]!)) start += 1;
  while (end > start && /\s/u.test(chars[end - 1]!)) end -= 1;
  if (end <= start) return null;
  end = Math.min(end, start + MAX_QUOTE);
  return anchorAt(docSha256, meta, start, end);
}

function firstTextBlockAfter(
  container: Element,
  range: Range,
  blockMeta: ReadonlyMap<string, BlockMeta>,
): Element | null {
  const point = container.ownerDocument.createRange();
  point.setStart(range.startContainer, range.startOffset);
  point.collapse(true);
  for (const candidate of container.querySelectorAll(`[${BLOCK_ATTR}]`)) {
    if (!blockMeta.get(candidate.getAttribute(BLOCK_ATTR) ?? "")?.text) continue;
    if (point.comparePoint(candidate, candidate.childNodes.length) >= 0) return candidate;
  }
  return null;
}

export interface LocatedAnchor {
  anchor: ReportAnchor;
  block: string;
  start: number;
  end: number;
  unlocated?: true;
}

function findNear(hay: string, needle: string, near: number): number | null {
  if (!needle) return null;
  let best: number | null = null;
  for (let at = hay.indexOf(needle); at >= 0; at = hay.indexOf(needle, at + 1)) {
    const scalar = scalarIndex(hay, at);
    if (best === null || Math.abs(scalar - near) < Math.abs(best - near)) best = scalar;
  }
  return best;
}

function locateIn(text: string, anchor: ReportAnchor, near: number): number | null {
  const full = anchor.prefix + anchor.quote + anchor.suffix;
  const hit = findNear(text, full, near - scalarLength(anchor.prefix));
  if (hit !== null) return hit + scalarLength(anchor.prefix);
  return findNear(text, anchor.quote, near);
}

export function locateAnchors(blocks: BlockMeta[], anchors: ReportAnchor[]): LocatedAnchor[] {
  const byPath = blockMetaMap(blocks);
  return anchors.map((anchor): LocatedAnchor => {
    const quoteLen = scalarLength(anchor.quote);
    const own = byPath.get(anchor.block);
    if (own && scalarSlice(own.text, anchor.start, anchor.end) === anchor.quote) {
      return { anchor, block: own.path, start: anchor.start, end: anchor.end };
    }
    if (own) {
      const at = locateIn(own.text, anchor, anchor.start);
      if (at !== null) return { anchor, block: own.path, start: at, end: at + quoteLen };
    }
    if (anchor.quote) {
      const full = anchor.prefix + anchor.quote + anchor.suffix;
      for (const needle of [full, anchor.quote]) {
        for (const meta of blocks) {
          const at = meta.text.indexOf(needle);
          if (at < 0) continue;
          const start = scalarIndex(meta.text, at) + (needle === full ? scalarLength(anchor.prefix) : 0);
          return { anchor, block: meta.path, start, end: start + quoteLen };
        }
      }
    }
    return { anchor, block: anchor.block, start: anchor.start, end: anchor.end, unlocated: true };
  });
}

export function groupMarks(entries: { block: string; mark: LocatedMark }[]): Map<string, LocatedMark[]> {
  const out = new Map<string, LocatedMark[]>();
  for (const { block, mark } of entries) {
    const list = out.get(block);
    if (list) list.push(mark);
    else out.set(block, [mark]);
  }
  for (const list of out.values()) list.sort((a, b) => a.start - b.start || b.end - a.end);
  return out;
}

interface Copy {
  head: (title: string, count: number, ref: string) => string;
  cont: (title: string, part: number, parts: number, ref: string) => string;
}

const COPY: Record<Language, Copy> = {
  en: {
    head: (title, count, ref) => `**Annotations · ${title}** (${count} · ${ref})`,
    cont: (title, part, parts, ref) => `**Annotations · ${title}** (cont. ${part}/${parts} · ${ref})`,
  },
  "zh-Hans": {
    head: (title, count, ref) => `**批注 · ${title}**（${count} 条 · ${ref}）`,
    cont: (title, part, parts, ref) => `**批注 · ${title}**（续 ${part}/${parts} · ${ref}）`,
  },
  "zh-Hant": {
    head: (title, count, ref) => `**批註 · ${title}**（${count} 條 · ${ref}）`,
    cont: (title, part, parts, ref) => `**批註 · ${title}**（續 ${part}/${parts} · ${ref}）`,
  },
};

function fold(text: string): string {
  return text.replace(/\s+/gu, " ").trim();
}

function formatItem(n: number, item: { anchor: ReportAnchor; text: string }, maxText?: number): string {
  const indent = " ".repeat(`${n}. `.length);
  const where = [item.anchor.section.length ? `§${item.anchor.section.map(fold).join(" › ")}` : "", `L${item.anchor.line}`]
    .filter(Boolean)
    .join(" · ");
  const lines = [`${n}. ${where}`];
  const quote = truncate(fold(item.anchor.quote), MAX_SENT_QUOTE, "…");
  if (quote) lines.push(`${indent}> ${quote}`);
  const text = maxText === undefined ? item.text.trim() : truncate(item.text.trim(), maxText, "…");
  for (const line of text.split("\n")) lines.push(line.trim() ? `${indent}${line.trim()}` : "");
  return lines.join("\n").replace(/\n+$/, "");
}

export function formatAnnotationsMarkdown(
  title: string,
  docSha256: string,
  items: { anchor: ReportAnchor; text: string }[],
  locale: Language,
): string[] {
  const copy = COPY[locale] ?? COPY.en;
  const name = truncate(fold(title), 120, "…");
  const ref = `\`report:${docSha256.slice(0, 12)}\``;
  const head = copy.head(name, items.length, ref);
  const widest = Math.max(scalarLength(head), scalarLength(copy.cont(name, 99, 99, ref)));
  const budget = MAX_MAIL_BODY - widest - 2;

  const parts: string[][] = [];
  let current: string[] = [];
  let size = 0;
  items.forEach((item, index) => {
    let body = formatItem(index + 1, item);
    if (scalarLength(body) > budget) {
      const over = scalarLength(body) - budget;
      body = formatItem(index + 1, item, Math.max(0, scalarLength(item.text.trim()) - over - 1));
    }
    const add = scalarLength(body) + (current.length ? 2 : 0);
    if (current.length && size + add > budget) {
      parts.push(current);
      current = [];
      size = 0;
    }
    size += scalarLength(body) + (current.length ? 2 : 0);
    current.push(body);
  });
  if (current.length || !parts.length) parts.push(current);

  return parts.map((part, index) => {
    const header = index === 0 ? head : copy.cont(name, index + 1, parts.length, ref);
    return [header, ...part].join("\n\n");
  });
}

const memory = new Map<string, AnnotationDraft[]>();
const unsaved = new Set<string>();

function draftKey(project: string, sha256: string): string {
  return `agendar.annot.v1:${project}:${sha256}`;
}

function isAnchor(value: unknown): value is ReportAnchor {
  if (!value || typeof value !== "object") return false;
  const a = value as Record<string, unknown>;
  return (
    typeof a.doc === "string" &&
    typeof a.block === "string" &&
    typeof a.line === "number" &&
    typeof a.quote === "string" &&
    typeof a.prefix === "string" &&
    typeof a.suffix === "string" &&
    typeof a.start === "number" &&
    typeof a.end === "number" &&
    Array.isArray(a.section) &&
    a.section.every((part) => typeof part === "string")
  );
}

function isDraft(value: unknown): value is AnnotationDraft {
  if (!value || typeof value !== "object") return false;
  const d = value as Record<string, unknown>;
  return typeof d.id === "string" && typeof d.text === "string" && typeof d.createdAt === "number" && isAnchor(d.anchor);
}

export function loadDrafts(project: string, sha256: string): AnnotationDraft[] {
  const key = draftKey(project, sha256);
  if (unsaved.has(key)) return [...(memory.get(key) ?? [])];
  try {
    const raw = window.localStorage.getItem(key);
    if (raw !== null) {
      const parsed: unknown = JSON.parse(raw);
      if (Array.isArray(parsed)) return parsed.filter(isDraft);
    }
  } catch {
  }
  return [...(memory.get(key) ?? [])];
}

export function saveDrafts(project: string, sha256: string, drafts: AnnotationDraft[]): void {
  const key = draftKey(project, sha256);
  if (drafts.length) memory.set(key, [...drafts]);
  else memory.delete(key);
  try {
    if (drafts.length) window.localStorage.setItem(key, JSON.stringify(drafts));
    else window.localStorage.removeItem(key);
    unsaved.delete(key);
  } catch {
    unsaved.add(key);
  }
}

export function clearDrafts(project: string, sha256: string): void {
  saveDrafts(project, sha256, []);
}
