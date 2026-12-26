import { useState, type ReactNode } from "react";
import { useClient } from "../api/store";
import type { BlobRef } from "../api/types";
import { tx } from "../i18n";
import { isMac } from "../state/shortcut";
import { Icon } from "./Icon";

export function MailFile({ project, messageId, blob, name, children }: {
  project: string;
  messageId: string | undefined;
  blob: BlobRef;
  name?: string;
  children?: ReactNode;
}) {
  const client = useClient();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const reveal = isMac() ? tx("mb.finder") : tx("mb.folder");
  async function run(action: "open" | "reveal") {
    if (!messageId || busy) return;
    setError("");
    setBusy(true);
    try {
      await client.mailFile({ project, message_id: messageId, blob, action, ...(name ? { name } : {}) });
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : tx("mb.open_failed"));
    } finally {
      setBusy(false);
    }
  }
  return <span className="ma-file-row">
    {children ?? (name && <button type="button" className="ma-card ma-report" disabled={busy}
      title={tx("mb.external", { name })} onClick={() => void run("open")}>
      <Icon name="paperclip" size={14} />
      <bdi className="ma-title">{name}</bdi>
      <Icon name="arrow-up-right" size={14} />
    </button>)}
    {messageId && <button type="button" className="icon-btn ma-reveal" title={reveal} aria-label={reveal}
      disabled={busy} onClick={() => void run("reveal")}><Icon name="folder-open" size={15} /></button>}
    {error && <span role="alert">{error}</span>}
  </span>;
}
