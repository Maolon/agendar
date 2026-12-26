import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ClipboardEvent,
  type DragEvent,
  type KeyboardEvent,
  type MutableRefObject,
  type ReactNode,
} from "react";
import type {
  BlobRef,
  MailAttachment,
  MailImageExt,
  MailImageUpload,
  MailPostHandoff,
  MailPostThreadRef,
  ProjectState,
  Snapshot,
} from "../api/types";
import { tx } from "../i18n";
import {
  clearMailDraft,
  loadMailDraft,
  mailDraftKey,
  maxDraftImageSeq,
  restoreDraftFiles,
  saveMailDraft,
} from "../state/mailDrafts";
import {
  decodedSize,
  extForMime,
  imageFiles,
  MAIL_MAX_BODY,
  MAIL_MAX_IMAGE_BYTES,
  MAIL_MAX_IMAGES,
  readAsDataUrl,
  stripDataUrl,
} from "../state/mailbox";
import {
  atomicBackspaceRange,
  buildMentionCatalog,
  detectMentionTrigger,
  matchMentionCandidates,
  parseBodyTags,
  type MentionItem,
  type MentionKind,
  type MentionTrigger,
} from "../state/mentions";
import { shortcut } from "../state/shortcut";
import { DEFAULT_HANDOFF_HOPS, MAIL_MAX_ARTIFACTS, type ThreadChoice } from "../state/threadLinks";
import { Icon } from "./Icon";
import { ThreadPicker } from "./ThreadPicker";
import { shortProjectTitle } from "./TrayPopover";
import { ImageAnnotator, type Shape } from "./ImageAnnotator";
import { BlobImage } from "./OptionImages";

export interface DraftImage {
  id: string;
  original: string;
  dataUrl: string;
  ext: MailImageExt;
  shapes: Shape[];
}

export interface ComposedMail {
  body: string;
  images: MailImageUpload[];
  files?: { name: string; data_base64: string }[];
  reportIds: string[];
  kept: BlobRef[];
  attachmentsChanged: boolean;
  threadRefs: MailPostThreadRef[];
  handoff?: MailPostHandoff;
}

export function composedArtifacts(mail: ComposedMail): {
  files?: NonNullable<ComposedMail["files"]>;
  report_ids?: string[];
  thread_refs?: MailPostThreadRef[];
  handoff?: MailPostHandoff;
} {
  return {
    ...(mail.files?.length ? { files: mail.files } : {}),
    ...(mail.reportIds.length ? { report_ids: mail.reportIds } : {}),
    ...(mail.threadRefs.length ? { thread_refs: mail.threadRefs } : {}),
    ...(mail.handoff ? { handoff: mail.handoff } : {}),
  };
}

interface DraftHandoff {
  target: ThreadChoice;
  hops: number;
}

interface MailComposerProps {
  project: string;
  snapshot?: Snapshot | undefined;
  projectState?: ProjectState | undefined;
  placeholder: string;
  submitLabel: string;
  canMutate: boolean;
  initialBody?: string;
  existing?: MailAttachment[];
  threadId?: string | undefined;
  draftKey?: string | undefined;
  crossThread?: boolean;
  autoFocus?: boolean;
  rows?: number;
  compact?: boolean;
  suggestPlacement?: "up" | "down";
  tags?: ReactNode;
  tools?: ReactNode;
  onBackspaceAtStart?: () => boolean;
  onTriggerPick?: (item: MentionItem, trigger: MentionTrigger, isLeading: boolean) => boolean;
  insertTriggerRef?: MutableRefObject<((kind: MentionKind) => void) | null>;
  onSubmit: (mail: ComposedMail) => Promise<boolean>;
  onCancel?: () => void;
}

