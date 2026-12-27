import { Fragment, useContext, useEffect, useRef, useState } from "react";
import type { MailThreadState, ProjectState, Snapshot } from "../api/types";
import { useClient } from "../api/store";
import type { PaneGripProps } from "../hooks/useResizablePane";
import { newLineAt, repliesLabel } from "../state/mailbox";
import { threadTimeline } from "../state/threadLinks";
import { tx } from "../i18n";
import { shortProjectTitle } from "./TrayPopover";
import { Icon } from "./Icon";
import { composedArtifacts, MailComposer, type ComposedMail } from "./MailComposer";
import { HandoffFlags, IncomingHandoffCard, IncomingHandoffs } from "./Handoffs";
import { CopyThreadLink, ThreadBacklinks } from "./ThreadLinks";
import {
  ArchiveButtons,
  ThreadWriteContext,
  MailMessage,
  NewDivider,
  StatusButton,
  useMarkRead,
  useNewBookmark,
  useThreadArchive,
  useThreadStatus,
} from "./MailMessage";
import { MailTagEditor } from "./MailTagEditor";
import { OriginatorChip } from "./OriginatorChip";
import { TagPill } from "./TagPill";
import { retriedRequests } from "../state/requests";
import { WakeAction } from "./WakeAction";
import { ViewStage } from "../motion";

interface ThreadDrawerProps {
  snapshot?: Snapshot | undefined;
  project: ProjectState;
  thread: MailThreadState;
  anchor: string;
  canMutate: boolean;
  onClose: () => void;
  onOpenProject?: (project: string) => void;
  onOpenStep: (project: string, node: string) => void;
  onRefresh: () => Promise<void> | void;
  grip?: PaneGripProps;
  onPickTag?: (tag: string) => void;
  switched?: boolean;
}

