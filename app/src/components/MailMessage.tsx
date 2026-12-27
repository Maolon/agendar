import { createContext, memo, useContext, useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { PresenceSurface } from "../motion";
import { formatAgo, formatClockTime } from "../api/format";
import type { MailMessageState, MailThreadState, ProjectState, Snapshot } from "../api/types";
import { useClient } from "../api/store";
import { tx } from "../i18n";
import {
  authorInitial,
  authorLabel,
  firstUnreadIndex,
  groupReactions,
  QUICK_REACTIONS,
  repliesLabel,
  replyAuthors,
} from "../state/mailbox";
import { threadImageIndex, threadImageItems, type ThreadImageEntry } from "../state/evidenceGallery";
import { HandoffFlags } from "./Handoffs";
import { Icon } from "./Icon";
import { MailFile } from "./MailFile";
import { MailArtifacts } from "./MailArtifacts";
import { MailComposer, type ComposedMail } from "./MailComposer";
import { MailMarkdown, sameMailProps } from "./MailMarkdown";
import { MediaViewer } from "./MediaViewer";
import { BlobImage } from "./OptionImages";
import { OriginatorChip } from "./OriginatorChip";
import { retriedRequests } from "../state/requests";
import { TagPills } from "./TagPill";

type ThreadWrite = (id: string, send: () => Promise<unknown>) => Promise<unknown>;
export const ThreadWriteContext = createContext<ThreadWrite>((_, send) => send());

export function useThreadStatus(project: string, thread: MailThreadState, onRefresh: () => Promise<void> | void) {
  const client = useClient();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const request = useRef(retriedRequests());
  const write = useContext(ThreadWriteContext);
  const resolved = thread.status === "resolved";

  async function toggle(): Promise<void> {
    setBusy(true);
    setFailure(null);
    try {
      await write(thread.id, () => request.current({ project, thread_id: thread.id, status: resolved ? "open" as const : "resolved" as const }, (request) => client.mailSetStatus(request)));
      await onRefresh();
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : tx("mb.send_failed"));
    } finally {
      setBusy(false);
    }
  }

  return { busy, failure, resolved, toggle };
}

export function useThreadArchive(project: string, thread: MailThreadState, onRefresh: () => Promise<void> | void) {
  const client = useClient();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [armed, setArmed] = useState(false);
  const request = useRef(retriedRequests());
  const write = useContext(ThreadWriteContext);
  const archived = thread.archived === true;

  useEffect(() => {
    if (!armed) return;
    const timer = setTimeout(() => setArmed(false), 4000);
    return () => clearTimeout(timer);
  }, [armed]);

  async function run(send: () => Promise<unknown>): Promise<void> {
    setBusy(true);
    setFailure(null);
    try {
      await write(thread.id, send);
      await onRefresh();
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : tx("mb.send_failed"));
    } finally {
      setBusy(false);
    }
  }

  const toggle = () =>
    run(() => request.current({ project, thread_id: thread.id, archived: !archived }, (request) => client.mailArchive(request)));

  function remove(): void {
    if (!armed) {
      setArmed(true);
      return;
    }
    setArmed(false);
    void run(() => request.current({ project, thread_id: thread.id }, (request) => client.mailDelete(request)));
  }

  return { busy, failure, archived, armed, toggle, remove };
}

export function ArchiveButtons({
  archive,
  canMutate,
}: {
  archive: ReturnType<typeof useThreadArchive>;
  canMutate: boolean;
}) {
  const label = archive.archived ? tx("mb.unarchive") : tx("mb.archive");
  return (
    <>
      <button
        type="button"
        className="icon-btn mb-archive"
        aria-label={label}
        title={label}
        disabled={!canMutate || archive.busy}
        onClick={() => void archive.toggle()}
      >
        <Icon name={archive.archived ? "archive-restore" : "archive"} size={14} />
      </button>
      {archive.archived ? (
        <button
          type="button"
          className={`btn sm ghost mb-delete${archive.armed ? " armed" : ""}`}
          aria-label={archive.armed ? tx("mb.delete_confirm") : tx("mb.delete")}
          title={archive.armed ? tx("mb.delete_confirm") : tx("mb.delete")}
          disabled={!canMutate || archive.busy}
          onClick={archive.remove}
        >
          <Icon name="trash-2" size={13} />
          {archive.armed ? <span>{tx("mb.delete_confirm")}</span> : null}
        </button>
      ) : null}
    </>
  );
}

