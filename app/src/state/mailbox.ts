import { createContext, useContext } from "react";
import type {
  MailAuthor,
  MailImageExt,
  MailMessageState,
  MailThreadState,
  ProjectState,
  Snapshot,
} from "../api/types";
import { harnessLabel } from "../components/NowCards";
import { tx } from "../i18n";
import { matchesTag } from "./tags";
import type { InboxSelection } from "./ui";

export { matchesTag, normalizeTag, MAX_MAIL_TAGS } from "./tags";

export const MAIL_MAX_IMAGES = 6;
export const MAIL_MAX_IMAGE_BYTES = 10 * 1024 * 1024;
export const MAIL_MAX_BODY = 4000;

export const QUICK_REACTIONS = ["👍", "👀", "✅"] as const;

export type MailFilter = "open" | "waiting" | "resolved" | "all" | "archived";
export const MAIL_FILTERS: MailFilter[] = ["open", "waiting", "resolved", "all", "archived"];

export interface ThreadRow {
  project: ProjectState;
  thread: MailThreadState;
}

export type OpenInbox = (target?: Omit<InboxSelection, "kind">) => void;
export const InboxNavContext = createContext<OpenInbox | null>(null);
export function useOpenInbox(): OpenInbox | null {
  return useContext(InboxNavContext);
}

export function inboxProjects(snapshot: Snapshot, scope?: string): ProjectState[] {
  if (scope) {
    const project = snapshot.state.projects[scope];
    return project ? [project] : [];
  }
  return Object.values(snapshot.state.projects)
    .filter((project) => !project.summary.archived)
    .sort((a, b) => a.summary.title.localeCompare(b.summary.title));
}

export function matchesFilter(thread: MailThreadState, filter: MailFilter): boolean {
  if (filter === "archived") return thread.archived === true;
  if (thread.archived) return false;
  switch (filter) {
    case "open":
      return thread.status === "open";
    case "waiting":
      return thread.needs_agent_ack;
    case "resolved":
      return thread.status === "resolved";
    case "all":
      return true;
  }
}

export function threadRows(projects: ProjectState[], filter: MailFilter, tag?: string): ThreadRow[] {
  return projects
    .flatMap((project) => Object.values(project.mail ?? {}).map((thread) => ({ project, thread })))
    .filter((row) => matchesFilter(row.thread, filter) && matchesTag(row.thread, tag))
    .sort((a, b) => Date.parse(b.thread.updated_at) - Date.parse(a.thread.updated_at) || b.thread.id.localeCompare(a.thread.id));
}

export function findThread(
  snapshot: Snapshot,
  threadId: string | undefined,
  scope?: string,
): ThreadRow | undefined {
  if (!threadId) return undefined;
  const projects = scope ? inboxProjects(snapshot, scope) : Object.values(snapshot.state.projects);
  for (const project of projects) {
    const thread = project.mail?.[threadId];
    if (thread) return { project, thread };
  }
  return undefined;
}

export interface InboxCounts {
  open: number;
  unread: number;
  unacked: number;
  acked: boolean;
}

export function inboxCounts(projects: ProjectState[]): InboxCounts {
  let open = 0;
  let unread = 0;
  let unacked = 0;
  let acked = false;
  for (const project of projects) {
    open += project.summary.mail_open ?? 0;
    unread += project.summary.mail_unread_replies ?? 0;
    unacked += project.summary.mail_unacked ?? 0;
    if (!acked) {
      acked = Object.values(project.mail ?? {}).some(
        (thread) => thread.status === "open" && (thread.acked_by?.length ?? 0) > 0,
      );
    }
  }
  return { open, unread, unacked, acked };
}

export function threadTitle(thread: MailThreadState): string {
  if (thread.subject) return thread.subject;
  const body = thread.messages[0]?.body.trim().split("\n")[0]?.trim() ?? "";
  if (!body) return tx("mb.thread");
  return body.length > 70 ? `${body.slice(0, 69).trimEnd()}…` : body;
}

export function threadOriginator(thread: MailThreadState): string | undefined {
  const root = thread.messages[0];
  return root?.author.role === "agent" ? harnessLabel(root.author.agent.harness) : undefined;
}

export function authorLabel(author: MailAuthor): string {
  return author.role === "human" ? tx("mb.you") : harnessLabel(author.agent.harness);
}

export function sameAuthor(a: MailAuthor, b: MailAuthor): boolean {
  if (a.role === "human" || b.role === "human") return a.role === b.role;
  return a.agent.session === b.agent.session;
}

export interface ReactionGroup {
  emoji: string;
  count: number;
  who: string[];
  mine: boolean;
  agent: boolean;
}