export function ThreadDrawer({
  snapshot,
  project,
  thread,
  anchor,
  canMutate,
  onClose,
  onOpenProject,
  onOpenStep,
  onRefresh,
  grip,
  onPickTag,
  switched = false,
}: ThreadDrawerProps) {
  const client = useClient();
  const slug = project.summary.slug;
  const reply = useRef(retriedRequests());
  const write = useContext(ThreadWriteContext);
  const status = useThreadStatus(slug, thread, onRefresh);
  const archive = useThreadArchive(slug, thread, onRefresh);
  const list = useRef<HTMLDivElement | null>(null);
  const replies = thread.messages.slice(1);
  const { beforeRoot, entries } = threadTimeline(thread);
  const read = useMarkRead(slug, thread, onRefresh);
  const bookmark = useNewBookmark(thread);
  const newAt = newLineAt(thread, thread.messages.map((_, at) => at), bookmark.from);
  const latest = thread.messages[thread.messages.length - 1]?.id;
  const incomingCount = thread.incoming_handoffs?.length ?? 0;
  const [tagging, setTagging] = useState(false);
  const tags = thread.tags ?? [];
  const close = useRef(onClose);
  close.current = onClose;

  useEffect(() => {
    function onKey(event: KeyboardEvent): void {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (document.querySelector("[aria-modal='true']")) return;
      event.preventDefault();
      close.current();
    }
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, []);

  useEffect(() => {
    if (thread.needs_human_read && canMutate) void read.mark(true);
  }, [thread.needs_human_read, latest, canMutate]);

  useEffect(() => {
    const node = list.current;
    if (node) node.scrollTop = node.scrollHeight;
  }, [thread.messages.length, incomingCount]);

  async function sendReply(mail: ComposedMail): Promise<boolean> {
    await write(thread.id, () => reply.current({
        project: slug,
        thread_id: thread.id,
        body: mail.body,
        ...(mail.images.length ? { images: mail.images } : {}),
        ...composedArtifacts(mail),
      }, (request) => client.mailPost(request)));
    bookmark.clear();
    await onRefresh();
    return true;
  }

  return (
    <aside className="td" aria-label={tx("mb.thread")} data-status={thread.status}>
      {grip ? <div className="td-grip" aria-label={tx("mb.drawer_width")} {...grip} /> : null}
      <header className="td-h">
        <h2 className="td-title">{tx("mb.thread")}</h2>
        <span className="td-chan">{`# ${shortProjectTitle(project.summary.title)}`}</span>
        <OriginatorChip thread={thread} />
        <HandoffFlags thread={thread} />
        <span className="td-acts">
          <CopyThreadLink project={slug} threadId={thread.id} />
          {thread.archived ? null : <StatusButton status={status} canMutate={canMutate} small />}
          <ArchiveButtons archive={archive} canMutate={canMutate} />
          <button
            type="button"
            className="icon-btn td-x"
            aria-label={tx("mb.close_thread")}
            title={tx("mb.close_thread")}
            onClick={onClose}
          >
            <Icon name="x" size={15} />
          </button>
        </span>
      </header>
      {tags.length || canMutate ? (
        <div className="td-tags">
          {tagging ? (
            <MailTagEditor project={project} thread={thread} onDone={() => setTagging(false)} onRefresh={onRefresh} />
          ) : (
            <span className="mb-tags" role="group" aria-label={tx("mb.tags")}>
              {tags.map((tag) => (
                <TagPill key={tag} tag={tag} onPick={onPickTag} />
              ))}
              {canMutate ? (
                <button
                  type="button"
                  className="mb-tag-add"
                  aria-label={tx("mb.tag_editor")}
                  title={tx("mb.tag_editor")}
                  onClick={() => setTagging(true)}
                >
                  <span aria-hidden="true">+</span>
                  {tags.length ? null : <span>{tx("mb.tag_add")}</span>}
                </button>
              ) : null}
            </span>
          )}
        </div>
      ) : null}
      <ThreadBacklinks links={thread.referenced_by} />
      {status.failure || read.failure || archive.failure ? (
        <p className="mb-err td-err" role="alert">
          {status.failure ?? read.failure ?? archive.failure}
        </p>
      ) : null}
      <div className="td-body" ref={list}>
        <ViewStage transitionKey={thread.id} kind="tab" appear={switched} className="td-stage">
        {beforeRoot.length ? (
          <IncomingHandoffs project={slug} handoffs={beforeRoot} canMutate={canMutate} onRefresh={onRefresh} />
        ) : null}
        {newAt === 0 ? <NewDivider /> : null}
        <MailMessage
          snapshot={snapshot}
          project={project}
          thread={thread}
          message={thread.messages[0]!}
          anchor={anchor}
          canMutate={canMutate}
          parent
          resolveTool={false}
          {...(onOpenProject ? { onOpenProject } : {})}
          onOpenStep={onOpenStep}
          onRefresh={onRefresh}
        />
        <div className="td-div" role="separator">
          <span>{replies.length ? repliesLabel(replies.length) : tx("mb.no_replies")}</span>
        </div>
        <ol className="td-replies">
          {entries.map((entry) =>
            entry.kind === "message" ? (
              <Fragment key={entry.message.id}>
                {newAt === entry.index ? <NewDivider as="li" /> : null}
                <li>
                  <MailMessage
                    snapshot={snapshot}
                    project={project}
                    thread={thread}
                    message={entry.message}
                    anchor={anchor}
                    canMutate={canMutate}
                    {...(onOpenProject ? { onOpenProject } : {})}
                    onOpenStep={onOpenStep}
                    onRefresh={onRefresh}
                  />
                </li>
              </Fragment>
            ) : (
              <li key={`ho:${entry.handoff.id}`} className="xt-in-item">
                <IncomingHandoffCard
                  project={slug}
                  handoff={entry.handoff}
                  canMutate={canMutate}
                  onRefresh={onRefresh}
                />
              </li>
            ),
          )}
        </ol>
        <WakeAction
          className="td-wake"
          project={project}
          snapshot={snapshot}
          thread={thread}
          anchor={anchor}
          canMutate={canMutate}
          onRefresh={onRefresh}
        />
        </ViewStage>
      </div>
      <div className="td-foot">
        <MailComposer
          key={thread.id}
          project={slug}
          snapshot={snapshot}
          projectState={project}
          placeholder={status.resolved ? tx("mb.reply_reopens") : tx("mb.reply_in_thread_ph")}
          submitLabel={tx("mb.reply")}
          canMutate={canMutate}
          threadId={thread.id}
          rows={2}
          autoFocus
          onSubmit={sendReply}
        />
      </div>
    </aside>
  );
}
