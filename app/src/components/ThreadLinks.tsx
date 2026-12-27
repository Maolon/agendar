import { useState } from "react";
import type { MailArtifact, MailThreadBacklink, MailThreadStatus, Snapshot } from "../api/types";
import { tx } from "../i18n";
import { useOpenDeepLink } from "../state/deepLinks";
import { threadTitle } from "../state/mailbox";
import { liveThread, threadLinkUrl } from "../state/threadLinks";
import { CopiedNote, useCopy } from "./CopyText";
import { Icon } from "./Icon";
import { shortProjectTitle } from "./TrayPopover";

export function CopyThreadLink({ project, threadId }: { project: string; threadId: string }) {
  const url = threadLinkUrl(project, threadId);
  const { copied, copy } = useCopy(url);
  return (
    <span className="xt-copy">
      <button
        type="button"
        className="icon-btn xt-copy-btn"
        aria-label={tx("xt.copy_link")}
        title={`${tx("xt.copy_link")} · ${url}`}
        data-copied={copied ? "true" : undefined}
        onClick={copy}
      >
        <Icon name={copied ? "check" : "link"} size={14} />
      </button>
      <CopiedNote copied={copied} />
    </span>
  );
}

export function ThreadStatusPill({ status }: { status: MailThreadStatus | "missing" }) {
  return (
    <span className="xt-st" data-status={status}>
      {tx(status === "open" ? "xt.status.open" : status === "resolved" ? "xt.status.resolved" : "xt.status.missing")}
    </span>
  );
}

export function ThreadBacklinks({ links }: { links: MailThreadBacklink[] | undefined }) {
  const openLink = useOpenDeepLink();
  const [open, setOpen] = useState((links?.length ?? 0) <= 3);
  if (!links?.length) return null;
  const count = links.length === 1 ? tx("xt.bl.count_one") : tx("xt.bl.count", { n: links.length });
  return (
    <section className="xt-bl" aria-label={tx("xt.bl.title")} data-open={open ? "true" : undefined}>
      <button type="button" className="xt-bl-h" aria-expanded={open} onClick={() => setOpen((was) => !was)}>
        <Icon name="link" size={12} />
        <span className="xt-bl-t">{tx("xt.bl.title")}</span>
        <span className="xt-bl-n">{count}</span>
        <span className="xt-bl-chev" aria-hidden="true">
          <Icon name="chevron-right" size={12} />
        </span>
      </button>
      {open ? (
        <ul className="xt-bl-list">
          {links.map((link) => {
            const project = shortProjectTitle(link.project_title);
            return (
              <li key={`${link.project}/${link.thread_id}`}>
                <button
                  type="button"
                  className="xt-bl-item"
                  data-status={link.status}
                  aria-label={tx("xt.open_thread", { title: link.title, project })}
                  title={`#${link.project} · ${link.title}`}
                  disabled={!openLink}
                  onClick={() => openLink?.({ kind: "thread", project: link.project, id: link.thread_id })}
                >
                  <span className="xt-proj">{`#${project}`}</span>
                  <span className="xt-bl-title">{link.title}</span>
                  {link.status === "resolved" ? <ThreadStatusPill status="resolved" /> : null}
                </button>
              </li>
            );
          })}
        </ul>
      ) : null}
    </section>
  );
}

type ThreadRefArtifact = Extract<MailArtifact, { kind: "thread_ref" }>;

export function ThreadRefCard({ artifact, snapshot }: { artifact: ThreadRefArtifact; snapshot: Snapshot | undefined }) {
  const openLink = useOpenDeepLink();
  const thread = liveThread(snapshot, artifact.project, artifact.thread_id);
  const projectState = snapshot?.state.projects[artifact.project];
  const project = projectState ? shortProjectTitle(projectState.summary.title) : artifact.project;
  const title = thread ? threadTitle(thread) : (artifact.title ?? artifact.thread_id);
  const status = thread ? thread.status : snapshot ? "missing" : undefined;
  const content = (
    <>
      <span className="ma-ico" aria-hidden="true">
        <Icon name="message-square" size={14} />
      </span>
      <span className="ma-body">
        <span className="ma-top">
          <span className="xt-proj">{`#${project}`}</span>
          {status ? <ThreadStatusPill status={status} /> : null}
        </span>
        <span className="ma-title">{title}</span>
      </span>
      <span className="ma-chev" aria-hidden="true">
        <Icon name="chevron-right" size={14} />
      </span>
    </>
  );
  if (!openLink) {
    return (
      <div className="ma-card xt-ref" data-status={status}>
        {content}
      </div>
    );
  }
  return (
    <button
      type="button"
      className="ma-card xt-ref"
      data-status={status}
      aria-label={tx("xt.open_thread", { title, project })}
      title={threadLinkUrl(artifact.project, artifact.thread_id)}
      onClick={() => openLink({ kind: "thread", project: artifact.project, id: artifact.thread_id })}
    >
      {content}
    </button>
  );
}
