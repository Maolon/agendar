import { needQuestion, needReason } from "../i18n/msg";
import { tx, type MessageKey } from "../i18n";
import type {
  DecisionLifecycle,
  NeedKind,
  ReportState,
  Snapshot,
} from "../api/types";
import { reviewLabel } from "./delivery";
import { threadTitle } from "./mailbox";
import { normalizeTag } from "./tags";
import { PROGRESS_LABEL } from "./project";
import { activeNeeds } from "./snooze";

export type HitKind = "need" | "project" | "step" | "thread" | "decision" | "report" | "delivery";

export const HIT_KINDS: readonly HitKind[] = ["need", "project", "step", "thread", "decision", "report", "delivery"];

export const THREAD_BODY_CAP = 2000;

export const GROUP_CAP = 8;

export type SearchTarget =
  | { kind: "need"; id: string }
  | { kind: "project"; project: string }
  | { kind: "step"; project: string; node: string }
  | { kind: "thread"; project: string; threadId: string }
  | { kind: "decision"; project: string; id: string }
  | { kind: "report"; project: string; report: ReportState }
  | { kind: "delivery"; project: string; id: string };

export interface Folded {
  text: string;
  starts: number[];
  ends: number[];
}

export interface SearchItem {
  key: string;
  kind: HitKind;
  title: string;
  context: string[];
  ts?: string | undefined;
  open: boolean;
  variant?: string;
  target: SearchTarget;
  folded: Folded;
  body: string;
  tags?: string[];
}

export interface SearchHit {
  item: SearchItem;
  ranges: [number, number][];
  score: number;
}

export interface SearchGroup {
  kind: HitKind;
  hits: SearchHit[];
}

export function fold(value: string): Folded {
  let text = "";
  const starts: number[] = [];
  const ends: number[] = [];
  let index = 0;
  for (const char of value) {
    const folded = char.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase();
    for (let unit = 0; unit < folded.length; unit += 1) {
      starts.push(index);
      ends.push(index + char.length);
    }
    text += folded;
    index += char.length;
  }
  return { text, starts, ends };
}

export function queryTokens(query: string): string[] {
  return fold(query)
    .text.split(/\s+/)
    .filter((token) => token.length > 0);
}

export interface ParsedQuery {
  tokens: string[];
  tags: string[];
}

const TAG_WORD = /^tag:/i;

export function parseSearchQuery(query: string): ParsedQuery {
  const words: string[] = [];
  const tags: string[] = [];
  for (const word of query.split(/\s+/)) {
    if (!word) continue;
    if (!TAG_WORD.test(word)) {
      words.push(word);
      continue;
    }
    const raw = word.slice(4);
    if (!raw) continue;
    const tag = normalizeTag(raw) ?? `tag:${raw.toLowerCase()}`;
    if (!tags.includes(tag)) tags.push(tag);
  }
  return { tokens: queryTokens(words.join(" ")), tags };
}

export interface TagFragment {
  start: number;
  end: number;
  prefix: string;
}

export function tagFragmentAt(value: string, caret: number): TagFragment | null {
  const at = Math.min(Math.max(caret, 0), value.length);
  let start = at;
  while (start > 0 && !/\s/.test(value[start - 1]!)) start -= 1;
  let end = at;
  while (end < value.length && !/\s/.test(value[end]!)) end += 1;
  const word = value.slice(start, end);
  if (!TAG_WORD.test(word) || at < start + 4) return null;
  return { start, end, prefix: word.slice(4).toLowerCase() };
}

export function completeTag(value: string, fragment: TagFragment, tag: string): { value: string; caret: number } {
  const before = value.slice(0, fragment.start);
  const after = value.slice(fragment.end).replace(/^\s*/, "");
  const word = `tag:${tag} `;
  return { value: `${before}${word}${after}`, caret: before.length + word.length };
}

const NEED_STATE: Record<NeedKind, MessageKey> = {
  decide: "search.need.decide",
  review: "search.need.review",
  confirm: "search.need.confirm",
  rescue: "search.need.rescue",
};