export function MailComposer({
  project,
  snapshot,
  projectState,
  placeholder,
  submitLabel,
  canMutate,
  initialBody = "",
  existing,
  threadId,
  draftKey: explicitDraftKey,
  crossThread,
  autoFocus = false,
  rows = 3,
  compact = false,
  suggestPlacement = "up",
  tags,
  tools,
  onBackspaceAtStart,
  onTriggerPick,
  insertTriggerRef,
  onSubmit,
  onCancel,
}: MailComposerProps) {
  const effectiveDraftKey = existing === undefined ? (explicitDraftKey ?? mailDraftKey(snapshot?.local.vault_id ?? "", project, threadId)) : null;
  const initialDraft = useRef(effectiveDraftKey ? loadMailDraft(effectiveDraftKey) : null);
  const startBody = initialDraft.current ? initialDraft.current.body : initialBody;
  const startDrafts = initialDraft.current ? initialDraft.current.drafts : [];
  const [body, setBody] = useState(startBody);
  const [caret, setCaret] = useState(startBody.length);
  const [attachments, setAttachments] = useState<File[]>(initialDraft.current?.files ?? []);
  const [restoringFiles, setRestoringFiles] = useState(Boolean(initialDraft.current?.pendingFiles?.length));
  const [drafts, setDrafts] = useState<DraftImage[]>(startDrafts);
  const [reportIds, setReportIds] = useState<string[]>(() => initialDraft.current?.reportIds ?? []);
  const [pickingReport, setPickingReport] = useState(false);
  const [threadRefs, setThreadRefs] = useState<ThreadChoice[]>(() => initialDraft.current?.threadRefs ?? []);
  const [handoff, setHandoff] = useState<DraftHandoff | null>(() => initialDraft.current?.handoff ?? null);
  const [pickingThread, setPickingThread] = useState<"ref" | "handoff" | null>(null);
  const [hops, setHops] = useState<number>(DEFAULT_HANDOFF_HOPS);
  const refMenuRef = useRef<HTMLSpanElement | null>(null);
  const handoffMenuRef = useRef<HTMLSpanElement | null>(null);
  const [kept, setKept] = useState<MailAttachment[]>(existing ?? []);
  const [annotating, setAnnotating] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [expanded, setExpanded] = useState(!compact || autoFocus || initialDraft.current !== null);
  const [activeIndex, setActiveIndex] = useState(0);
  const [dismissedKey, setDismissedKey] = useState<string | null>(null);
  const nextId = useRef(maxDraftImageSeq(startDrafts));
  const loadedDraftKey = useRef<string | null>(effectiveDraftKey);
  const prevProject = useRef(project);
  const fileRef = useRef<HTMLInputElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const mirrorRef = useRef<HTMLDivElement | null>(null);
  const reportMenuRef = useRef<HTMLSpanElement | null>(null);
  const pendingCaret = useRef<number | null>(null);

  const resolvedProject = projectState ?? snapshot?.state.projects[project];
  const availableReports = existing === undefined ? (resolvedProject?.reports ?? []) : [];
  const linksThreads = (crossThread ?? true) && existing === undefined && snapshot !== undefined;
  const current = useMemo(() => (threadId ? { project, threadId } : undefined), [project, threadId]);
  const pickedRefs = useMemo(
    () => threadRefs.map((ref) => ({ project: ref.project, threadId: ref.threadId })),
    [threadRefs],
  );
  const selectedReports = useMemo(
    () =>
      reportIds
        .map((id) => availableReports.find((report) => report.id === id))
        .filter((report): report is NonNullable<typeof report> => report !== undefined),
    [reportIds, availableReports],
  );
  const rawTrigger = useMemo(() => detectMentionTrigger(body, caret), [body, caret]);
  const mentioning = rawTrigger !== null;
  const catalog = useMemo(
    () => mentioning ? buildMentionCatalog(snapshot, resolvedProject) : null,
    [mentioning, snapshot, resolvedProject],
  );
  const triggerKey = rawTrigger ? `${rawTrigger.kind}:${rawTrigger.start}` : null;
  const hasCatalogForTrigger = rawTrigger && catalog
    ? rawTrigger.kind === "#"
      ? catalog.projects.length > 0
      : catalog.steps.length > 0
    : false;
  const trigger = rawTrigger && hasCatalogForTrigger && dismissedKey !== triggerKey ? rawTrigger : null;
  const candidates = useMemo(
    () => (trigger && catalog ? matchMentionCandidates(catalog, trigger, 8) : []),
    [catalog, trigger],
  );
  const segments = useMemo(() => body ? parseBodyTags(body, resolvedProject, snapshot) : [], [body, resolvedProject, snapshot]);
  const hasInlineTags = segments.some((segment) => segment.kind !== "text");

  useEffect(() => {
    setActiveIndex(0);
  }, [trigger?.kind, trigger?.start, trigger?.query]);

  useEffect(() => {
    if (prevProject.current !== project) {
      prevProject.current = project;
      setReportIds([]);
      setPickingReport(false);
    }
  }, [project]);

  useEffect(() => {
    if (effectiveDraftKey === null) {
      loadedDraftKey.current = null;
      return;
    }
    if (loadedDraftKey.current !== effectiveDraftKey) {
      loadedDraftKey.current = effectiveDraftKey;
      const saved = loadMailDraft(effectiveDraftKey);
      const nextBody = saved ? saved.body : initialBody;
      const nextDrafts = saved ? saved.drafts : [];
      setBody(nextBody);
      setCaret(nextBody.length);
      setAttachments(saved?.files ?? []);
      setDrafts(nextDrafts);
      setReportIds(saved ? saved.reportIds : []);
      setThreadRefs(saved ? saved.threadRefs : []);
      setHandoff(saved ? saved.handoff : null);
      setPickingReport(false);
      setPickingThread(null);
      setAnnotating(null);
      setDismissedKey(null);
      nextId.current = Math.max(nextId.current, maxDraftImageSeq(nextDrafts));
      return;
    }
    saveMailDraft(effectiveDraftKey, { body, drafts, files: attachments, reportIds, threadRefs, handoff });
  }, [effectiveDraftKey, body, drafts, attachments, reportIds, threadRefs, handoff, initialBody]);

  useEffect(() => {
    if (effectiveDraftKey === null || !loadMailDraft(effectiveDraftKey)?.pendingFiles?.length) {
      setRestoringFiles(false);
      return;
    }
    let shown = true;
    setRestoringFiles(true);
    void restoreDraftFiles(effectiveDraftKey).then(({ files, lost }) => {
      if (!shown) return;
      if (files.length) setAttachments((current) => [...files, ...current]);
      if (lost.length) setError(tx("mb.files_lost", { names: lost.join(", ") }));
      setRestoringFiles(false);
    });
    return () => {
      shown = false;
    };
  }, [effectiveDraftKey]);

  useEffect(() => {
    if (!pickingReport) return;
    function onPointerDown(event: MouseEvent): void {
      if (!reportMenuRef.current?.contains(event.target as Node | null)) setPickingReport(false);
    }
    function onKey(event: globalThis.KeyboardEvent): void {
      if (event.key === "Escape") {
        event.preventDefault();
        setPickingReport(false);
      }
    }
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [pickingReport]);

  useEffect(() => {
    if (!rawTrigger && dismissedKey !== null) setDismissedKey(null);
  }, [rawTrigger, dismissedKey]);

  const clampedIndex = candidates.length ? Math.min(activeIndex, candidates.length - 1) : 0;

  useLayoutEffect(() => {
    const pos = pendingCaret.current;
    if (pos === null) return;
    pendingCaret.current = null;
    const ta = textareaRef.current;
    if (!ta) return;
    ta.focus();
    ta.setSelectionRange(pos, pos);
  }, [body, caret]);

  function focusAt(position: number): void {
    pendingCaret.current = position;
    setCaret(position);
  }

  useEffect(() => {
    if (!insertTriggerRef) return;
    insertTriggerRef.current = (kind: MentionKind) => {
      setExpanded(true);
      setDismissedKey(null);
      const ta = textareaRef.current;
      const start = ta?.selectionStart ?? body.length;
      const end = ta?.selectionEnd ?? start;
      const prev = body[start - 1];
      const pad = prev && /[A-Za-z0-9_/:]/.test(prev) ? " " : "";
      const next = `${body.slice(0, start)}${pad}${kind}${body.slice(end)}`;
      const nextCaret = start + pad.length + 1;
      setBody(next);
      focusAt(nextCaret);
    };
    return () => {
      insertTriggerRef.current = null;
    };
  }, [insertTriggerRef, body]);

  function pickCandidate(item: MentionItem): void {
    if (!trigger) return;
    const isLeading = body.slice(0, trigger.start).trim() === "";
    const handled = onTriggerPick?.(item, trigger, isLeading) ?? false;
    setDismissedKey(null);
    if (handled) {
      const after = body.slice(trigger.end);
      const trimSpace = trigger.start === 0 && after.startsWith(" ") ? after.slice(1) : after;
      const next = `${body.slice(0, trigger.start)}${trimSpace}`;
      setBody(next);
      focusAt(trigger.start);
      return;
    }
    const after = body.slice(trigger.end);
    const space = after.startsWith(" ") ? "" : " ";
    const inserted = `${item.token}${space}`;
    const next = `${body.slice(0, trigger.start)}${inserted}${after}`;
    const nextCaret = trigger.start + inserted.length;
    setBody(next);
    focusAt(nextCaret);
  }

  const imageTotal = kept.length + drafts.length;
  const artifactTotal = attachments.length + selectedReports.length + threadRefs.length + (handoff ? 1 : 0);
  const artifactsFull = artifactTotal >= MAIL_MAX_ARTIFACTS;
  const empty = !body.trim() && imageTotal === 0 && artifactTotal === 0;
  const handoffNeedsText = handoff !== null && !body.trim();
  const tooLong = body.trim().length > MAIL_MAX_BODY;
  const attachmentsChanged = drafts.length > 0 || kept.length !== (existing?.length ?? 0);

  function toggleReport(id: string): void {
    setReportIds((current) => {
      if (current.includes(id)) return current.filter((item) => item !== id);
      if (current.length >= MAIL_MAX_IMAGES || artifactsFull) return current;
      return [...current, id];
    });
    setPickingReport(false);
  }

  async function addFiles(files: File[]): Promise<void> {
    if (!files.length || busy) return;
    setError(null);
    if (existing === undefined) {
      const annotatable = (file: File) => extForMime(file.type) && file.size <= MAIL_MAX_IMAGE_BYTES;
      const other = files.filter((file) => !annotatable(file));
      const available = MAIL_MAX_ARTIFACTS - artifactTotal;
      if (other.length > available) setError(tx("xt.full", { n: MAIL_MAX_ARTIFACTS }));
      const valid = other.filter((file) => file.size > 0 && file.size <= 50 * 1024 * 1024);
      if (valid.length !== other.length) setError(tx("mb.file_size"));
      if (valid.length) setAttachments((current) => [...current, ...valid.slice(0, available)]);
      files = files.filter(annotatable);
      if (!files.length) return;
    }
    const room = MAIL_MAX_IMAGES - imageTotal;
    if (room <= 0) {
      setError(tx("mb.too_many", { n: MAIL_MAX_IMAGES }));
      return;
    }
    const added: DraftImage[] = [];
    for (const file of files.slice(0, room)) {
      const ext = extForMime(file.type);
      if (!ext) {
        setError(tx("mb.bad_type"));
        continue;
      }
      if (file.size > MAIL_MAX_IMAGE_BYTES) {
        setError(tx("mb.too_big"));
        continue;
      }
      try {
        const dataUrl = await readAsDataUrl(file);
        if (!dataUrl || decodedSize(dataUrl) > MAIL_MAX_IMAGE_BYTES) {
          setError(tx("mb.too_big"));
          continue;
        }
        nextId.current += 1;
        added.push({ id: `d${nextId.current}`, original: dataUrl, dataUrl, ext, shapes: [] });
      } catch {
        setError(tx("mb.read_failed"));
      }
    }
    if (files.length > room) setError(tx("mb.too_many", { n: MAIL_MAX_IMAGES }));
    if (added.length) setDrafts((current) => [...current, ...added].slice(0, MAIL_MAX_IMAGES - kept.length));
  }

  function onPaste(event: ClipboardEvent<HTMLElement>): void {
    const files = event.clipboardData.files.length ? Array.from(event.clipboardData.files) : imageFiles(event.clipboardData.items);
    if (!files.length) return;
    if (!event.clipboardData.getData("text/plain")) event.preventDefault();
    void addFiles(files);
  }

  function hasFiles(event: DragEvent<HTMLElement>): boolean {
    return Array.from(event.dataTransfer?.types ?? []).includes("Files");
  }

  function onDrop(event: DragEvent<HTMLElement>): void {
    if (!hasFiles(event)) return;
    event.preventDefault();
    setDragging(false);
    void addFiles(Array.from(event.dataTransfer.files));
  }

  function addThreadRef(choice: ThreadChoice): void {
    setThreadRefs((current) =>
      current.some((ref) => ref.project === choice.project && ref.threadId === choice.threadId) || artifactsFull
        ? current
        : [...current, choice],
    );
    setPickingThread(null);
    textareaRef.current?.focus();
  }

  function pickHandoff(choice: ThreadChoice): void {
    setHandoff({ target: choice, hops });
    setPickingThread(null);
    textareaRef.current?.focus();
  }

  async function submit(): Promise<void> {
    if (busy || restoringFiles || empty || tooLong || handoffNeedsText || !canMutate) return;
    setBusy(true);
    setError(null);
    const sentImages = new Set(drafts.map((draft) => draft.id));
    try {
      const sent = await onSubmit({
        body: body.trim(),
        ...(attachments.length ? { files: await Promise.all(attachments.map(async (file) => ({
          name: file.name, data_base64: stripDataUrl(await readAsDataUrl(file)),
        }))) } : {}),
        images: drafts.map((draft) => ({ data_base64: stripDataUrl(draft.dataUrl), ext: draft.ext })),
        reportIds: selectedReports.map((report) => report.id),
        kept: kept.map((attachment) => attachment.blob),
        attachmentsChanged,
        threadRefs: threadRefs.map((ref) => ({ project: ref.project, thread_id: ref.threadId })),
        ...(handoff
          ? { handoff: { to_project: handoff.target.project, to_thread: handoff.target.threadId, max_hops: handoff.hops } }
          : {}),
      });
      if (sent) {
        if (effectiveDraftKey) clearMailDraft(effectiveDraftKey);
        if (loadedDraftKey.current !== effectiveDraftKey) return;
        setBody("");
        setCaret(0);
        setDismissedKey(null);
        setAttachments([]);
        setDrafts((current) => current.filter((draft) => !sentImages.has(draft.id)));
        setReportIds([]);
        setPickingReport(false);
        setThreadRefs([]);
        setHandoff(null);
        setPickingThread(null);
        if (compact) setExpanded(false);
      }
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : tx("mb.send_failed"));
    } finally {
      setBusy(false);
    }
  }

  function onKeyDown(event: KeyboardEvent<HTMLTextAreaElement>): void {
    if (event.nativeEvent.isComposing || busy) return;

    if (trigger) {
      if (event.key === "ArrowDown" && candidates.length) {
        event.preventDefault();
        setActiveIndex((current) => (current + 1) % candidates.length);
        return;
      }
      if (event.key === "ArrowUp" && candidates.length) {
        event.preventDefault();
        setActiveIndex((current) => (current - 1 + candidates.length) % candidates.length);
        return;
      }
      if ((event.key === "Enter" || event.key === "Tab") && !event.metaKey && !event.ctrlKey && candidates.length) {
        event.preventDefault();
        pickCandidate(candidates[clampedIndex]!);
        return;
      }
      if (event.key === "Escape") {
        event.preventDefault();
        event.nativeEvent.preventDefault();
        event.stopPropagation();
        setDismissedKey(triggerKey);
        return;
      }
    }

    if (event.key === "Backspace") {
      const ta = event.currentTarget;
      const start = ta.selectionStart ?? caret;
      const end = ta.selectionEnd ?? start;
      if (start === end) {
        if (start === 0) {
          if (selectedReports.length) {
            event.preventDefault();
            const last = selectedReports[selectedReports.length - 1]!.id;
            setReportIds((current) => current.filter((item) => item !== last));
            return;
          }
          if (threadRefs.length) {
            event.preventDefault();
            setThreadRefs((current) => current.slice(0, -1));
            return;
          }
          if (onBackspaceAtStart?.()) {
            event.preventDefault();
            return;
          }
        }
        const range = atomicBackspaceRange(body, start, resolvedProject, snapshot);
        if (range) {
          event.preventDefault();
          const next = `${body.slice(0, range[0])}${body.slice(range[1])}`;
          setBody(next);
          focusAt(range[0]);
          return;
        }
      }
    }

    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      void submit();
      return;
    }
    if (event.key === "Escape" && onCancel) {
      event.preventDefault();
      event.nativeEvent.preventDefault();
      onCancel();
    }
  }

  const target = drafts.find((draft) => draft.id === annotating);
  const showBar = expanded || !empty || !!error;

  return (
    <div
      className={compact ? "mc compact" : "mc"}
      data-open={showBar ? "true" : undefined}
      data-dragging={dragging ? "true" : undefined}
      onDragOver={(event) => {
        if (!hasFiles(event)) return;
        event.preventDefault();
        setDragging(true);
      }}
      onDragLeave={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDragging(false);
      }}
      onDrop={onDrop}
    >
      {handoff ? (
        <div className="mc-handoff" inert={busy} data-handoff={`${handoff.target.project}/${handoff.target.threadId}`}>
          <Icon name="corner-up-right" size={13} />
          <span className="mc-handoff-t">
            {tx("xt.ho.banner", {
              project: shortProjectTitle(handoff.target.projectTitle),
              title: handoff.target.title,
            })}
          </span>
          <span className="mc-handoff-hops">{tx("xt.ho.banner_hops", { n: handoff.hops })}</span>
          <button
            type="button"
            className="cc-tag-x"
            aria-label={tx("xt.ho.remove")}
            title={tx("xt.ho.remove")}
            onClick={() => setHandoff(null)}
          >
            <Icon name="x" size={11} />
          </button>
        </div>
      ) : null}
      {tags || attachments.length || selectedReports.length || threadRefs.length ? (
        <div className="mc-tags" inert={busy}>
          {tags}
          {attachments.map((file, index) => (
            <span key={`${index}:${file.name}`} className="cc-tag report" title={file.name}>
              <Icon name="file-text" size={11} />
              <span className="cc-tag-lbl">{file.name}</span>
              <button type="button" className="cc-tag-x" aria-label={tx("mb.remove_file", { name: file.name })}
                onClick={() => setAttachments((current) => current.filter((_, i) => i !== index))}>
                <Icon name="x" size={11} />
              </button>
            </span>
          ))}
          {selectedReports.map((report) => (
            <span key={report.id} className="cc-tag report" data-report={report.id} title={report.title}>
              <span className="cc-tag-sym" aria-hidden="true">
                <Icon name="file-text" size={11} />
              </span>
              <span className="cc-tag-lbl">{report.title}</span>
              <button
                type="button"
                className="cc-tag-x"
                aria-label={tx("mb.remove_report")}
                title={tx("mb.remove_report")}
                onClick={() => setReportIds((current) => current.filter((item) => item !== report.id))}
              >
                <Icon name="x" size={11} />
              </button>
            </span>
          ))}
          {threadRefs.map((ref) => (
            <span
              key={`${ref.project}/${ref.threadId}`}
              className="cc-tag xref"
              data-thread-ref={`${ref.project}/${ref.threadId}`}
              title={`#${ref.project} · ${ref.title}`}
            >
              <span className="cc-tag-sym" aria-hidden="true">
                <Icon name="link" size={11} />
              </span>
              <span className="cc-tag-lbl">{`#${shortProjectTitle(ref.projectTitle)} · ${ref.title}`}</span>
              <button
                type="button"
                className="cc-tag-x"
                aria-label={tx("xt.ref.remove", { title: ref.title })}
                title={tx("xt.ref.remove", { title: ref.title })}
                onClick={() =>
                  setThreadRefs((current) =>
                    current.filter((item) => !(item.project === ref.project && item.threadId === ref.threadId)),
                  )
                }
              >
                <Icon name="x" size={11} />
              </button>
            </span>
          ))}
        </div>
      ) : null}
      <div className="mc-ed" data-tags={hasInlineTags ? "true" : undefined}>
        <div ref={mirrorRef} className="mc-hl" aria-hidden="true">
          {segments.map((segment, index) =>
            segment.kind === "text" ? (
              <span key={index}>{segment.text}</span>
            ) : (
              <mark key={index} className={`mc-tag mc-tag-${segment.kind === "project" ? "proj" : segment.kind}`}>
                {segment.raw}
              </mark>
            ),
          )}
          {body.endsWith("\n") ? "\u200b" : null}
        </div>
        <textarea
          ref={textareaRef}
          className="mc-body"
          value={body}
          readOnly={busy}
          placeholder={placeholder}
          aria-label={placeholder}
          aria-expanded={trigger ? true : undefined}
          aria-autocomplete={trigger ? "list" : undefined}
          rows={rows}
          autoFocus={autoFocus}
          onFocus={() => setExpanded(true)}
          onChange={(event) => {
            setBody(event.target.value);
            setCaret(event.target.selectionStart ?? event.target.value.length);
            setDismissedKey(null);
          }}
          onSelect={(event) => setCaret(event.currentTarget.selectionStart ?? body.length)}
          onClick={(event) => setCaret(event.currentTarget.selectionStart ?? body.length)}
          onKeyUp={(event) => setCaret(event.currentTarget.selectionStart ?? body.length)}
          onScroll={(event) => {
            if (mirrorRef.current) mirrorRef.current.scrollTop = event.currentTarget.scrollTop;
          }}
          onPaste={onPaste}
          onKeyDown={onKeyDown}
        />
      </div>
      {trigger ? (
        <div
          className={`mc-suggest ${suggestPlacement}`}
          inert={busy}
          role="listbox"
          aria-label={trigger.kind === "#" ? tx("mb.tag_channels") : tx("mb.tag_steps")}
        >
          <div className="mc-suggest-h">
            <span>{trigger.kind === "#" ? `# ${tx("mb.tag_channels")}` : `@ ${tx("mb.tag_steps")}`}</span>
            <span className="mc-suggest-hint">↑↓ · ↵ · Esc</span>
          </div>
          {candidates.length ? (
            <ul className="mc-suggest-list">
              {candidates.map((item, index) => (
                <li key={item.id} role="option" aria-selected={index === clampedIndex}>
                  <button
                    type="button"
                    className="mc-suggest-opt"
                    data-active={index === clampedIndex ? "true" : undefined}
                    onMouseDown={(event) => event.preventDefault()}
                    onMouseEnter={() => setActiveIndex(index)}
                    onClick={() => pickCandidate(item)}
                  >
                    <span className="mc-suggest-sym" data-tone={item.tone}>
                      {item.kind}
                    </span>
                    <span className="mc-suggest-lbl">{item.label}</span>
                    {item.meta ? <span className="mc-suggest-meta">{item.meta}</span> : null}
                  </button>
                </li>
              ))}
            </ul>
          ) : (
            <div className="mc-suggest-empty">{tx("mb.tag_empty")}</div>
          )}
        </div>
      ) : null}
      {imageTotal ? (
        <ul className="mc-thumbs" inert={busy} aria-label={tx("mb.images")}>
          {kept.map((attachment) => (
            <li key={`${attachment.blob.sha256}.${attachment.blob.ext}`} className="mc-thumb">
              <BlobImage project={project} blob={attachment.blob} alt={attachment.caption ?? ""} />
              <button
                type="button"
                className="mc-x"
                aria-label={tx("mb.remove_image")}
                onClick={() => setKept((current) => current.filter((item) => item !== attachment))}
              >
                <Icon name="x" size={12} />
              </button>
            </li>
          ))}
          {drafts.map((draft, index) => (
            <li key={draft.id} className="mc-thumb" data-marked={draft.shapes.length ? "true" : undefined}>
              <img
                src={draft.dataUrl}
                alt={tx("mb.draft_image", { n: kept.length + index + 1 })}
                draggable={false}
                onDoubleClick={() => setAnnotating(draft.id)}
              />
              <button
                type="button"
                className="mc-annotate"
                aria-label={tx("mb.annotate_n", { n: kept.length + index + 1 })}
                title={tx("mb.annotate")}
                onClick={() => setAnnotating(draft.id)}
              >
                <Icon name="pen-tool" size={12} />
              </button>
              <button
                type="button"
                className="mc-x"
                aria-label={tx("mb.remove_image")}
                onClick={() => setDrafts((current) => current.filter((item) => item.id !== draft.id))}
              >
                <Icon name="x" size={12} />
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      <div className="mc-bar" hidden={!showBar} inert={busy}>
        <button
          type="button"
          className="icon-btn mc-attach"
          aria-label={tx("mb.attach")}
          title={tx("mb.attach_hint")}
          disabled={imageTotal >= MAIL_MAX_IMAGES && (existing !== undefined || artifactsFull)}
          onClick={() => fileRef.current?.click()}
        >
          <Icon name="paperclip" size={15} />
        </button>
        <input
          ref={fileRef}
          type="file"
          accept={existing === undefined ? undefined : "image/png,image/jpeg,image/webp"}
          multiple
          hidden
          data-testid="mail-file"
          onChange={(event) => {
            void addFiles(Array.from(event.target.files ?? []));
            event.target.value = "";
          }}
        />
        {availableReports.length ? (
          <span ref={reportMenuRef} className="cc-tag-wrap mc-report-wrap">
            <button
              type="button"
              className="icon-btn mc-attach"
              aria-label={tx("mb.attach_report")}
              title={tx("mb.attach_report")}
              aria-haspopup="listbox"
              aria-expanded={pickingReport}
              onClick={() => setPickingReport((open) => !open)}
            >
              <Icon name="file-text" size={15} />
            </button>
            {pickingReport ? (
              <ul
                className={`cc-tag-menu mc-report-menu ${suggestPlacement}`}
                role="listbox"
                aria-label={tx("mb.reports_menu")}
              >
                {availableReports.map((report) => {
                  const picked = reportIds.includes(report.id);
                  return (
                    <li key={report.id} role="option" aria-selected={picked}>
                      <button
                        type="button"
                        className="mc-suggest-opt"
                        data-active={picked ? "true" : undefined}
                        onClick={() => toggleReport(report.id)}
                      >
                        <span className="mc-suggest-sym" data-tone={picked ? "done" : undefined}>
                          <Icon name={picked ? "check" : "file-text"} size={12} />
                        </span>
                        <span className="mc-suggest-lbl">{report.title}</span>
                        {report.domain ? <span className="mc-suggest-meta">{report.domain}</span> : null}
                      </button>
                    </li>
                  );
                })}
              </ul>
            ) : null}
          </span>
        ) : null}
        {linksThreads ? (
          <>
            <span ref={refMenuRef} className="cc-tag-wrap xt-wrap">
              <button
                type="button"
                className="icon-btn mc-attach"
                aria-label={tx("xt.ref.button")}
                title={artifactsFull ? tx("xt.full", { n: MAIL_MAX_ARTIFACTS }) : tx("xt.ref.button")}
                aria-haspopup="dialog"
                aria-expanded={pickingThread === "ref"}
                data-on={threadRefs.length ? "true" : undefined}
                disabled={artifactsFull}
                onClick={() => setPickingThread((open) => (open === "ref" ? null : "ref"))}
              >
                <Icon name="link" size={15} />
              </button>
              {pickingThread === "ref" ? (
                <ThreadPicker
                  snapshot={snapshot}
                  label={tx("xt.ref.menu")}
                  exclude={current}
                  picked={pickedRefs}
                  placement={suggestPlacement}
                  within={refMenuRef}
                  onPick={addThreadRef}
                  onClose={() => setPickingThread(null)}
                />
              ) : null}
            </span>
            {canMutate ? (
              <span ref={handoffMenuRef} className="cc-tag-wrap xt-wrap">
                <button
                  type="button"
                  className="icon-btn mc-attach"
                  aria-label={tx("xt.ho.button")}
                  title={artifactsFull && !handoff ? tx("xt.full", { n: MAIL_MAX_ARTIFACTS }) : tx("xt.ho.button")}
                  aria-haspopup="dialog"
                  aria-expanded={pickingThread === "handoff"}
                  data-on={handoff ? "true" : undefined}
                  disabled={artifactsFull && !handoff}
                  onClick={() => setPickingThread((open) => (open === "handoff" ? null : "handoff"))}
                >
                  <Icon name="corner-up-right" size={15} />
                </button>
                {pickingThread === "handoff" ? (
                  <ThreadPicker
                    snapshot={snapshot}
                    label={tx("xt.ho.menu")}
                    exclude={current}
                    openOnly
                    placement={suggestPlacement}
                    within={handoffMenuRef}
                    hops={{
                      value: hops,
                      onChange: (next) => {
                        setHops(next);
                        setHandoff((draft) => (draft ? { ...draft, hops: next } : draft));
                      },
                    }}
                    onPick={pickHandoff}
                    onClose={() => setPickingThread(null)}
                  />
                ) : null}
              </span>
            ) : null}
          </>
        ) : null}
        {tools}
        {imageTotal ? <span className="mc-count">{`${imageTotal}/${MAIL_MAX_IMAGES}`}</span> : null}
        {error ? (
          <span className="mc-err" role="alert">
            {error}
          </span>
        ) : tooLong ? (
          <span className="mc-err" role="alert">
            {tx("mb.too_long", { n: MAIL_MAX_BODY })}
          </span>
        ) : handoffNeedsText ? (
          <span className="mc-hint">{tx("xt.ho.needs_text")}</span>
        ) : null}
        <span className="mc-end">
          {onCancel ? (
            <button type="button" className="btn sm ghost" onClick={onCancel} disabled={busy}>
              {tx("mb.cancel")}
            </button>
          ) : null}
          <button
            type="button"
            className="btn sm primary mc-send"
            aria-label={submitLabel}
            title={`${submitLabel} ${shortcut("mod+enter")}`}
            disabled={busy || restoringFiles || empty || tooLong || handoffNeedsText || !canMutate || (existing !== undefined && !attachmentsChanged && body.trim() === initialBody.trim())}
            onClick={() => void submit()}
          >
            <Icon name="send" size={13} />
            <span className="mc-send-lbl">{submitLabel}</span>
            <kbd>{shortcut("mod+enter")}</kbd>
          </button>
        </span>
      </div>
      {target ? (
        <ImageAnnotator
          src={target.original}
          initialShapes={target.shapes}
          onCancel={() => setAnnotating(null)}
          onApply={({ dataUrl, shapes }) => {
            setDrafts((current) =>
              current.map((draft) =>
                draft.id === target.id ? { ...draft, dataUrl, ext: "png", shapes } : draft,
              ),
            );
            setAnnotating(null);
          }}
        />
      ) : null}
    </div>
  );
}
