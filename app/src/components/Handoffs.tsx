import { useState } from "react";
import type { HandoffHumanAction, HandoffStatus, MailArtifact, MailHandoffState, MailThreadState, Snapshot } from "../api/types";
import { formatClockTime, newRequestId } from "../api/format";
import { useClient } from "../api/store";
import { tx } from "../i18n";
import { useOpenDeepLink } from "../state/deepLinks";
import { threadTitle } from "../state/mailbox";
import {
  DEFAULT_HANDOFF_HOPS,
  HANDOFF_EXTENSION,
  HANDOFF_STATUS_LABEL,
  handoffButtons,
  handoffNeedsHuman,
  liveThread,
  outgoingHandoff,
  threadHandoffPresence,
} from "../state/threadLinks";
import { Icon } from "./Icon";
import { shortProjectTitle } from "./TrayPopover";

export function useHandoffAction(project: string, onRefresh: () => Promise<void> | void) {
  const client = useClient();
  const [busy, setBusy] = useState<HandoffHumanAction | null>(null);
  const [failure, setFailure] = useState<string | null>(null);

  async function run(handoffId: string, action: HandoffHumanAction): Promise<void> {
    setBusy(action);
    setFailure(null);
    try {
      await client.mailHandoffAction({ request_id: newRequestId(), project, handoff_id: handoffId, action });
      await onRefresh();
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : tx("mb.send_failed"));
    } finally {
      setBusy(null);
    }
  }

  return { busy, failure, run };
}

export function HandoffStatusPill({ status }: { status: HandoffStatus }) {
  return (
    <span className="xt-hs" data-status={status}>
      {tx(HANDOFF_STATUS_LABEL[status])}
    </span>
  );
}

function HopLabel({ hop, max }: { hop: number; max: number }) {
  return (
    <span className="xt-hop-n" title={tx("xt.ho.hop_hint")}>
      {tx("xt.ho.hop", { hop, max })}
    </span>
  );
}

function HandoffControls({
  handoff,
  project,
  canMutate,
  onRefresh,
}: {
  handoff: Pick<MailHandoffState, "id" | "status">;
  project: string;
  canMutate: boolean;
  onRefresh: () => Promise<void> | void;
}) {
  const action = useHandoffAction(project, onRefresh);
  const buttons = handoffButtons(handoff.status);
  if (!buttons.length || !canMutate) return null;
  return (
    <div className="xt-ho-acts">
      <span className="xt-ho-btns" role="group" aria-label={tx("xt.ho.actions")}>
        {buttons.map((button) => (
          <button
            key={button.action}
            type="button"
            className={`btn sm${button.primary ? " primary" : " ghost"}`}
            data-action={button.action}
            disabled={action.busy !== null}
            onClick={() => void action.run(handoff.id, button.action)}
          >
            {tx(button.label, { n: HANDOFF_EXTENSION })}
          </button>
        ))}
      </span>
      {action.failure ? (
        <span className="mb-err" role="alert">
          {action.failure}
        </span>
      ) : null}
    </div>
  );
}

function ThreadJump({ project, projectTitle, threadId, title }: { project: string; projectTitle: string; threadId: string; title: string }) {
  const openLink = useOpenDeepLink();
  const short = shortProjectTitle(projectTitle);
  return (
    <button
      type="button"
      className="link xt-jump"
      aria-label={tx("xt.open_thread", { title, project: short })}
      title={`#${project} · ${title}`}
      disabled={!openLink}
      onClick={() => openLink?.({ kind: "thread", project, id: threadId })}
    >
      <span className="xt-proj">{`#${short}`}</span>
      <span className="xt-jump-t">{title}</span>
    </button>
  );
}

function AckLine({ handoff }: { handoff: MailHandoffState }) {
  if (!handoff.acked_by && !handoff.note) return null;
  return (
    <span className="xt-ho-meta">
      {handoff.acked_by ? <span>{tx("xt.ho.acked", { agent: handoff.acked_by.agent_label })}</span> : null}
      {handoff.note ? <span className="xt-ho-note">{tx("xt.ho.note", { note: handoff.note })}</span> : null}
    </span>
  );
}

type HandoffArtifact = Extract<MailArtifact, { kind: "handoff" }>;

