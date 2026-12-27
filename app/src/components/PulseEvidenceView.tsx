import { Skeleton } from "./Skeleton";
import { useRef, useState, type ReactNode } from "react";
import { PresenceSurface } from "../motion";
import type { PulseEvidence } from "../api/types";
import { useMediaBlob } from "../hooks/useBlob";
import { useNearViewport } from "../hooks/useNearViewport";
import { tx } from "../i18n";
import { mediaUrl } from "../state/delivery";
import { evidenceImageItems } from "../state/evidenceGallery";
import { MailFile } from "./MailFile";
import { CopiedNote, useCopy } from "./CopyText";
import { Icon } from "./Icon";
import { MediaViewer } from "./MediaViewer";

export const SNIPPET_FOLDED = 3;
export const SNIPPET_MAX = 12;

export function refTail(value: string): string {
  if (!/^(\/|~\/|[A-Za-z]:[\\/])/.test(value)) return value;
  const parts = value.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? value;
}

function shortRef(kind: string, value: string): string {
  const tail = refTail(value);
  return kind === "commit" && /^[0-9a-f]{10,}$/i.test(tail) ? tail.slice(0, 9) : tail;
}

export function safeHttps(value: string): string | null {
  try {
    const url = new URL(value);
    return url.protocol === "https:" ? url.href : null;
  } catch {
    return null;
  }
}

export function evidenceLabel(evidence: PulseEvidence): string {
  switch (evidence.kind) {
    case "check":
      return `${evidence.passed ? "✓" : "✗"} ${evidence.label}`;
    case "ref":
      return evidence.label ?? `${evidence.ref_kind} ${shortRef(evidence.ref_kind, evidence.value)}`;
    case "snippet":
      return evidence.title ?? evidence.text.split("\n")[0]!.slice(0, 60);
    case "image":
      return evidence.alt;
  }
}

export function PulseEvidenceList({
  messageId,
  project,
  evidence,
  onOpenImage,
}: {
  project: string;
  messageId?: string | undefined;
  evidence: PulseEvidence[];
  onOpenImage?: ((ordinal: number) => void) | undefined;
}) {
  const [viewing, setViewing] = useState<number | null>(null);
  if (!evidence.length) return null;
  const images = evidenceImageItems(evidence);
  let seen = 0;
  const ordinals = evidence.map((piece) => (piece.kind === "image" ? seen++ : -1));
  return (
    <span className="pev-list" aria-label={tx("pev.evidence")}>
      {evidence.map((piece, index) => {
        const ordinal = ordinals[index]!;
        const item = (
          <PulseEvidenceItem
            key={index}
            project={project}
            evidence={piece}
            onOpen={() => (onOpenImage ? onOpenImage(ordinal) : setViewing(ordinal))}
          />
        );
        return messageId && piece.kind === "image" ? (
          <MailFile key={index} project={project} messageId={messageId} blob={piece.blob}>{item}</MailFile>
        ) : item;
      })}
      <PresenceSurface open={viewing !== null && images.length > 0} preset="modal" panelSelector=".mv-body" as="span" portal>
        {viewing !== null && images.length ? (
          <MediaViewer project={project} items={images} start={viewing} onClose={() => setViewing(null)} />
        ) : null}
      </PresenceSurface>
    </span>
  );
}

function PulseEvidenceItem({
  project,
  evidence,
  onOpen,
}: {
  project: string;
  evidence: PulseEvidence;
  onOpen: () => void;
}) {
  switch (evidence.kind) {
    case "check":
      return (
        <span className={`pev pev-check ${evidence.passed ? "pass" : "fail"}`} data-pev="check">
          <Icon name={evidence.passed ? "check" : "x"} />
          <span className="pev-label">{evidence.label}</span>
          <span className="pev-verdict">{evidence.passed ? tx("pev.pass") : tx("pev.fail")}</span>
          {evidence.summary ? (
            <span className="pev-sum" title={evidence.summary}>
              {evidence.summary}
            </span>
          ) : null}
        </span>
      );
    case "ref":
      return <RefChip evidence={evidence} />;
    case "snippet":
      return <Snippet evidence={evidence} />;
    case "image":
      return <ImageThumb project={project} evidence={evidence} onOpen={onOpen} />;
  }
}