const DECISION_STATE: Record<DecisionLifecycle, MessageKey> = {
  open: "search.dec.open",
  defaulted: "search.dec.open",
  answered: "search.dec.answered",
  acked: "search.dec.answered",
  withdrawn: "search.dec.withdrawn",
  amended: "search.dec.amended",
};

function item(
  partial: Omit<SearchItem, "folded" | "body">,
  body: (string | undefined | null)[],
): SearchItem {
  return {
    ...partial,
    folded: fold(partial.title),
    body: fold(body.filter(Boolean).join("\n")).text,
  };
}

function threadState(thread: { status: string; needs_agent_ack: boolean }): string {
  if (thread.status === "resolved") return tx("mb.resolved");
  return thread.needs_agent_ack ? tx("mb.waiting") : tx("mb.f.open");
}

export function buildSearchIndex(snapshot: Snapshot): SearchItem[] {
  const items: SearchItem[] = [];
  const projects = snapshot.state.projects;
  const shownNeeds = activeNeeds(snapshot);
  const covered = new Set<string>();
  for (const need of shownNeeds) {
    covered.add(need.source);
    const receipt = projects[need.project]?.receipts[need.source];
    if (receipt) covered.add(receipt.ask);
  }

  for (const need of shownNeeds) {
    const project = projects[need.project];
    items.push(
      item(
        {
          key: `need:${need.id}`,
          kind: "need",
          title: needQuestion(need),
          context: [project?.summary.title ?? need.project, need.node ?? "", tx(NEED_STATE[need.kind])],
          ts: need.since,
          open: true,
          variant: need.kind,
          target: { kind: "need", id: need.id },
        },
        [need.project, project?.summary.title, need.node, needReason(need)],
      ),
    );
  }

  for (const [slug, project] of Object.entries(projects)) {
    const summary = project.summary;
    const projectTitle = summary.title || slug;
    items.push(
      item(
        {
          key: `project:${slug}`,
          kind: "project",
          title: projectTitle,
          context: [
            slug,
            summary.archived
              ? tx("search.archived")
              : summary.variance === "active"
                ? ""
                : tx(`variance.${summary.variance}` as MessageKey),
          ],
          ts: summary.last_event,
          open: !summary.archived,
          target: { kind: "project", project: slug },
        },
        [slug, summary.brief, summary.goal],
      ),
    );

    for (const feature of Object.values(project.features)) {
      items.push(
        item(
          {
            key: `step:${slug}/${feature.node}`,
            kind: "step",
            title: feature.title,
            context: [projectTitle, feature.node, PROGRESS_LABEL[feature.progress]],
            open: feature.progress === "planned" || feature.progress === "doing",
            variant: feature.progress,
            target: { kind: "step", project: slug, node: feature.node },
          },
          [feature.node, feature.milestone, feature.slice],
        ),
      );
    }

    for (const thread of Object.values(project.mail ?? {})) {
      const tags = thread.tags ?? [];
      const text = [thread.subject, ...thread.messages.map((message) => message.body)]
        .filter(Boolean)
        .join("\n")
        .slice(0, THREAD_BODY_CAP);
      items.push({
        ...item(
          {
            key: `thread:${slug}/${thread.id}`,
            kind: "thread",
            title: threadTitle(thread),
            context: [projectTitle, tags.join(" · "), threadState(thread)],
            ts: thread.updated_at,
            open: thread.status === "open",
            variant: thread.status,
            target: { kind: "thread", project: slug, threadId: thread.id },
          },
          [text, ...tags],
        ),
        ...(tags.length ? { tags } : {}),
      });
    }

    for (const decision of Object.values(project.decisions)) {
      if (covered.has(decision.id)) continue;
      const receipt = decision.effective_receipt ? project.receipts[decision.effective_receipt] : undefined;
      const chose = receipt?.chose;
      const own = chose?.id === "own" ? chose.consequence : undefined;
      const state = chose
        ? tx("search.dec.chose", { x: own ?? chose.label })
        : tx(DECISION_STATE[decision.lifecycle]);
      items.push(
        item(
          {
            key: `decision:${slug}/${decision.id}`,
            kind: "decision",
            title: decision.card.question,
            context: [projectTitle, decision.node, state],
            ts: receipt?.created_at ?? decision.default_at,
            open: decision.lifecycle === "open" || decision.lifecycle === "defaulted",
            target: { kind: "decision", project: slug, id: decision.id },
          },
          [decision.node, chose?.label, own],
        ),
      );
    }

    for (const report of project.reports ?? []) {
      const kind = tx(report.kind ? (`rep.kind.${report.kind}` as MessageKey) : "rep.kicker");
      const domain = report.domain ? tx(`rep.domain.${report.domain}` as MessageKey) : "";
      items.push(
        item(
          {
            key: `report:${slug}/${report.id}`,
            kind: "report",
            title: report.title,
            context: [projectTitle, report.node ?? "", domain ? `${kind} · ${domain}` : kind],
            ts: report.ts,
            open: true,
            target: { kind: "report", project: slug, report },
          },
          [report.summary, kind, domain, report.node],
        ),
      );
    }

    for (const delivery of Object.values(project.deliveries)) {
      if (delivery.superseded_by || covered.has(delivery.id)) continue;
      items.push(
        item(
          {
            key: `delivery:${slug}/${delivery.id}`,
            kind: "delivery",
            title: delivery.name,
            context: [projectTitle, delivery.node, reviewLabel(delivery.review)],
            open: delivery.review === "pending",
            target: { kind: "delivery", project: slug, id: delivery.id },
          },
          [delivery.node],
        ),
      );
    }
  }
  return items;
}

