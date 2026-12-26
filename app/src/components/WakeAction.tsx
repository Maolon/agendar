import { useEffect, useRef, useState } from "react";
import { ChevronDown, Power, RotateCw } from "lucide-react";
import type { MailThreadState, ProjectState, RequestWakeRequest, Snapshot, WakeRequestState, WakeStatus } from "../api/types";
import { useClient } from "../api/store";
import { failureOf } from "../state/setup";
import {
  defaultWakeOption,
  wakeHostLabel,
  wakeProfileLabel,
  wakeView,
  type WakeOption,
} from "../state/wake";
import { tx, type MessageKey } from "../i18n";

const STATUS_LABEL: Record<WakeStatus, MessageKey> = {
  requested: "wake.st.requested",
  claimed: "wake.st.claimed",
  started: "wake.st.started",
  skipped: "wake.st.skipped",
  failed: "wake.st.failed",
};

interface WakeActionProps {
  project: ProjectState;
  snapshot?: Snapshot | undefined;
  thread?: MailThreadState;
  anchor: string;
  canMutate: boolean;
  onRefresh: () => Promise<void> | void;
  className?: string;
}

export function WakeAction({ project, snapshot, thread, anchor, canMutate, onRefresh, className }: WakeActionProps) {
  const client = useClient();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [sent, setSent] = useState<string | null>(null);
  const [menu, setMenu] = useState(false);
  const root = useRef<HTMLDivElement | null>(null);
  const view = wakeView(project, anchor, thread);
  const slug = project.summary.slug;
  const localHost = snapshot?.local?.host;
  const projected = view?.latest?.id === sent;

  useEffect(() => {
    if (sent && projected) setSent(null);
  }, [sent, projected]);

  useEffect(() => {
    if (!menu) return;
    function onDown(event: MouseEvent): void {
      if (!root.current?.contains(event.target as Node)) setMenu(false);
    }
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [menu]);

  if (!view && !sent && !failure) return null;

  const host = (id: string) => wakeHostLabel(id, localHost, tx("wake.this_computer"));
  const target = (option: WakeOption) => `${host(option.host)} · ${option.profile.label}`;

  async function wake(pick?: { target_host?: string; profile?: string }): Promise<void> {
    setMenu(false);
    setBusy(true);
    setFailure(null);
    try {
      const request: RequestWakeRequest = {
        project: slug,
        ...(thread ? { thread_id: thread.id } : {}),
        ...(pick?.target_host !== undefined ? { target_host: pick.target_host } : {}),
        ...(pick?.profile !== undefined ? { profile: pick.profile } : {}),
      };
      const data = await client.requestWake(request);
      setSent(data.request_id);
      await onRefresh();
    } catch (cause) {
      setFailure(failureOf(cause).message || tx("wake.send_failed"));
    } finally {
      setBusy(false);
    }
  }

  const options = view?.options ?? [];
  const fallback = defaultWakeOption(project);
  const latest: WakeRequestState | undefined = view?.latest;
  const status: WakeStatus | undefined = sent && !projected ? "requested" : latest?.status;
  const offer = (view?.offer ?? false) && !(sent && !projected);
  const retry = status === "failed" && offer && latest !== undefined;

  return (
    <div
      ref={root}
      className={className ? `wake ${className}` : "wake"}
      role="group"
      aria-label={tx("wake.region")}
      data-status={status}
    >
      {offer && !retry ? (
        <span className="wake-split">
          <button
            type="button"
            className="btn sm wake-btn"
            disabled={!canMutate || busy}
            title={fallback ? tx("wake.default_target", { target: target(fallback) }) : undefined}
            onClick={() => void wake()}
          >
            <Power size={13} aria-hidden="true" />
            {tx("wake.action")}
          </button>
          {options.length > 1 ? (
            <button
              type="button"
              className="btn sm wake-more"
              aria-label={tx("wake.choose")}
              title={tx("wake.choose")}
              aria-haspopup="menu"
              aria-expanded={menu}
              disabled={!canMutate || busy}
              onClick={() => setMenu((open) => !open)}
            >
              <ChevronDown size={13} aria-hidden="true" />
            </button>
          ) : null}
          {menu ? (
            <span
              className="wake-menu"
              role="menu"
              aria-label={tx("wake.choose")}
              onKeyDown={(event) => {
                if (event.key !== "Escape") return;
                event.preventDefault();
                setMenu(false);
              }}
            >
              {options.map((option) => (
                <button
                  key={`${option.host}:${option.profile.id}`}
                  type="button"
                  role="menuitem"
                  className="wake-item"
                  onClick={() => void wake({ target_host: option.host, profile: option.profile.id })}
                >
                  <span className="wake-item-host" title={option.host}>
                    {host(option.host)}
                  </span>
                  <span className="wake-item-profile">{option.profile.label}</span>
                </button>
              ))}
            </span>
          ) : null}
        </span>
      ) : null}
      {offer && !retry && !status && fallback ? (
        <span className="wake-sub">{tx("wake.idle_hint", { target: target(fallback) })}</span>
      ) : null}
      {status ? (
        <span className="wake-status" role="status" data-status={status}>
          <span className="wake-dot" aria-hidden="true" />
          <span className="wake-text">{tx(STATUS_LABEL[status])}</span>
          {latest && status === latest.status ? <WakeWhere project={project} request={latest} host={host} /> : null}
          {latest?.detail && (status === "skipped" || status === "failed") ? (
            <code className="wake-detail">{latest.detail}</code>
          ) : null}
        </span>
      ) : null}
      {retry ? (
        <button
          type="button"
          className="btn sm wake-retry"
          disabled={!canMutate || busy}
          onClick={() =>
            void wake({
              ...(latest.target_host !== undefined ? { target_host: latest.target_host } : {}),
              ...(latest.profile !== undefined ? { profile: latest.profile } : {}),
            })
          }
        >
          <RotateCw size={13} aria-hidden="true" />
          {tx("wake.retry")}
        </button>
      ) : null}
      {failure ? (
        <span className="wake-err" role="alert">
          {failure}
        </span>
      ) : null}
    </div>
  );
}

function WakeWhere({
  project,
  request,
  host,
}: {
  project: ProjectState;
  request: WakeRequestState;
  host: (id: string) => string;
}) {
  const where = request.host ?? request.target_host;
  const profile = wakeProfileLabel(project, where, request.profile);
  const parts = [where ? host(where) : null, profile ?? null, request.automatic ? tx("wake.auto") : null].filter(
    (part): part is string => part !== null,
  );
  return parts.length ? <span className="wake-where">{parts.join(" · ")}</span> : null;
}
