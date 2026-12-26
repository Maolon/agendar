import type {
  HandoffHumanAction,
  HandoffStatus,
  MailHandoffState,
  MailMessageState,
  MailThreadState,
  MailThreadStatus,
  ProjectState,
  Snapshot,
} from "../api/types";
import type { MessageKey } from "../i18n";
import { threadTitle } from "./mailbox";

export const MAIL_MAX_ARTIFACTS = 6;
export const HANDOFF_HOP_CHOICES = [2, 4, 6, 8] as const;
export const DEFAULT_HANDOFF_HOPS = 4;
export const HANDOFF_EXTENSION = 4;

export function threadLinkUrl(project: string, threadId: string): string {
  return `agendar://thread/${project}/${threadId}`;
}

export interface ThreadChoice {
  project: string;
  projectTitle: string;
  threadId: string;
  title: string;
  status: MailThreadStatus;
  updatedAt: string;
}

export interface ThreadKey {
  project: string;
  threadId: string;
}

export function sameThread(a: ThreadKey, b: ThreadKey): boolean {
  return a.project === b.project && a.threadId === b.threadId;
}

export function threadChoices(
  snapshot: Snapshot | undefined,
  options: { exclude?: ThreadKey | undefined; openOnly?: boolean } = {},
): ThreadChoice[] {
  if (!snapshot) return [];
  const choices: ThreadChoice[] = [];
  for (const project of Object.values(snapshot.state.projects)) {
    if (project.summary.archived) continue;
    for (const thread of Object.values(project.mail ?? {})) {
      if (options.openOnly && thread.status !== "open") continue;
      const key = { project: project.summary.slug, threadId: thread.id };
      if (options.exclude && sameThread(key, options.exclude)) continue;
      choices.push(choiceOf(project, thread));
    }
  }
  return choices.sort(
    (a, b) =>
      Number(a.status !== "open") - Number(b.status !== "open") ||
      Date.parse(b.updatedAt) - Date.parse(a.updatedAt) ||
      b.threadId.localeCompare(a.threadId),
  );
}

export function choiceOf(project: ProjectState, thread: MailThreadState): ThreadChoice {
  return {
    project: project.summary.slug,
    projectTitle: project.summary.title,
    threadId: thread.id,
    title: threadTitle(thread),
    status: thread.status,
    updatedAt: thread.updated_at,
  };
}

export function matchThreadChoices(choices: ThreadChoice[], query: string): ThreadChoice[] {
  const words = query.toLowerCase().replace(/^#/, "").split(/\s+/).filter(Boolean);
  if (!words.length) return choices;
  return choices.filter((choice) => {
    const hay = `${choice.title} ${choice.project} ${choice.projectTitle} ${choice.threadId}`.toLowerCase();
    return words.every((word) => hay.includes(word));
  });
}

export function liveThread(snapshot: Snapshot | undefined, project: string, threadId: string): MailThreadState | undefined {
  return snapshot?.state.projects[project]?.mail?.[threadId];
}

export interface HandoffButton {
  action: HandoffHumanAction;
  label: MessageKey;
  primary?: boolean;
}

export function handoffButtons(status: HandoffStatus): HandoffButton[] {
  switch (status) {
    case "pending_approval":
      return [
        { action: "approve", label: "xt.ho.approve", primary: true },
        { action: "decline", label: "xt.ho.decline" },
      ];
    case "budget_exhausted":
      return [
        { action: "approve", label: "xt.ho.continue", primary: true },
        { action: "stop", label: "xt.ho.stop" },
      ];
    case "waiting":
    case "accepted":
      return [{ action: "stop", label: "xt.ho.stop_chain" }];
    case "completed":
    case "declined":
    case "stopped":
      return [];
  }
}

export const HANDOFF_STATUS_LABEL: Record<HandoffStatus, MessageKey> = {
  pending_approval: "xt.hs.pending_approval",
  waiting: "xt.hs.waiting",
  accepted: "xt.hs.accepted",
  completed: "xt.hs.completed",
  declined: "xt.hs.declined",
  stopped: "xt.hs.stopped",
  budget_exhausted: "xt.hs.budget_exhausted",
};

export function handoffNeedsHuman(status: HandoffStatus): boolean {
  return status === "pending_approval" || status === "budget_exhausted";
}

export function outgoingHandoff(thread: MailThreadState | undefined, messageId: string | undefined): MailHandoffState | undefined {
  if (!thread || !messageId) return undefined;
  return thread.outgoing_handoffs?.find((handoff) => handoff.id === messageId);
}

export type ThreadTimelineItem =
  | { kind: "message"; index: number; message: MailMessageState; createdAt: string }
  | { kind: "handoff"; handoff: MailHandoffState; createdAt: string };

export function threadTimeline(thread: MailThreadState): {
  beforeRoot: MailHandoffState[];
  entries: ThreadTimelineItem[];
} {
  const rootTime = thread.messages[0]?.created_at ?? "";
  const rootMs = rootTime ? Date.parse(rootTime) : Number.NEGATIVE_INFINITY;
  const beforeRoot: MailHandoffState[] = [];
  const entries: ThreadTimelineItem[] = [];
  for (let index = 1; index < thread.messages.length; index += 1) {
    const message = thread.messages[index]!;
    entries.push({ kind: "message", index, message, createdAt: message.created_at });
  }
  for (const handoff of thread.incoming_handoffs ?? []) {
    const ms = Date.parse(handoff.created_at);
    if (rootTime && Number.isFinite(ms) && Number.isFinite(rootMs) && ms < rootMs) {
      beforeRoot.push(handoff);
    } else {
      entries.push({ kind: "handoff", handoff, createdAt: handoff.created_at });
    }
  }
  beforeRoot.sort(
    (a, b) => Date.parse(a.created_at) - Date.parse(b.created_at) || a.id.localeCompare(b.id),
  );
  entries.sort((a, b) => {
    const dt = Date.parse(a.createdAt) - Date.parse(b.createdAt);
    if (dt !== 0) return dt;
    if (a.kind !== b.kind) return a.kind === "message" ? -1 : 1;
    if (a.kind === "message" && b.kind === "message") return a.index - b.index;
    return (a as { handoff: MailHandoffState }).handoff.id.localeCompare(
      (b as { handoff: MailHandoffState }).handoff.id,
    );
  });
  return { beforeRoot, entries };
}

export function isFinalHandoffStatus(status: HandoffStatus): boolean {
  return status === "completed" || status === "declined" || status === "stopped";
}

export function threadHandoffPresence(thread: MailThreadState): "active" | "past" | null {
  const incoming = thread.incoming_handoffs ?? [];
  const outgoing = thread.outgoing_handoffs ?? [];
  if (!incoming.length && !outgoing.length) return null;
  if (
    incoming.some((h) => !isFinalHandoffStatus(h.status)) ||
    outgoing.some((h) => !isFinalHandoffStatus(h.status))
  ) {
    return "active";
  }
  return "past";
}

export function foldTimeline(
  entries: ThreadTimelineItem[],
  expanded: boolean,
  keep = 2,
): { hidden: number; shown: ThreadTimelineItem[] } {
  if (expanded || entries.length <= 3) return { hidden: 0, shown: entries };
  const split = entries.length - keep;
  const shown: ThreadTimelineItem[] = [];
  let hidden = 0;
  for (let i = 0; i < entries.length; i += 1) {
    const item = entries[i]!;
    if (i >= split || (item.kind === "handoff" && !isFinalHandoffStatus(item.handoff.status))) {
      shown.push(item);
    } else {
      hidden += 1;
    }
  }
  return { hidden, shown };
}
