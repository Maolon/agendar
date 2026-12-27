import type {
  Harness,
  HandoffStatus,
  MailArtifact,
  MailHandoffActionData,
  MailHandoffActionRequest,
  MailHandoffState,
  MailPostHandoff,
  MailPostThreadRef,
  MailThreadBacklink,
  MailThreadState,
  ProjectState,
} from "../api/types";

export const DEFAULT_HANDOFF_MAX_HOPS = 4;
export const MAX_HANDOFF_MAX_HOPS = 8;
export const HANDOFF_APPROVAL_EXTENSION = 4;
const MAX_SUMMARY = 240;
const FINAL: HandoffStatus[] = ["completed", "declined", "stopped"];

type Refusal = { refused: { code: string; message: string; field?: string } };
type Projects = Record<string, ProjectState>;

function refuse(code: string, message: string, field?: string): Refusal {
  return { refused: { code, message, ...(field ? { field } : {}) } };
}

function titleOf(thread: MailThreadState): string {
  if (thread.subject) return thread.subject;
  const line = thread.messages[0]?.body.trim().split("\n")[0]?.trim() ?? "";
  return line.length > 70 ? `${line.slice(0, 69).trimEnd()}…` : line || "Thread";
}

export interface HandoffRecord {
  status: HandoffStatus;
  updated_at: string;
  note?: string;
}

export class FixtureLinks {
  constructor(private readonly harnessLabel: (harness: Harness) => string = (harness) => harness) {}

  readonly records = new Map<string, HandoffRecord>();
  readonly budgets = new Map<string, number>();

  resolveRefs(projects: Projects | undefined, refs: MailPostThreadRef[]): MailArtifact[] | Refusal {
    const artifacts: MailArtifact[] = [];
    for (const [index, ref] of refs.entries()) {
      const thread = projects?.[ref.project]?.mail?.[ref.thread_id];
      if (!thread) return refuse("E_NOT_FOUND", "That thread was not found.", `/thread_refs/${index}/thread_id`);
      artifacts.push({ kind: "thread_ref", project: ref.project, thread_id: ref.thread_id, title: titleOf(thread) });
    }
    return artifacts;
  }

  resolveHandoff(
    projects: Projects | undefined,
    from: { project: string; thread?: string | undefined },
    spec: MailPostHandoff,
  ): MailArtifact | Refusal {
    const target = projects?.[spec.to_project]?.mail?.[spec.to_thread];
    if (!target) return refuse("E_NOT_FOUND", "The handoff's thread was not found.", "/handoff/to_thread");
    if (target.status !== "open") return refuse("E_VALIDATION", "A handoff goes to an open thread.", "/handoff/to_thread");
    if (spec.to_project === from.project && spec.to_thread === from.thread) {
      return refuse("E_VALIDATION", "A thread cannot hand work to itself.", "/handoff/to_thread");
    }
    if (spec.max_hops !== undefined && (spec.max_hops < 1 || spec.max_hops > MAX_HANDOFF_MAX_HOPS)) {
      return refuse("E_VALIDATION", `max_hops is a number from 1 to ${MAX_HANDOFF_MAX_HOPS}.`, "/handoff/max_hops");
    }
    return {
      kind: "handoff",
      to_project: spec.to_project,
      to_thread: spec.to_thread,
      ...(spec.in_reply_to ? { in_reply_to: spec.in_reply_to } : {}),
      ...(spec.max_hops !== undefined ? { max_hops: spec.max_hops } : {}),
      ...(spec.target_session ? { target_session: spec.target_session } : {}),
    };
  }

  act(projects: Projects, request: MailHandoffActionRequest, eventId: () => string, now: string): MailHandoffActionData | Refusal {
    if (!["approve", "decline", "stop"].includes(request.action)) {
      return refuse("E_VALIDATION", "action is approve, decline or stop.", "/action");
    }
    if (request.max_hops !== undefined && (request.max_hops < 1 || request.max_hops > MAX_HANDOFF_MAX_HOPS)) {
      return refuse("E_VALIDATION", "max_hops is a number from 1 to 8.", "/max_hops");
    }
    const all = this.fold(projects);
    const handoff = all.find((item) => item.id === request.handoff_id);
    if (!handoff) return refuse("E_NOT_FOUND", "That handoff was not found.", "/handoff_id");
    if (handoff.from_project !== request.project && handoff.to_project !== request.project) {
      return refuse("E_VALIDATION", "Act on a handoff from its source or its target project.", "/project");
    }
    const note = request.note?.trim() ? { note: request.note.trim() } : {};
    const done = (already: boolean): MailHandoffActionData => ({
      already,
      event_id: already ? null : eventId(),
      handoff_id: request.handoff_id,
      action: request.action,
    });
    switch (request.action) {
      case "approve": {
        if (handoff.status !== "pending_approval" && handoff.status !== "budget_exhausted") return done(true);
        if (handoff.status === "budget_exhausted" || request.max_hops !== undefined) {
          const next = request.max_hops ?? Math.min(MAX_HANDOFF_MAX_HOPS, handoff.max_hops + HANDOFF_APPROVAL_EXTENSION);
          this.budgets.set(handoff.chain_id, Math.max(next, handoff.hop));
        }
        this.records.set(handoff.id, { status: "waiting", updated_at: now, ...note });
        return done(false);
      }
      case "decline":
        if (FINAL.includes(handoff.status)) return done(true);
        this.records.set(handoff.id, { status: "declined", updated_at: now, ...note });
        return done(false);
      case "stop": {
        const live = all.filter((item) => item.chain_id === handoff.chain_id && !FINAL.includes(item.status));
        if (!live.length) return done(true);
        for (const item of live) this.records.set(item.id, { status: "stopped", updated_at: now, ...note });
        return done(false);
      }
    }
  }