export function useMarkRead(project: string, thread: MailThreadState, onRefresh: () => Promise<void> | void) {
  const client = useClient();
  const [failure, setFailure] = useState<string | null>(null);
  const request = useRef(retriedRequests());
  const sent = useRef<string | null>(null);
  const latest = thread.messages[thread.messages.length - 1]?.id;

  async function mark(quiet = false): Promise<void> {
    if (!thread.needs_human_read || latest === undefined) return;
    const key = `${thread.id}:${latest}`;
    if (sent.current === key) return;
    sent.current = key;
    setFailure(null);
    try {
      await request.current({ project, thread_id: thread.id, read_up_to: latest }, (request) => client.mailMarkRead(request));
      await onRefresh();
    } catch (cause) {
      sent.current = null;
      if (!quiet) setFailure(cause instanceof Error ? cause.message : tx("mb.send_failed"));
    }
  }

  return { failure, mark };
}

export function useNewBookmark(thread: MailThreadState) {
  const firstUnread = () => thread.messages[firstUnreadIndex(thread)]?.id;
  const [bookmark, setBookmark] = useState(firstUnread);
  const latest = thread.messages[thread.messages.length - 1]?.id;
  useEffect(() => {
    if (thread.needs_human_read) setBookmark((current) => current ?? firstUnread());
  }, [thread.needs_human_read, latest]);
  const from = bookmark === undefined ? -1 : thread.messages.findIndex((message) => message.id === bookmark);
  return { from, clear: () => setBookmark(undefined) };
}

export function useMarkReadWhenVisible(
  targetRef: RefObject<HTMLElement | null>,
  active: boolean,
  key: string | undefined,
  onMark: () => void,
  dwellMs = 600,
): void {
  const mark = useRef(onMark);
  mark.current = onMark;
  const [inView, setInView] = useState(false);
  const [pageVisible, setPageVisible] = useState(
    () => typeof document === "undefined" || document.visibilityState === "visible",
  );
  const armed = active && key !== undefined;

  useEffect(() => {
    if (!armed) return;
    const sync = () => setPageVisible(document.visibilityState === "visible");
    sync();
    document.addEventListener("visibilitychange", sync);
    return () => document.removeEventListener("visibilitychange", sync);
  }, [armed]);

  useEffect(() => {
    const node = targetRef.current;
    if (!armed || !node || typeof IntersectionObserver === "undefined") {
      setInView(false);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        const entry = entries[entries.length - 1];
        if (entry) setInView(entry.isIntersecting);
      },
      { threshold: 0 },
    );
    observer.observe(node);
    return () => {
      observer.disconnect();
      setInView(false);
    };
  }, [armed, key, targetRef]);

  useEffect(() => {
    if (!armed || !inView || !pageVisible) return;
    const timer = setTimeout(() => mark.current(), dwellMs);
    return () => clearTimeout(timer);
  }, [armed, inView, pageVisible, key, dwellMs]);
}

export function MarkReadButton({ canMutate, onMark }: { canMutate: boolean; onMark: () => void }) {
  return (
    <button
      type="button"
      className="icon-btn mb-mark-read"
      aria-label={tx("mb.mark_read")}
      title={tx("mb.mark_read")}
      disabled={!canMutate}
      onClick={onMark}
    >
      <Icon name="eye" size={14} />
    </button>
  );
}

export function StatusButton({
  status,
  canMutate,
  small = false,
}: {
  status: ReturnType<typeof useThreadStatus>;
  canMutate: boolean;
  small?: boolean;
}) {
  const label = status.resolved ? tx("mb.reopen") : tx("mb.resolve");
  return (
    <button
      type="button"
      className={`btn sm mb-status-btn${status.resolved ? "" : " mb-resolve"}${small ? " ghost" : ""}`}
      aria-label={label}
      title={label}
      disabled={!canMutate || status.busy}
      onClick={() => void status.toggle()}
    >
      <Icon name={status.resolved ? "undo-2" : "check"} size={13} />
      <span className="mb-status-lbl">{label}</span>
    </button>
  );
}