export function HandoffCard({
  project,
  snapshot,
  thread,
  messageId,
  artifact,
  canMutate,
  onRefresh,
}: {
  project: string;
  snapshot: Snapshot | undefined;
  thread: MailThreadState | undefined;
  messageId: string | undefined;
  artifact: HandoffArtifact;
  canMutate: boolean;
  onRefresh: () => Promise<void> | void;
}) {
  const live = outgoingHandoff(thread, messageId);
  const target = liveThread(snapshot, artifact.to_project, artifact.to_thread);
  const targetProject = snapshot?.state.projects[artifact.to_project];
  const toTitle = target ? threadTitle(target) : (live?.to_thread_title ?? artifact.to_thread);
  const toProjectTitle = targetProject?.summary.title ?? live?.to_project_title ?? artifact.to_project;
  const status = live?.status;
  return (
    <div className="ma-card xt-ho" data-status={status} data-needs={status && handoffNeedsHuman(status) ? "true" : undefined}>
      <span className="ma-ico" aria-hidden="true">
        <Icon name="corner-up-right" size={14} />
      </span>
      <span className="ma-body">
        <span className="ma-top">
          <span className="ma-kind">{tx("xt.ho.kind")}</span>
          {status ? <HandoffStatusPill status={status} /> : null}
          <HopLabel hop={live?.hop ?? 1} max={live?.max_hops ?? artifact.max_hops ?? DEFAULT_HANDOFF_HOPS} />
        </span>
        <span className="xt-ho-to">
          <span className="xt-arrow" aria-hidden="true">
            →
          </span>
          <ThreadJump project={artifact.to_project} projectTitle={toProjectTitle} threadId={artifact.to_thread} title={toTitle} />
        </span>
        {live ? <AckLine handoff={live} /> : null}
        {live ? <HandoffControls handoff={live} project={project} canMutate={canMutate} onRefresh={onRefresh} /> : null}
      </span>
    </div>
  );
}

export function IncomingHandoffCard({
  project,
  handoff,
  canMutate,
  onRefresh,
}: {
  project: string;
  handoff: MailHandoffState;
  canMutate: boolean;
  onRefresh: () => Promise<void> | void;
}) {
  const clock = formatClockTime(handoff.created_at);
  return (
    <article
      className="xt-in-card"
      data-handoff={handoff.id}
      data-status={handoff.status}
      data-needs={handoffNeedsHuman(handoff.status) ? "true" : undefined}
      aria-label={tx("xt.in.card", { project: shortProjectTitle(handoff.from_project_title) })}
    >
      <header className="xt-in-h">
        <span className="xt-in-badge">
          <Icon name={handoff.from_human ? "user" : "bot"} size={12} />
          {tx("xt.in.kind")}
        </span>
        <HandoffStatusPill status={handoff.status} />
        <HopLabel hop={handoff.hop} max={handoff.max_hops} />
        {clock ? (
          <time className="xt-in-time" dateTime={handoff.created_at} title={handoff.created_at}>
            {clock}
          </time>
        ) : null}
      </header>
      <p className="xt-in-from">
        <span className="xt-in-lbl">{tx("xt.in.from")}</span>
        <ThreadJump
          project={handoff.from_project}
          projectTitle={handoff.from_project_title}
          threadId={handoff.from_thread}
          title={handoff.from_thread_title}
        />
        <span className="xt-in-by">
          {handoff.from_human ? tx("xt.in.by_you") : tx("xt.in.by", { who: handoff.author_label })}
        </span>
      </p>
      {handoff.summary ? <blockquote className="xt-in-sum">{handoff.summary}</blockquote> : null}
      <AckLine handoff={handoff} />
      <HandoffControls handoff={handoff} project={project} canMutate={canMutate} onRefresh={onRefresh} />
    </article>
  );
}

export function IncomingHandoffs({
  project,
  thread,
  handoffs,
  canMutate,
  onRefresh,
}: {
  project: string;
  thread?: MailThreadState;
  handoffs?: MailHandoffState[];
  canMutate: boolean;
  onRefresh: () => Promise<void> | void;
}) {
  const incoming = handoffs ?? thread?.incoming_handoffs;
  if (!incoming?.length) return null;
  return (
    <section className="xt-in" aria-label={tx("xt.in.title")}>
      <ol className="xt-in-list">
        {incoming.map((handoff) => (
          <li key={handoff.id}>
            <IncomingHandoffCard project={project} handoff={handoff} canMutate={canMutate} onRefresh={onRefresh} />
          </li>
        ))}
      </ol>
    </section>
  );
}

export function HandoffFlags({ thread }: { thread: MailThreadState }) {
  const urgent = Boolean(thread.needs_peer_handoff || thread.has_pending_handoff_approval);
  const presence = urgent ? null : threadHandoffPresence(thread);
  if (!urgent && !presence) return null;
  return (
    <>
      {thread.has_pending_handoff_approval ? (
        <span className="xt-flag" data-flag="approve" title={tx("xt.flag.approve_hint")}>
          <Icon name="corner-up-right" size={11} />
          {tx("xt.flag.approve")}
        </span>
      ) : null}
      {thread.needs_peer_handoff ? (
        <span className="xt-flag" data-flag="peer" title={tx("xt.flag.peer_hint")}>
          <span className="xt-flag-dot" aria-hidden="true" />
          {tx("xt.flag.peer")}
        </span>
      ) : null}
      {presence === "active" ? (
        <span className="xt-flag" data-flag="active" title={tx("xt.flag.active_hint")}>
          <Icon name="corner-up-right" size={11} />
          {tx("xt.flag.active")}
        </span>
      ) : null}
      {presence === "past" ? (
        <span className="xt-flag" data-flag="past" title={tx("xt.flag.past_hint")}>
          <Icon name="corner-up-right" size={11} />
          {tx("xt.flag.past")}
        </span>
      ) : null}
    </>
  );
}
