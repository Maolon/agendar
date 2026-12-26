import type { MailThreadState } from "../api/types";
import { tx } from "../i18n";
import { threadOriginator } from "../state/mailbox";

export function OriginatorChip({ thread }: { thread: MailThreadState }) {
  const agent = threadOriginator(thread);
  if (!agent) return null;
  const label = tx("mb.started_by", { agent });
  return (
    <span className="mb-origin" aria-label={label} title={label}>
      <span className="mb-origin-dot" aria-hidden="true" />
      {agent}
    </span>
  );
}