function titleRanges(folded: Folded, tokens: string[]): [number, number][] {
  const spans: [number, number][] = [];
  for (const token of tokens) {
    let from = folded.text.indexOf(token);
    while (from !== -1) {
      spans.push([folded.starts[from]!, folded.ends[from + token.length - 1]!]);
      from = folded.text.indexOf(token, from + token.length);
    }
  }
  spans.sort((a, b) => a[0] - b[0]);
  const merged: [number, number][] = [];
  for (const span of spans) {
    const last = merged[merged.length - 1];
    if (last && span[0] <= last[1]) last[1] = Math.max(last[1], span[1]);
    else merged.push([span[0], span[1]]);
  }
  return merged;
}

export function matchItem(item: SearchItem, tokens: string[], tags: string[] = []): SearchHit | null {
  if (tags.length) {
    if (item.kind !== "thread" || !tags.every((tag) => item.tags?.includes(tag))) return null;
    if (!tokens.length) return { item, ranges: [], score: item.open ? 0 : 1.5 };
  }
  if (!tokens.length) return null;
  let inTitle = 0;
  let titleTokens = 0;
  for (const token of tokens) {
    if (item.folded.text.includes(token)) {
      inTitle += 1;
      titleTokens += 1;
    } else if (item.tags?.some((tag) => tag.includes(token))) inTitle += 1;
    else if (!item.body.includes(token)) return null;
  }
  const rank = inTitle === tokens.length ? 0 : inTitle > 0 ? 1 : 2;
  return {
    item,
    ranges: titleTokens ? titleRanges(item.folded, tokens) : [],
    score: rank + (item.open ? 0 : 1.5),
  };
}

function compareHits(a: SearchHit, b: SearchHit): number {
  if (a.score !== b.score) return a.score - b.score;
  const at = a.item.ts ? Date.parse(a.item.ts) : Number.NEGATIVE_INFINITY;
  const bt = b.item.ts ? Date.parse(b.item.ts) : Number.NEGATIVE_INFINITY;
  if (at !== bt) return bt > at ? 1 : -1;
  return a.item.title.localeCompare(b.item.title);
}

export function runSearch(index: SearchItem[], query: string): SearchGroup[] {
  const { tokens, tags } = parseSearchQuery(query);
  if (!tokens.length && !tags.length) return [];
  const byKind = new Map<HitKind, SearchHit[]>();
  for (const entry of index) {
    const hit = matchItem(entry, tokens, tags);
    if (!hit) continue;
    const list = byKind.get(entry.kind);
    if (list) list.push(hit);
    else byKind.set(entry.kind, [hit]);
  }
  return HIT_KINDS.flatMap((kind) => {
    const hits = byKind.get(kind);
    return hits ? [{ kind, hits: hits.sort(compareHits) }] : [];
  });
}