  fold(projects: Projects): MailHandoffState[] {
    const sent: { project: ProjectState; thread: MailThreadState; artifact: Extract<MailArtifact, { kind: "handoff" }>; id: string; at: string; human: boolean; label: string; session?: string; summary: string }[] = [];
    for (const project of Object.values(projects)) {
      for (const thread of Object.values(project.mail ?? {})) {
        for (const message of thread.messages) {
          for (const artifact of message.artifacts ?? []) {
            if (artifact.kind !== "handoff") continue;
            const human = message.author.role === "human";
            sent.push({
              project,
              thread,
              artifact,
              id: message.id,
              at: message.created_at,
              human,
              label: message.author.role === "human" ? "You" : this.harnessLabel(message.author.agent.harness),
              ...(message.author.role === "agent" ? { session: message.author.agent.session } : {}),
              summary: message.body.replace(/\s+/g, " ").trim().slice(0, MAX_SUMMARY),
            });
          }
        }
      }
    }
    sent.sort((a, b) => a.at.localeCompare(b.at) || a.id.localeCompare(b.id));
    const byId = new Map<string, MailHandoffState>();
    const answered = new Set(sent.flatMap((item) => (item.artifact.in_reply_to ? [item.artifact.in_reply_to] : [])));
    for (const item of sent) {
      const parent = item.artifact.in_reply_to ? byId.get(item.artifact.in_reply_to) : undefined;
      const chain = parent?.chain_id ?? item.id;
      const hop = parent ? parent.hop + 1 : 1;
      const asked = parent ? parent.max_hops : (item.artifact.max_hops ?? DEFAULT_HANDOFF_MAX_HOPS);
      const maxHops = this.budgets.get(chain) ?? asked;
      const target = projects[item.artifact.to_project];
      const targetThread = target?.mail?.[item.artifact.to_thread];
      const record = this.records.get(item.id);
      const sentStatus: HandoffStatus = hop > maxHops ? "budget_exhausted" : item.human ? "waiting" : parent ? "waiting" : "pending_approval";
      const status: HandoffStatus = record?.status ?? (answered.has(item.id) ? "completed" : sentStatus);
      byId.set(item.id, {
        id: item.id,
        chain_id: chain,
        hop,
        max_hops: maxHops,
        from_project: item.project.summary.slug,
        from_project_title: item.project.summary.title,
        from_thread: item.thread.id,
        from_thread_title: titleOf(item.thread),
        to_project: item.artifact.to_project,
        to_project_title: target?.summary.title ?? item.artifact.to_project,
        to_thread: item.artifact.to_thread,
        to_thread_title: targetThread ? titleOf(targetThread) : item.artifact.to_thread,
        ...(item.artifact.in_reply_to ? { in_reply_to: item.artifact.in_reply_to } : {}),
        from_human: item.human,
        author_label: item.label,
        ...(item.session ? { from_session: item.session } : {}),
        ...(item.artifact.target_session ? { target_session: item.artifact.target_session } : {}),
        summary: item.summary,
        created_at: item.at,
        status,
        updated_at: record?.updated_at ?? item.at,
        ...(record?.note ? { note: record.note } : {}),
      });
    }
    return [...byId.values()];
  }

  link(projects: Projects): void {
    const threads = Object.values(projects).flatMap((project) =>
      Object.values(project.mail ?? {}).map((thread) => ({ project, thread })),
    );
    for (const { thread } of threads) {
      delete thread.referenced_by;
      delete thread.incoming_handoffs;
      delete thread.outgoing_handoffs;
      delete thread.needs_peer_handoff;
      delete thread.has_pending_handoff_approval;
    }
    const backlinks = new Map<string, Map<string, MailThreadBacklink>>();
    for (const { project, thread } of threads) {
      for (const message of thread.messages) {
        for (const artifact of message.artifacts ?? []) {
          if (artifact.kind !== "thread_ref") continue;
          const key = `${artifact.project}/${artifact.thread_id}`;
          if (artifact.project === project.summary.slug && artifact.thread_id === thread.id) continue;
          const into = backlinks.get(key) ?? new Map<string, MailThreadBacklink>();
          into.set(`${project.summary.slug}/${thread.id}`, {
            project: project.summary.slug,
            project_title: project.summary.title,
            thread_id: thread.id,
            message_id: message.id,
            title: titleOf(thread),
            status: thread.status,
            created_at: message.created_at,
            by_human: message.author.role === "human",
          });
          backlinks.set(key, into);
        }
      }
    }
    for (const [key, links] of backlinks) {
      const [slug, id] = key.split("/");
      const target = projects[slug!]?.mail?.[id!];
      if (!target) continue;
      target.referenced_by = [...links.values()].sort((a, b) => a.created_at.localeCompare(b.created_at));
    }
    for (const handoff of this.fold(projects)) {
      const source = projects[handoff.from_project]?.mail?.[handoff.from_thread];
      const target = projects[handoff.to_project]?.mail?.[handoff.to_thread];
      if (source) (source.outgoing_handoffs ??= []).push(handoff);
      if (target) (target.incoming_handoffs ??= []).push(handoff);
    }
    for (const { thread } of threads) {
      if (thread.status !== "open") continue;
      if (thread.incoming_handoffs?.some((item) => item.status === "waiting")) thread.needs_peer_handoff = true;
      if (thread.outgoing_handoffs?.some((item) => item.status === "pending_approval" || item.status === "budget_exhausted")) {
        thread.has_pending_handoff_approval = true;
      }
    }
  }
}