export function groupReactions(message: MailMessageState): ReactionGroup[] {
  const groups: ReactionGroup[] = [];
  for (const reaction of message.reactions ?? []) {
    let group = groups.find((item) => item.emoji === reaction.emoji);
    if (!group) {
      group = { emoji: reaction.emoji, count: 0, who: [], mine: false, agent: false };
      groups.push(group);
    }
    group.count += 1;
    group.who.push(authorLabel(reaction.actor));
    if (reaction.actor.role === "human") group.mine = true;
    else group.agent = true;
  }
  return groups;
}

const EXT_BY_MIME: Record<string, MailImageExt> = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/jpg": "jpg",
  "image/webp": "webp",
};

export function extForMime(mime: string): MailImageExt | null {
  return EXT_BY_MIME[mime.toLowerCase()] ?? null;
}

export function stripDataUrl(dataUrl: string): string {
  const marker = ";base64,";
  const at = dataUrl.indexOf(marker);
  return at >= 0 ? dataUrl.slice(at + marker.length) : dataUrl;
}

export function decodedSize(dataUrl: string): number {
  const payload = stripDataUrl(dataUrl).replace(/=+$/, "");
  return Math.floor((payload.length * 3) / 4);
}

export function readAsDataUrl(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(typeof reader.result === "string" ? reader.result : "");
    reader.onerror = () => reject(reader.error ?? new Error(tx("mb.read_failed")));
    reader.readAsDataURL(file);
  });
}

export function imageFiles(list: FileList | DataTransferItemList | File[] | null | undefined): File[] {
  if (!list) return [];
  const files: File[] = [];
  for (const entry of Array.from(list as ArrayLike<File | DataTransferItem>)) {
    if (entry instanceof File) {
      if (entry.type.startsWith("image/")) files.push(entry);
      continue;
    }
    if (entry.kind === "file" && entry.type.startsWith("image/")) {
      const file = entry.getAsFile();
      if (file) files.push(file);
    }
  }
  return files;
}

export function channelThreads(project: ProjectState | undefined, filter: MailFilter, tag?: string): MailThreadState[] {
  return Object.values(project?.mail ?? {})
    .filter((thread) => matchesFilter(thread, filter) && matchesTag(thread, tag))
    .sort((a, b) => Date.parse(b.updated_at) - Date.parse(a.updated_at) || b.id.localeCompare(a.id));
}

function localDay(value: string): string {
  const date = new Date(Date.parse(value));
  return `${date.getFullYear()}-${date.getMonth() + 1}-${date.getDate()}`;
}

export function byDay(threads: MailThreadState[]): { day: string; at: string; threads: MailThreadState[] }[] {
  const days: { day: string; at: string; threads: MailThreadState[] }[] = [];
  for (const thread of threads) {
    const at = thread.updated_at || thread.created_at;
    const day = localDay(at);
    const last = days.at(-1);
    if (last?.day === day) last.threads.push(thread);
    else days.push({ day, at, threads: [thread] });
  }
  return days;
}

export function dayLabel(value: string, anchor: string): string {
  const day = new Date(Date.parse(value));
  const now = new Date(Date.parse(anchor));
  if (localDay(value) === localDay(anchor)) return tx("mb.today");
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (day.toDateString() === yesterday.toDateString()) return tx("mb.yesterday");
  return new Intl.DateTimeFormat(undefined, {
    month: "short",
    day: "numeric",
    ...(day.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
  }).format(day);
}

export function replyAuthors(thread: MailThreadState): MailAuthor[] {
  const authors: MailAuthor[] = [];
  for (const message of thread.messages.slice(1).reverse()) {
    if (!authors.some((author) => sameAuthor(author, message.author))) authors.push(message.author);
    if (authors.length === 3) break;
  }
  return authors;
}

export function authorInitial(author: MailAuthor): string {
  return Array.from(authorLabel(author))[0]?.toUpperCase() ?? "?";
}

export function repliesLabel(n: number): string {
  return n === 1 ? tx("mb.reply_one") : tx("mb.replies_count", { n });
}

export function firstUnreadIndex(thread: MailThreadState): number {
  if (!thread.needs_human_read) return -1;
  if (thread.first_unread_message_id !== undefined) {
    const at = thread.messages.findIndex((message) => message.id === thread.first_unread_message_id);
    if (at >= 0) return at;
  }
  let seen = thread.messages.length - 1;
  while (seen >= 0) {
    const message = thread.messages[seen]!;
    if (message.author.role === "human" || message.reactions?.some((reaction) => reaction.actor.role === "human")) break;
    seen -= 1;
  }
  return seen + 1 < thread.messages.length ? seen + 1 : -1;
}

export function newLineAt(thread: MailThreadState, rendered: number[], from = firstUnreadIndex(thread)): number {
  if (from < 0) return -1;
  return rendered.find((index) => index >= from) ?? -1;
}