function RefChip({ evidence }: { evidence: Extract<PulseEvidence, { kind: "ref" }> }) {
  const href = evidence.ref_kind === "url" ? safeHttps(evidence.value) : null;
  const body = (
    <>
      <span className="pev-kind">{evidence.ref_kind}</span>
      <span className="pev-val">{evidence.label ?? shortRef(evidence.ref_kind, evidence.value)}</span>
    </>
  );
  if (href) {
    return (
      <a
        className="pev pev-ref"
        data-pev="ref"
        href={href}
        target="_blank"
        rel="noopener noreferrer"
        title={`${evidence.value} · ${tx("pev.external")}`}
      >
        {body}
        <Icon name="link" />
      </a>
    );
  }
  if (evidence.ref_kind === "commit") return <CommitChip evidence={evidence}>{body}</CommitChip>;
  return (
    <span className="pev pev-ref" data-pev="ref" title={refTail(evidence.value)}>
      {body}
    </span>
  );
}

function CommitChip({
  evidence,
  children,
}: {
  evidence: Extract<PulseEvidence, { kind: "ref" }>;
  children: ReactNode;
}) {
  const value = refTail(evidence.value);
  const { copied, copy } = useCopy(value);
  return (
    <button
      type="button"
      className="pev pev-ref pev-copy"
      data-pev="ref"
      title={tx("copy.title", { x: value })}
      data-copied={copied ? "" : undefined}
      onClick={copy}
    >
      {children}
      <CopiedNote copied={copied} />
    </button>
  );
}

function Snippet({ evidence }: { evidence: Extract<PulseEvidence, { kind: "snippet" }> }) {
  const [open, setOpen] = useState(false);
  const lines = evidence.text.split("\n");
  const shown = lines.slice(0, open ? SNIPPET_MAX : SNIPPET_FOLDED);
  const more = Math.min(lines.length, SNIPPET_MAX) - SNIPPET_FOLDED;
  return (
    <span className="pev pev-snip" data-pev="snippet">
      {evidence.title ? <span className="pev-snip-t">{evidence.title}</span> : null}
      <pre className="pev-pre">{shown.join("\n")}</pre>
      {more > 0 ? (
        <button type="button" className="link pev-more" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? tx("pev.fewer_lines") : tx("pev.more_lines", { n: more })}
        </button>
      ) : null}
    </span>
  );
}

function ImageThumb({
  project,
  evidence,
  onOpen,
}: {
  project: string;
  evidence: Extract<PulseEvidence, { kind: "image" }>;
  onOpen: () => void;
}) {
  const placeholder = useRef<HTMLSpanElement | null>(null);
  const near = useNearViewport(placeholder);
  const { view, broken, onLoad, onError } = useMediaBlob(project, evidence.blob, near);
  if (broken || view.phase !== "ready" || !view.token) {
    return (
      <span ref={placeholder} className="pev pev-img empty" data-pev="image" title={evidence.alt}>
        <Icon name="eye" />
        <span className="pev-label">
          {!broken && view.phase === "loading" ? <Skeleton shape="line" label={tx("shell.loading")} /> : evidence.alt}
        </span>
      </span>
    );
  }
  return (
    <button
      type="button"
      className="pev pev-img"
      data-pev="image"
      aria-haspopup="dialog"
      aria-label={tx("pev.open_image", { x: evidence.alt })}
      onClick={onOpen}
    >
      <img
        src={mediaUrl(view.token)}
        alt={evidence.alt}
        loading="lazy"
        decoding="async"
        onLoad={onLoad}
        onError={onError}
      />
    </button>
  );
}