export function LastReply({ ago }: { ago: string }) {
  const [before, after] = lastReplyParts();
  return (
    <span className="sm-summary-last">
      {before ? <span className="sm-summary-word">{before}</span> : null}
      <span className="sm-summary-ago">{ago}</span>
      {after ? <span className="sm-summary-word">{after}</span> : null}
    </span>
  );
}

export function lastReplyParts(): [string, string] {
  const marker = "\u0000";
  const [before = "", after = ""] = tx("mb.last_reply", { ago: marker }).split(marker);
  return [before, after];
}

export function ThreadTag({ thread }: { thread: MailThreadState }) {
  return (
    <>
      {thread.status === "resolved" ? (
        <span className="mb-pill ok">{`✅ ${tx("mb.resolved")}`}</span>
      ) : thread.needs_agent_ack ? (
        <span className="mb-pill wait">{tx("mb.waiting")}</span>
      ) : null}
      <HandoffFlags thread={thread} />
    </>
  );
}

export function StepPill({
  project,
  thread,
  onOpenStep,
}: {
  project: ProjectState;
  thread: MailThreadState;
  onOpenStep: (project: string, node: string) => void;
}) {
  if (!thread.node) return null;
  const title = project.features[thread.node]?.title ?? thread.node;
  return (
    <button
      type="button"
      className="mb-step"
      title={thread.node}
      aria-label={tx("mb.open_step", { step: title })}
      onClick={() => onOpenStep(project.summary.slug, thread.node!)}
    >
      {`@${title}`}
    </button>
  );
}

export function NewDivider({ as: Tag = "div" }: { as?: "div" | "li" }) {
  return (
    <Tag className="mb-new" role="separator" aria-label={tx("mb.new_replies")}>
      <span>{tx("mb.new")}</span>
    </Tag>
  );
}

export function AuthorAvatar({ author, size = "md" }: { author: MailMessageState["author"]; size?: "sm" | "md" }) {
  return (
    <span className={`sm-av ${size}`} data-author={author.role} aria-hidden="true">
      {author.role === "human" ? <Icon name="user" size={size === "sm" ? 10 : 14} /> : authorInitial(author)}
    </span>
  );
}

interface MailMessageProps {
  snapshot?: Snapshot | undefined;
  project: ProjectState;
  thread: MailThreadState;
  message: MailMessageState;
  anchor: string;
  canMutate: boolean;
  parent?: boolean;
  originator?: boolean;
  resolveTool?: boolean;
  onOpenThread?: () => void;
  onOpenProject?: (project: string) => void;
  onOpenStep: (project: string, node: string) => void;
  onRefresh: () => Promise<void> | void;
  onPickTag?: ((tag: string) => void) | undefined;
}

