import type {
  AnnotationBatchView,
  AnnotationItemView,
  AnnotationReplyView,
  BlobRef,
  Harness,
  HostId,
  MailAckSummary,
  MailArtifact,
  MailAttachment,
  MailAuthor,
  MailEditData,
  MailEditRequest,
  MailHandoffActionData,
  MailHandoffActionRequest,
  MailImageUpload,
  MailMarkReadData,
  MailMarkReadRequest,
  MailMessageState,
  MailPostData,
  MailPostRequest,
  MailReactRequest,
  MailArchiveData,
  MailArchiveRequest,
  MailDeleteData,
  MailDeleteRequest,
  MailSetStatusData,
  MailMergeTagsData,
  MailMergeTagsRequest,
  MailSetStatusRequest,
  MailSetTagsData,
  MailSetTagsRequest,
  MailThreadState,
  ProjectState,
  ReportAnnotationsView,
} from "../api/types";
import { FixtureLinks } from "./fixtureLinks";
import { countTags, MAX_MAIL_TAGS, MAX_MAIL_TAG_CHARS, normalizeTag, normalizeTagSlug, orderTags } from "../state/tags";

export interface MailRefusal {
  refused: { code: string; message: string; field?: string };
}

export type MailResult<T> = T | MailRefusal;

export function isRefusal<T>(result: MailResult<T>): result is MailRefusal {
  return typeof result === "object" && result !== null && "refused" in result;
}

const HUMAN: MailAuthor = { role: "human" };

const HARNESS_LABEL: Record<Harness, string> = {
  claude_code: "Claude Code",
  codex: "Codex",
  pi: "pi",
  herdr: "Herdr",
  opencode: "opencode",
  cursor: "Cursor",
  dsh: "dsh",
  agy: "Antigravity",
  gemini: "Gemini CLI",
  generic: "Agent",
};
const MAX_IMAGES = 6;
const MAX_MERGE_FROM = 8;
const MAX_BODY = 4000;
const MAX_SUBJECT = 120;
const MAX_ANNOTATIONS = 20;

function refuse(code: string, message: string, field?: string): MailRefusal {
  return { refused: { code, message, ...(field ? { field } : {}) } };
}

function authorKey(author: MailAuthor): string {
  return author.role === "human" ? "human" : author.agent.session;
}

