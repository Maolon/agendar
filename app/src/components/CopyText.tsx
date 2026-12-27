import { useEffect, useRef, useState, type ReactNode } from "react";
import { tx } from "../i18n";

export function useCopy(value: string) {
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  async function copy(event: { stopPropagation: () => void }): Promise<void> {
    event.stopPropagation();
    try {
      await navigator.clipboard.writeText(value);
    } catch {
      return;
    }
    setCopied(true);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setCopied(false), 1400);
  }
  return { copied, copy: (event: { stopPropagation: () => void }) => void copy(event) };
}

export function CopiedNote({ copied }: { copied: boolean }) {
  return copied ? (
    <span className="copy-text-ok" role="status">
      {tx("action.copied")}
    </span>
  ) : null;
}

export function CopyText({
  value,
  label,
  className,
}: {
  value: string;
  label?: ReactNode;
  className?: string;
}) {
  const { copied, copy } = useCopy(value);
  return (
    <button
      type="button"
      className={className ? `copy-text ${className}` : "copy-text"}
      title={tx("copy.title", { x: value })}
      data-copied={copied ? "" : undefined}
      onClick={copy}
    >
      <span className="copy-text-v">{label ?? value}</span>
      <CopiedNote copied={copied} />
    </button>
  );
}