export const MailMessage = memo(function MailMessage({
  snapshot,
  project,
  thread,
  message,
  anchor,
  canMutate,
  parent = false,
  originator = false,
  resolveTool = parent,
  onOpenThread,
  onOpenProject,
  onOpenStep,
  onRefresh,
  onPickTag,
}: MailMessageProps) {
  const client = useClient();
  const slug = project.summary.slug;
  const [editing, setEditing] = useState(false);
  const [picking, setPicking] = useState(false);
  const [viewer, setViewer] = useState<number | null>(null);
  const viewing = viewer !== null;
  const gallery = useMemo(() => viewing ? threadImageItems(thread) : [], [viewing, thread]);
  const [failure, setFailure] = useState<string | null>(null);
  const edit = useRef(retriedRequests());
  const status = useThreadStatus(slug, thread, onRefresh);
  const archive = useThreadArchive(slug, thread, onRefresh);
  const human = message.author.role === "human";
  const groups = groupReactions(message);
  const name = authorLabel(message.author);
  const replies = thread.messages.length - 1;
  const error = failure ?? (resolveTool ? status.failure ?? archive.failure : null);

  async function react(emoji: string, remove: boolean): Promise<void> {
    setPicking(false);
    setFailure(null);
    try {
      await client.mailReact({
        project: slug,
        thread_id: thread.id,
        message_id: message.id,
        emoji,
        ...(remove ? { remove: true } : {}),
      });
      await onRefresh();
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : tx("mb.send_failed"));
    }
  }

  async function saveEdit(mail: ComposedMail): Promise<boolean> {
    await edit.current({
        project: slug,
        thread_id: thread.id,
        message_id: message.id,
        body: mail.body,
        ...(mail.attachmentsChanged
          ? { keep_attachments: mail.kept, ...(mail.images.length ? { new_images: mail.images } : {}) }
          : {}),
      }, (request) => client.mailEdit(request));
    await onRefresh();
    setEditing(false);
    return true;
  }

  function openImage(source: ThreadImageEntry["source"], ordinal: number): void {
    const index = threadImageIndex(threadImageItems(thread), message.id, source, ordinal);
    if (index >= 0) setViewer(index);
  }

  function who(emoji: string): string {
    return (message.reactions ?? [])
      .filter((reaction) => reaction.emoji === emoji)
      .map((reaction) => `${authorLabel(reaction.actor)} · ${formatAgo(reaction.at, anchor)}`)
      .join("\n");
  }

  const toolbar = editing ? null : (
    <div className="sm-tools" role="toolbar" aria-label={tx("mb.actions")}>
      <button
        type="button"
        className="sm-tool"
        aria-label={tx("mb.react")}
        title={tx("mb.react")}
        aria-expanded={picking}
        disabled={!canMutate}
        onClick={() => setPicking((open) => !open)}
      >
        <Icon name="smile-plus" size={14} />
      </button>
      {onOpenThread ? (
        <button
          type="button"
          className="sm-tool"
          aria-label={tx("mb.reply_in_thread")}
          title={tx("mb.reply_in_thread")}
          onClick={onOpenThread}
        >
          <Icon name="message-square" size={14} />
        </button>
      ) : null}
      {human ? (
        <button
          type="button"
          className="sm-tool"
          aria-label={tx("mb.edit")}
          title={tx("mb.edit")}
          disabled={!canMutate}
          onClick={() => setEditing(true)}
        >
          <Icon name="pencil" size={14} />
        </button>
      ) : null}
    </div>
  );

  return (
    <article
      className="smsg"
      data-author={message.author.role}
      data-editing={editing ? "true" : undefined}
      aria-label={name}
    >
      <AuthorAvatar author={message.author} />
      <div className="sm-main">
        <header className="sm-h">
          <b className="sm-who">{name}</b>
          <time className="sm-time" dateTime={message.created_at} title={formatAgo(message.created_at, anchor)}>
            {formatClockTime(message.created_at)}
          </time>
          {message.edited_at ? (
            <span className="sm-edited" title={message.edited_at}>
              {tx("mb.edited")}
            </span>
          ) : null}
          {parent ? <StepPill project={project} thread={thread} onOpenStep={onOpenStep} /> : null}
          {parent ? <ThreadTag thread={thread} /> : null}
          {parent && originator ? <OriginatorChip thread={thread} /> : null}
          {parent && onPickTag ? <TagPills tags={thread.tags} onPick={onPickTag} /> : null}
          {resolveTool ? (
            <span className="sm-status">
              {toolbar}
              {thread.archived ? null : <StatusButton status={status} canMutate={canMutate} small />}
              <ArchiveButtons archive={archive} canMutate={canMutate} />
            </span>
          ) : null}
        </header>
        {editing ? (
          <MailComposer
            project={slug}
            snapshot={snapshot}
            projectState={project}
            placeholder={tx("mb.body_ph")}
            submitLabel={tx("mb.save")}
            canMutate={canMutate}
            initialBody={message.body}
            existing={message.attachments ?? []}
            autoFocus
            onSubmit={saveEdit}
            onCancel={() => setEditing(false)}
          />
        ) : (
          <>
            {parent && thread.subject ? <p className="sm-lead">{thread.subject}</p> : null}
            {message.body ? (
              <MailMarkdown
                text={message.body}
                project={project}
                snapshot={snapshot}
                onOpenProject={onOpenProject}
                onOpenStep={onOpenStep}
              />
            ) : null}
            <MailArtifacts
              project={project}
              snapshot={snapshot}
              artifacts={message.artifacts}
              threadId={thread.id}
              onOpenEvidenceImage={(ordinal) => openImage("artifact", ordinal)}
              thread={thread}
              messageId={message.id}
              canMutate={canMutate}
              onRefresh={onRefresh}
            />
            {message.attachments?.length ? (
              <div className="mb-atts">
                {message.attachments.map((attachment, index) => (
                  <figure key={`${attachment.blob.sha256}.${attachment.blob.ext}`} className="mb-att">
                    <MailFile project={slug} messageId={message.id} blob={attachment.blob}>
                    <button
                      type="button"
                      className="mb-att-pic"
                      aria-label={tx("mb.open_image", { n: index + 1 })}
                      onClick={() => openImage("attachment", index)}
                    >
                      <BlobImage project={slug} blob={attachment.blob} alt={attachment.caption ?? ""} lazy />
                    </button>
                    </MailFile>
                    {attachment.caption ? <figcaption>{attachment.caption}</figcaption> : null}
                  </figure>
                ))}
              </div>
            ) : null}
          </>
        )}
        {groups.length || picking ? (
          <div className="mb-reacts">
            {groups.map((group) => (
              <button
                key={group.emoji}
                type="button"
                className="mb-react"
                data-mine={group.mine ? "true" : undefined}
                data-agent={group.agent ? "true" : undefined}
                aria-pressed={group.mine}
                title={who(group.emoji)}
                disabled={!canMutate}
                onClick={() => void react(group.emoji, group.mine)}
              >
                <span>{group.emoji}</span>
                <span className="mb-react-n">{group.count}</span>
              </button>
            ))}
            {picking ? (
              <span className="mb-react-pick" role="group" aria-label={tx("mb.react")}>
                {QUICK_REACTIONS.map((emoji) => (
                  <button
                    key={emoji}
                    type="button"
                    className="mb-react-opt"
                    aria-label={tx("mb.react_with", { emoji })}
                    disabled={!canMutate}
                    onClick={() => void react(emoji, groups.some((group) => group.emoji === emoji && group.mine))}
                  >
                    {emoji}
                  </button>
                ))}
              </span>
            ) : (
              <button
                type="button"
                className="mb-react-add"
                aria-label={tx("mb.react")}
                title={tx("mb.react")}
                disabled={!canMutate}
                onClick={() => setPicking(true)}
              >
                <Icon name="smile-plus" size={13} />
              </button>
            )}
          </div>
        ) : null}
        {error ? (
          <p className="mb-err" role="alert">
            {error}
          </p>
        ) : null}
        {parent && onOpenThread && replies > 0 ? (
          <button
            type="button"
            className="sm-summary"
            data-unread={thread.needs_human_read ? "true" : undefined}
            onClick={onOpenThread}
          >
            <span className="sm-summary-avs">
              {replyAuthors(thread).map((author, index) => (
                <AuthorAvatar key={index} author={author} size="sm" />
              ))}
            </span>
            <b className="sm-summary-n">{repliesLabel(replies)}</b>
            <LastReply ago={formatAgo(thread.messages.at(-1)!.created_at, anchor)} />
            <Icon name="chevron-right" size={13} />
          </button>
        ) : null}
      </div>
      {resolveTool ? null : toolbar}
      <PresenceSurface open={viewer !== null && gallery.length > 0} preset="modal" panelSelector=".mv-body" portal>
        {viewer !== null && gallery.length ? (
          <MediaViewer
            project={slug}
            items={gallery.map((entry) => entry.item)}
            start={viewer}
            onClose={() => setViewer(null)}
          />
        ) : null}
      </PresenceSurface>
    </article>
  );
}, sameMailProps);