function fakeSha(text: string): string {
  let hash = 0x811c9dc5;
  for (let index = 0; index < text.length; index += 1) {
    hash = Math.imul(hash ^ text.charCodeAt(index), 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0").repeat(8);
}

function decodedBytes(data: string): number {
  const payload = data.includes(";base64,") ? data.slice(data.indexOf(";base64,") + 8) : data;
  const trimmed = payload.replace(/=+$/, "");
  return Math.floor((trimmed.length * 3) / 4);
}

export class FixtureMailbox {
  private counter = 0;
  private readonly rawTags = new Map<string, string[]>();
  private readonly replays = new Map<string, { command: string; payload: string; data: unknown }>();
  readonly links = new FixtureLinks((harness) => HARNESS_LABEL[harness]);

  constructor(
    private readonly nextId: (n: number) => string,
    private readonly now: () => string = () => new Date().toISOString(),
  ) {}

  post(
    project: ProjectState | undefined,
    request: MailPostRequest,
    projects?: Record<string, ProjectState>,
  ): MailResult<MailPostData> {
    return this.journaled("mail_post", request, () => {
      if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
      const mail = (project.mail ??= {});
      if (request.thread_id !== undefined) {
        if (!mail[request.thread_id]) return refuse("E_NOT_FOUND", "That thread was not found.", "/thread_id");
        if (request.subject !== undefined || request.node !== undefined || request.target_session !== undefined) {
          return refuse("E_VALIDATION", "A reply carries only its text and images.", "/subject");
        }
      }
      if (request.node !== undefined && !project.features[request.node]) {
        return refuse("E_NOT_FOUND", `Feature ${request.node} was not found.`, "/node");
      }
      if (request.subject !== undefined && (!request.subject.trim() || request.subject.trim().length > MAX_SUBJECT)) {
        return refuse("E_VALIDATION", `A subject is 1..=${MAX_SUBJECT} characters.`, "/subject");
      }
      const attachments = this.upload(project, request.images ?? [], "/images");
      if (isRefusal(attachments)) return attachments;
      const artifacts = this.resolveArtifacts(project, request.report_ids ?? [], request.ask_ids ?? []);
      if (isRefusal(artifacts)) return artifacts;
      for (const file of request.files ?? []) {
        const bytes = decodedBytes(file.data_base64);
        if (!bytes || bytes > 50 * 1024 * 1024) return refuse("E_VALIDATION", "Invalid file size.", "/files");
        const host = Object.keys(project.summary.host_as_of)[0] ?? "h-01j00000000000000000000000";
        artifacts.push({ kind: "file", name: file.name, blob: { host, bytes, ext: "bin", sha256: fakeSha(file.data_base64) } });
      }
      if (request.annotations) {
        const { doc, report_id, items } = request.annotations;
        if (!items.length || items.length > MAX_ANNOTATIONS) {
          return refuse("E_VALIDATION", `An annotations artifact carries 1 to ${MAX_ANNOTATIONS} annotations.`, "/annotations");
        }
        if (artifacts.length + 1 > MAX_IMAGES) {
          return refuse("E_VALIDATION", `A message carries at most ${MAX_IMAGES} artifacts.`, "/report_ids");
        }
        artifacts.push({ kind: "annotations", doc, ...(report_id ? { report_id } : {}), items });
      }
      const refs = this.links.resolveRefs(projects, request.thread_refs ?? []);
      if (isRefusal(refs)) return refs;
      artifacts.push(...refs);
      if (request.handoff) {
        const handoff = this.links.resolveHandoff(
          projects,
          { project: project.summary.slug, thread: request.thread_id },
          request.handoff,
        );
        if (isRefusal(handoff)) return handoff;
        artifacts.push(handoff);
      }
      if (artifacts.length > MAX_IMAGES) {
        return refuse("E_VALIDATION", `A message carries at most ${MAX_IMAGES} artifacts.`, "/thread_refs");
      }
      const body = this.checkBody(request.body, attachments.length > 0 || artifacts.length > 0);
      if (body) return body;
      const at = this.now();
      const id = this.id();
      const message: MailMessageState = {
        id,
        author: HUMAN,
        body: request.body,
        ...(attachments.length ? { attachments } : {}),
        ...(artifacts.length ? { artifacts } : {}),
        created_at: at,
      };
      const threadId = request.thread_id ?? id;
      const thread = mail[threadId];
      if (thread) {
        thread.messages.push(message);
        thread.status = "open";
        thread.updated_at = at;
      } else {
        mail[threadId] = {
          id: threadId,
          ...(request.subject !== undefined ? { subject: request.subject.trim() } : {}),
          ...(request.node !== undefined ? { node: request.node } : {}),
          ...(request.target_session !== undefined ? { target_session: request.target_session } : {}),
          status: "open",
          created_at: at,
          updated_at: at,
          messages: [message],
          needs_agent_ack: false,
          needs_human_read: false,
        };
      }
      settle(project);
      if (projects) this.links.link(projects);
      return {
        thread_id: threadId,
        message_id: id,
        attachments,
        ...(artifacts.length ? { artifacts } : {}),
      };
    });
  }

  handoffAction(projects: Record<string, ProjectState>, request: MailHandoffActionRequest): MailResult<MailHandoffActionData> {
    return this.journaled("mail_handoff_action", request, () => {
      if (!projects[request.project]) return refuse("E_NOT_FOUND", "That project is not projected.", "/project");
      const result = this.links.act(projects, request, () => this.id(), this.now());
      if (!isRefusal(result) && !result.already) this.links.link(projects);
      return result;
    });
  }

  edit(project: ProjectState | undefined, request: MailEditRequest): MailResult<MailEditData> {
    return this.journaled("mail_edit", request, () => {
      const found = locate(project, request.thread_id, request.message_id);
      if (isRefusal(found)) return found;
      const [owner, thread, message] = found;
      if (message.author.role !== "human") {
        return refuse("E_VALIDATION", "You can edit only your own messages.", "/message_id");
      }
      const changes =
        request.replace_attachments === true ||
        request.keep_attachments !== undefined ||
        (request.new_images?.length ?? 0) > 0;
      let attachments: MailAttachment[] | undefined;
      if (changes) {
        const current = message.attachments ?? [];
        const kept: MailAttachment[] = [];
        for (const [index, blob] of (request.keep_attachments ?? []).entries()) {
          const match = current.find((attachment) => attachment.blob.sha256 === blob.sha256 && attachment.blob.ext === blob.ext);
          if (!match) {
            return refuse("E_VALIDATION", "Only an image the message already carries can be kept.", `/keep_attachments/${index}`);
          }
          kept.push(match);
        }
        if (kept.length + (request.new_images?.length ?? 0) > MAX_IMAGES) {
          return refuse("E_VALIDATION", `A message carries at most ${MAX_IMAGES} images.`, "/new_images");
        }
        const added = this.upload(owner, request.new_images ?? [], "/new_images");
        if (isRefusal(added)) return added;
        attachments = [...kept, ...added];
      }
      let artifacts: MailArtifact[] | undefined;
      if (request.replace_artifacts === true || request.report_ids !== undefined || request.ask_ids !== undefined) {
        const resolved = this.resolveArtifacts(owner, request.report_ids ?? [], request.ask_ids ?? []);
        if (isRefusal(resolved)) return resolved;
        artifacts = resolved;
      }
      const body = this.checkBody(
        request.body,
        (attachments ?? message.attachments ?? []).length > 0 || (artifacts ?? message.artifacts ?? []).length > 0,
      );
      if (body) return body;
      const at = this.now();
      message.body = request.body;
      if (attachments) {
        if (attachments.length) message.attachments = attachments;
        else delete message.attachments;
      }
      if (artifacts) {
        if (artifacts.length) message.artifacts = artifacts;
        else delete message.artifacts;
      }
      message.edited_at = at;
      thread.updated_at = at;
      settle(owner);
      return {
        event_id: this.id(),
        ...(attachments ? { attachments } : {}),
        ...(artifacts ? { artifacts } : {}),
      };
    });
  }

  private resolveArtifacts(project: ProjectState, reportIds: string[], askIds: string[]): MailResult<MailArtifact[]> {
    if (reportIds.length + askIds.length > MAX_IMAGES) {
      return refuse("E_VALIDATION", `A message carries at most ${MAX_IMAGES} artifacts.`, "/report_ids");
    }
    const reports = project.reports ?? [];
    const artifacts: MailArtifact[] = [];
    for (const [index, id] of reportIds.entries()) {
      const report = reports.find((item) => item.id === id);
      if (!report) {
        return refuse("E_NOT_FOUND", `Report ${id} was not found.`, `/report_ids/${index}`);
      }
      artifacts.push({
        kind: "report",
        report_id: report.id,
        title: report.title,
        ...(report.summary.trim() ? { summary: report.summary } : {}),
        ...(report.kind ? { report_kind: report.kind } : {}),
        ...(report.domain ? { domain: report.domain } : {}),
        blob: report.report,
      });
    }
    for (const [index, id] of askIds.entries()) {
      const decision = project.decisions[id];
      if (!decision) {
        return refuse("E_NOT_FOUND", `Decision ${id} was not found.`, `/ask_ids/${index}`);
      }
      artifacts.push({ kind: "decision", ask_id: decision.id, question: decision.card.question });
    }
    return artifacts;
  }

  react(project: ProjectState | undefined, request: MailReactRequest): MailResult<{ event_id: string }> {
    return this.journaled("mail_react", request, () => {
      const found = locate(project, request.thread_id, request.message_id);
      if (isRefusal(found)) return found;
      const [owner, thread, message] = found;
      const emoji = request.emoji;
      if (!emoji || /\s/.test(emoji) || new TextEncoder().encode(emoji).length > 16) {
        return refuse("E_VALIDATION", "A reaction is one emoji of at most 16 bytes.", "/emoji");
      }
      const at = this.now();
      const reactions = message.reactions ?? [];
      const index = reactions.findIndex((reaction) => reaction.emoji === emoji && authorKey(reaction.actor) === "human");
      if (request.remove === true && index >= 0) reactions.splice(index, 1);
      if (request.remove !== true && index < 0) reactions.push({ emoji, actor: HUMAN, at });
      if (reactions.length) message.reactions = reactions;
      else delete message.reactions;
      thread.updated_at = at;
      settle(owner);
      return { event_id: this.id() };
    });
  }

  setStatus(project: ProjectState | undefined, request: MailSetStatusRequest): MailResult<MailSetStatusData> {
    return this.journaled("mail_set_status", request, () => {
      if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
      const thread = project.mail?.[request.thread_id];
      if (!thread) return refuse("E_NOT_FOUND", "That thread was not found.", "/thread_id");
      if (request.status !== "open" && request.status !== "resolved") {
        return refuse("E_VALIDATION", "status is open or resolved.", "/status");
      }
      thread.status = request.status;
      thread.updated_at = this.now();
      settle(project);
      return { event_id: this.id(), status: request.status };
    });
  }

  archive(project: ProjectState | undefined, request: MailArchiveRequest): MailResult<MailArchiveData> {
    return this.journaled("mail_archive", request, () => {
      if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
      const thread = project.mail?.[request.thread_id];
      if (!thread) return refuse("E_NOT_FOUND", "That thread was not found.", "/thread_id");
      if (Boolean(thread.archived) === request.archived) return { event_id: null, archived: request.archived };
      if (request.archived) thread.archived = true;
      else delete thread.archived;
      settle(project);
      return { event_id: this.id(), archived: request.archived };
    });
  }

  remove(project: ProjectState | undefined, request: MailDeleteRequest): MailResult<MailDeleteData> {
    return this.journaled("mail_delete", request, () => {
      if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
      const thread = project.mail?.[request.thread_id];
      if (!thread) return refuse("E_NOT_FOUND", "That thread was not found.", "/thread_id");
      if (!thread.archived) return refuse("E_VALIDATION", "Archive the thread before deleting it.", "/thread_id");
      delete project.mail![request.thread_id];
      settle(project);
      return { event_id: this.id() };
    });
  }

  markRead(project: ProjectState | undefined, request: MailMarkReadRequest): MailResult<MailMarkReadData> {
    return this.journaled("mail_mark_read", request, () => {
      if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
      const thread = project.mail?.[request.thread_id];
      if (!thread) return refuse("E_NOT_FOUND", "That thread was not found.", "/thread_id");
      const upTo = request.read_up_to ?? thread.messages[thread.messages.length - 1]?.id;
      const at = thread.messages.findIndex((message) => message.id === upTo);
      if (upTo === undefined || at < 0) return refuse("E_NOT_FOUND", "That message was not found.", "/read_up_to");
      const read = thread.messages.findIndex((message) => message.id === thread.human_read_up_to);
      if (read >= at) return { event_id: null, already: true };
      thread.human_read_up_to = upTo;
      thread.human_read_at = this.now();
      settle(project);
      return { event_id: this.id(), already: false };
    });
  }

  setTags(project: ProjectState | undefined, request: MailSetTagsRequest): MailResult<MailSetTagsData> {
    return this.journaled("mail_set_tags", request, () => {
      if (!Array.isArray(request.tags)) return refuse("E_VALIDATION", "Expected a list of tags.", "/tags");
      const tags = normalizeSet(request.tags, "/tags");
      if (isRefusal(tags)) return tags;
      if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
      const thread = project.mail?.[request.thread_id];
      if (!thread) return refuse("E_NOT_FOUND", "That thread was not found.", "/thread_id");
      const resolved = resolveTags(project.mail_tag_aliases, tags);
      if (thread.tags_by === "human" && same(thread.tags ?? [], resolved)) return { event_id: null, already: true };
      this.rawTags.set(`${project.summary.slug}/${thread.id}`, tags);
      if (resolved.length) thread.tags = resolved;
      else delete thread.tags;
      thread.tags_by = "human";
      thread.tagged_at = this.now();
      settle(project);
      return { event_id: this.id(), already: false };
    });
  }

  mergeTags(project: ProjectState | undefined, request: MailMergeTagsRequest): MailResult<MailMergeTagsData> {
    return this.journaled("mail_merge_tags", request, () => {
      const toSlug = normalizeTagSlug(request.to ?? "");
      if (toSlug === null) return refuse("E_VALIDATION", tagFormat(request.to ?? ""), "/to");
      if (!Array.isArray(request.from)) return refuse("E_VALIDATION", "Expected a list of tags.", "/from");
      const sources: string[] = [];
      for (const raw of request.from) {
        const tag = normalizeTagSlug(raw);
        if (tag === null) return refuse("E_VALIDATION", tagFormat(raw), "/from");
        if (!sources.includes(tag)) sources.push(tag);
      }
      if (!sources.length || sources.length > MAX_MERGE_FROM) {
        return refuse("E_VALIDATION", `A merge folds 1 to ${MAX_MERGE_FROM} tags.`, "/from");
      }
      const undo = sources.length === 1 && sources[0] === toSlug;
      const to = undo ? toSlug : (normalizeTag(toSlug) ?? toSlug);
      if (!undo && sources.includes(to)) {
        return refuse("E_VALIDATION", `\`${to}\` is the merge target; leave it out of \`from\`.`, "/from");
      }
      if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
      const aliases = { ...(project.mail_tag_aliases ?? {}) };
      const target = aliases[to] ?? to;
      if (!undo && sources.includes(target)) {
        return refuse("E_USAGE", `\`${to}\` already reads as \`${target}\`: this merge would close a cycle.`, "/to");
      }
      const already = undo ? !(to in aliases) : sources.every((tag) => (aliases[tag] ?? tag) === target);
      if (already) return { from: sources, to, event_id: null, already: true };
      if (undo) delete aliases[to];
      else {
        for (const [from, into] of Object.entries(aliases)) if (sources.includes(into)) aliases[from] = target;
        for (const tag of sources) aliases[tag] = target;
      }
      if (Object.keys(aliases).length) project.mail_tag_aliases = aliases;
      else delete project.mail_tag_aliases;
      for (const thread of Object.values(project.mail ?? {})) {
        const raw = this.rawTags.get(`${project.summary.slug}/${thread.id}`) ?? thread.tags ?? [];
        this.rawTags.set(`${project.summary.slug}/${thread.id}`, raw);
        const tags = resolveTags(project.mail_tag_aliases, raw);
        if (tags.length) thread.tags = tags;
        else delete thread.tags;
      }
      settle(project);
      return { from: sources, to, event_id: this.id(), already: false };
    });
  }

  private id(): string {
    this.counter += 1;
    return this.nextId(9_000 + this.counter);
  }

  private checkBody(body: string, hasImages: boolean): MailRefusal | null {
    if (!body.trim() && !hasImages) return refuse("E_VALIDATION", "A message needs text or at least one image.", "/body");
    if (body.trim().length > MAX_BODY) return refuse("E_VALIDATION", `A message is at most ${MAX_BODY} characters.`, "/body");
    return null;
  }

  private upload(project: ProjectState, images: MailImageUpload[], field: string): MailResult<MailAttachment[]> {
    if (images.length > MAX_IMAGES) return refuse("E_VALIDATION", `A message carries at most ${MAX_IMAGES} images.`, field);
    const host: HostId = Object.keys(project.summary.host_as_of)[0] ?? "h-01j00000000000000000000000";
    const attachments: MailAttachment[] = [];
    for (const [index, image] of images.entries()) {
      if (!["png", "jpg", "webp"].includes(image.ext)) {
        return refuse("E_VALIDATION", "An image is png, jpg or webp.", `${field}/${index}/ext`);
      }
      const bytes = decodedBytes(image.data_base64);
      if (bytes <= 0) return refuse("E_VALIDATION", "The image is empty.", `${field}/${index}/data_base64`);
      if (bytes > 10 * 1024 * 1024) return refuse("E_VALIDATION", "An image is at most 10 MB.", `${field}/${index}/data_base64`);
      const blob: BlobRef = { host, sha256: fakeSha(image.data_base64), ext: image.ext, bytes };
      const caption = image.caption?.trim();
      attachments.push({ blob, ...(caption ? { caption } : {}) });
    }
    return attachments;
  }

  private journaled<T>(command: string, request: { request_id?: string }, run: () => MailResult<T>): MailResult<T> {
    const { request_id: requestId, ...rest } = request;
    const payload = JSON.stringify(rest);
    if (requestId !== undefined) {
      const replay = this.replays.get(requestId);
      if (replay) {
        return replay.command === command && replay.payload === payload
          ? (replay.data as T)
          : refuse("E_REQUEST_CONFLICT", "This request id was already used with different input.");
      }
    }
    const result = run();
    if (requestId !== undefined && !isRefusal(result)) this.replays.set(requestId, { command, payload, data: result });
    return result;
  }
}

function tagFormat(raw: string): string {
  return `Tag \`${raw.trim()}\` is not a tag: use lowercase ASCII letters, digits and single dashes, at most ${MAX_MAIL_TAG_CHARS} characters (like \`ui\` or \`cold-wake\`).`;
}

function normalizeSet(raw: string[], field: string): MailResult<string[]> {
  const tags: string[] = [];
  for (const [index, value] of raw.entries()) {
    if (typeof value !== "string") return refuse("E_VALIDATION", "A tag must be a string.", `${field}/${index}`);
    const tag = normalizeTag(value);
    if (tag === null) return refuse("E_VALIDATION", tagFormat(value), field);
    if (!tags.includes(tag)) tags.push(tag);
  }
  if (tags.length > MAX_MAIL_TAGS) return refuse("E_VALIDATION", `A thread carries at most ${MAX_MAIL_TAGS} tags.`, field);
  return orderTags(tags);
}

function resolveTags(aliases: Record<string, string> | undefined, tags: string[]): string[] {
  const resolved: string[] = [];
  for (const tag of tags) {
    const name = aliases?.[tag] ?? tag;
    if (!resolved.includes(name)) resolved.push(name);
  }
  return orderTags(resolved);
}

function same(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((tag, index) => tag === b[index]);
}

function locate(
  project: ProjectState | undefined,
  threadId: string,
  messageId: string,
): MailResult<[ProjectState, MailThreadState, MailMessageState]> {
  if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
  const thread = project.mail?.[threadId];
  if (!thread) return refuse("E_NOT_FOUND", "That thread was not found.", "/thread_id");
  const message = thread.messages.find((item) => item.id === messageId);
  if (!message) return refuse("E_NOT_FOUND", "That message was not found.", "/message_id");
  return [project, thread, message];
}

export function deriveThread(thread: MailThreadState): void {
  const open = thread.status === "open" && !thread.archived;
  let latestHuman = -1;
  thread.messages.forEach((message, index) => {
    if (message.author.role === "human") latestHuman = index;
  });
  const acks: MailAckSummary[] = [];
  if (latestHuman >= 0) {
    for (const reaction of thread.messages[latestHuman]?.reactions ?? []) {
      if (reaction.actor.role !== "agent") continue;
      const { session, harness } = reaction.actor.agent;
      if (acks.some((ack) => ack.session === session && ack.emoji === reaction.emoji)) continue;
      acks.push({ emoji: reaction.emoji, agent_label: HARNESS_LABEL[harness], session, at: reaction.at });
    }
  }
  if (acks.length) thread.acked_by = acks;
  else delete thread.acked_by;
  thread.needs_agent_ack =
    open &&
    latestHuman >= 0 &&
    acks.length === 0 &&
    !thread.messages.slice(latestHuman + 1).some((message) => message.author.role === "agent");
  const last = thread.messages[thread.messages.length - 1];
  const read = thread.messages.findIndex((message) => message.id === thread.human_read_up_to);
  thread.needs_human_read =
    open &&
    last !== undefined &&
    last.author.role === "agent" &&
    read < thread.messages.length - 1 &&
    !(last.reactions ?? []).some((reaction) => reaction.actor.role === "human");
  let seen = Math.max(latestHuman, read);
  thread.messages.forEach((message, index) => {
    if (message.reactions?.some((reaction) => reaction.actor.role === "human")) seen = Math.max(seen, index);
  });
  const first = thread.needs_human_read ? thread.messages[seen + 1] : undefined;
  if (first) thread.first_unread_message_id = first.id;
  else delete thread.first_unread_message_id;
}

export function settle(project: ProjectState): void {
  const threads = Object.values(project.mail ?? {});
  threads.forEach(deriveThread);
  const count = (keep: (thread: MailThreadState) => boolean) => threads.filter(keep).length;
  const set = (key: "mail_open" | "mail_unacked" | "mail_unread_replies", value: number) => {
    if (value) project.summary[key] = value;
    else delete project.summary[key];
  };
  set("mail_open", count((thread) => thread.status === "open" && !thread.archived));
  set("mail_unacked", count((thread) => thread.needs_agent_ack));
  set("mail_unread_replies", count((thread) => thread.needs_human_read));
  const vocab = countTags([{ ...project, mail: Object.fromEntries(threads.filter((thread) => thread.tagged_at).map((thread) => [thread.id, thread])) }]);
  if (vocab.length) project.mail_tags = vocab;
  else delete project.mail_tags;
}

export function reportAnnotations(project: ProjectState | undefined, sha256: string): ReportAnnotationsView {
  const batches: AnnotationBatchView[] = [];
  for (const thread of Object.values(project?.mail ?? {})) {
    const byMessage = new Map<string, AnnotationBatchView>();
    for (const message of thread.messages) {
      for (const artifact of message.artifacts ?? []) {
        if (artifact.kind === "annotations" && artifact.doc.sha256 === sha256) {
          const batch: AnnotationBatchView = {
            message_id: message.id,
            thread_id: thread.id,
            created_at: message.created_at,
            author_role: message.author.role,
            ...(artifact.report_id ? { report_id: artifact.report_id } : {}),
            doc: artifact.doc,
            items: artifact.items.map(
              (item, index): AnnotationItemView => ({ n: index + 1, anchor: item.anchor, text: item.text, status: "open" }),
            ),
          };
          byMessage.set(message.id, batch);
          batches.push(batch);
        } else if (artifact.kind === "annotation_replies" && message.author.role === "agent") {
          const batch = byMessage.get(artifact.to);
          if (!batch) continue;
          for (const answer of artifact.items) {
            const item = batch.items[answer.n - 1];
            if (!item) continue;
            const reply: AnnotationReplyView = {
              message_id: message.id,
              state: answer.state,
              text: answer.text,
              created_at: message.created_at,
              agent: message.author.agent,
            };
            item.reply = reply;
            item.status = answer.state;
            item.history = [...(item.history ?? []), reply];
          }
        }
      }
    }
  }
  batches.sort((a, b) => a.created_at.localeCompare(b.created_at) || a.message_id.localeCompare(b.message_id));
  return { doc_sha256: sha256, batches };
}
