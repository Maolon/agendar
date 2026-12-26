import { useEffect, useRef, useState } from "react";
import type { ProjectState, Snapshot } from "../api/types";
import { useClient } from "../api/store";
import { tx } from "../i18n";
import type { MentionItem, MentionKind, MentionTrigger } from "../state/mentions";
import { PresenceSurface } from "../motion";
import { Icon } from "./Icon";
import {
  channelMetaDraftKey,
  clearChannelMetaDraft,
  hasMailDraft,
  loadChannelMetaDraft,
  mailDraftKey,
  saveChannelMetaDraft,
  type StoredChannelMetaDraft,
} from "../state/mailDrafts";
import { isTriageTag, MAX_MAIL_TAGS, orderTags, projectTags, withStandardTriageTags } from "../state/tags";
import { composedArtifacts, MailComposer, type ComposedMail } from "./MailComposer";
import { retriedRequests } from "../state/requests";
import { shortProjectTitle } from "./TrayPopover";

function draftedProject(saved: StoredChannelMetaDraft | null, draftKey: string): string | undefined {
  const written = saved !== null && (saved.node !== "" || saved.tags.length > 0 || hasMailDraft(draftKey));
  return written ? saved.project : undefined;
}

interface ChannelComposerProps {
  snapshot: Snapshot;
  project: string;
  channels?: ProjectState[];
  initialNode?: string;
  canMutate: boolean;
  autoFocus?: boolean;
  suggestPlacement?: "up" | "down";
  onSent: (project: string, threadId: string) => Promise<void> | void;
}

export function ChannelComposer({
  snapshot,
  project: initialProject,
  channels,
  initialNode,
  canMutate,
  autoFocus = false,
  suggestPlacement = "up",
  onSent,
}: ChannelComposerProps) {
  const client = useClient();
  const vault = snapshot.local.vault_id;
  const scope = channels ? "__all__" : initialProject;
  const metaKey = channelMetaDraftKey(vault, scope);
  const draftKey = mailDraftKey(vault, scope);
  const initialMeta = useRef(loadChannelMetaDraft(metaKey));
  const [picked, setPicked] = useState(() => draftedProject(initialMeta.current, draftKey) ?? initialProject);
  const slug = channels ? picked : initialProject;
  const destination = channels ? picked : undefined;
  const [node, setNode] = useState(() => initialNode ?? initialMeta.current?.node ?? "");
  const [pickingChannel, setPickingChannel] = useState(false);
  const request = useRef(retriedRequests());
  const insertTrigger = useRef<((kind: MentionKind) => void) | null>(null);
  const channelMenuRef = useRef<HTMLSpanElement | null>(null);
  const [selectedTags, setSelectedTags] = useState<string[]>(() => initialMeta.current?.tags ?? []);
  const [pickingTags, setPickingTags] = useState(false);
  const [tagError, setTagError] = useState<string | null>(null);
  const tagMenuRef = useRef<HTMLSpanElement | null>(null);
  const loadedMetaKey = useRef(metaKey);

  useEffect(() => {
    if (loadedMetaKey.current !== metaKey) {
      loadedMetaKey.current = metaKey;
      const saved = loadChannelMetaDraft(metaKey);
      setPicked(draftedProject(saved, draftKey) ?? initialProject);
      setNode(initialNode ?? saved?.node ?? "");
      setSelectedTags(saved?.tags ?? []);
      return;
    }
    saveChannelMetaDraft(metaKey, node, selectedTags, destination);
  }, [metaKey, draftKey, node, selectedTags, destination, initialNode, initialProject]);

  const project = snapshot.state.projects[slug];
  const linkedFeature = node ? project?.features[node] : undefined;
  const title = project ? shortProjectTitle(project.summary.title) : slug;
  const channelList = channels
    ? slug && !channels.some((item) => item.summary.slug === slug) && project
      ? [...channels, project]
      : channels
    : [];

  const tagChoices = withStandardTriageTags(projectTags(project)).slice(0, 10);
  for (const tag of selectedTags) {
    if (!tagChoices.some((entry) => entry.tag === tag)) tagChoices.push({ tag, threads: 0, open_threads: 0, last_used_at: "" });
  }
  const tagsFull = selectedTags.length >= MAX_MAIL_TAGS;

  function toggleTag(tag: string): void {
    setTagError(null);
    setSelectedTags((current) =>
      current.includes(tag) ? current.filter((item) => item !== tag) : current.length >= MAX_MAIL_TAGS ? current : orderTags([...current, tag]),
    );
  }

  useEffect(() => {
    if (!pickingTags) return;
    function onPointerDown(event: MouseEvent): void {
      if (!tagMenuRef.current?.contains(event.target as Node | null)) setPickingTags(false);
    }
    function onKey(event: KeyboardEvent): void {
      if (event.key === "Escape") {
        event.preventDefault();
        setPickingTags(false);
      }
    }
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [pickingTags]);

  useEffect(() => {
    if (!pickingChannel) return;
    function onPointerDown(event: MouseEvent): void {
      if (!channelMenuRef.current?.contains(event.target as Node | null)) setPickingChannel(false);
    }
    function onKey(event: KeyboardEvent): void {
      if (event.key === "Escape") {
        event.preventDefault();
        setPickingChannel(false);
      }
    }
    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [pickingChannel]);

  async function send(mail: ComposedMail): Promise<boolean> {
    if (!slug) return false;
    const data = await request.current({
        project: slug,
        ...(node ? { node } : {}),
        body: mail.body,
        ...(mail.images.length ? { images: mail.images } : {}),
        ...composedArtifacts(mail),
      }, (request) => client.mailPost(request));
    setNode("");
    setTagError(null);
    clearChannelMetaDraft(metaKey);
    const tags = orderTags(selectedTags);
    if (tags.length) {
      setSelectedTags([]);
      setPickingTags(false);
      try {
        await client.mailSetTags({ project: slug, thread_id: data.thread_id, tags });
      } catch (cause) {
        setTagError(tx("mb.compose_tags_failed", { error: cause instanceof Error ? cause.message : tx("mb.send_failed") }));
      }
    }
    await onSent(slug, data.thread_id);
    return true;
  }

  function handleTriggerPick(item: MentionItem, _trigger: MentionTrigger, isLeading: boolean): boolean {
    if (item.kind === "#") {
      if (channels && isLeading) {
        setPicked(item.id);
        setNode("");
        return true;
      }
      return false;
    }
    if (isLeading) {
      setNode(item.id);
      return true;
    }
    if (!node) setNode(item.id);
    return false;
  }

  const tags =
    channels || node || selectedTags.length ? (
      <>
        {channels ? (
          <span ref={channelMenuRef} className="cc-tag-wrap">
            <button
              type="button"
              className="cc-tag proj"
              aria-label={tx("mb.channel")}
              aria-haspopup="listbox"
              aria-expanded={pickingChannel}
              onClick={() => setPickingChannel((open) => !open)}
            >
              <span className="cc-tag-sym" aria-hidden="true">
                #
              </span>
              <span className="cc-tag-lbl">{title}</span>
              <span className="cc-tag-caret" aria-hidden="true">
                ▾
              </span>
            </button>
            {pickingChannel ? (
              <ul
                className={`cc-tag-menu ${suggestPlacement}`}
                role="listbox"
                aria-label={tx("mb.channel")}
              >
                {channelList.map((item) => {
                  const itemSlug = item.summary.slug;
                  const itemTitle = shortProjectTitle(item.summary.title);
                  const selected = itemSlug === slug;
                  return (
                    <li key={itemSlug} role="option" aria-selected={selected}>
                      <button
                        type="button"
                        className="mc-suggest-opt"
                        data-active={selected ? "true" : undefined}
                        onClick={() => {
                          setPicked(itemSlug);
                          setNode("");
                          setPickingChannel(false);
                        }}
                      >
                        <span className="mc-suggest-sym">#</span>
                        <span className="mc-suggest-lbl">{itemTitle}</span>
                        {itemSlug.toLowerCase() !== itemTitle.toLowerCase() ? (
                          <span className="mc-suggest-meta">{itemSlug}</span>
                        ) : null}
                      </button>
                    </li>
                  );
                })}
              </ul>
            ) : null}
          </span>
        ) : null}
        {node ? (
          <span className="cc-tag step" data-linked="true" title={node}>
            <span className="cc-tag-sym" aria-hidden="true">
              @
            </span>
            <span className="cc-tag-lbl">{linkedFeature?.title ?? node}</span>
            <button
              type="button"
              className="cc-tag-x"
              aria-label={tx("mb.unlink_step")}
              title={tx("mb.unlink_step")}
              onClick={() => setNode("")}
            >
              <Icon name="x" size={11} />
            </button>
          </span>
        ) : null}
        {selectedTags.map((tag) => (
          <span key={tag} className="cc-tag topic" data-triage={isTriageTag(tag) ? "true" : undefined} data-thread-tag={tag}>
            <span className="cc-tag-lbl">{tag}</span>
            <button
              type="button"
              className="cc-tag-x"
              aria-label={tx("mb.tag_remove", { tag })}
              title={tx("mb.tag_remove", { tag })}
              onClick={() => toggleTag(tag)}
            >
              <Icon name="x" size={11} />
            </button>
          </span>
        ))}
      </>
    ) : null;

  const tools = (
    <span className="cc-tools">
      <button
        type="button"
        className="cc-trigger"
        aria-label={tx("mb.tag_channel_hint")}
        title={tx("mb.tag_channel_hint")}
        onClick={() => insertTrigger.current?.("#")}
      >
        #
      </button>
      <button
        type="button"
        className="cc-trigger"
        aria-label={tx("mb.link_step")}
        title={tx("mb.tag_step_hint")}
        disabled={!project}
        onClick={() => insertTrigger.current?.("@")}
      >
        @
      </button>
      <span ref={tagMenuRef} className="cc-tag-wrap">
        <button
          type="button"
          className="cc-trigger"
          aria-label={tx("mb.compose_tags")}
          title={tx("mb.compose_tags")}
          aria-haspopup="listbox"
          aria-expanded={pickingTags}
          data-on={selectedTags.length ? "true" : undefined}
          disabled={!project || !canMutate}
          onClick={() => setPickingTags((open) => !open)}
        >
          <Icon name="tag" size={13} />
        </button>
        <PresenceSurface open={pickingTags} preset="popover" as="span">
        {pickingTags ? (
          <ul
            className={`cc-tag-menu cc-tagpick ${suggestPlacement}`}
            role="listbox"
            aria-multiselectable="true"
            aria-label={tx("mb.compose_tags")}
          >
            {tagChoices.map((entry, index) => {
              const triage = isTriageTag(entry.tag);
              const picked = selectedTags.includes(entry.tag);
              const firstScope = !triage && (index === 0 || isTriageTag(tagChoices[index - 1]!.tag));
              return [
                index === 0 && triage ? (
                  <li key="sec:type" role="presentation" className="cc-tagpick-sec">
                    {tx("mb.tag_type")}
                  </li>
                ) : null,
                firstScope ? (
                  <li key="sec:scope" role="presentation" className="cc-tagpick-sec">
                    {tx("mb.tag_scope")}
                  </li>
                ) : null,
                <li key={entry.tag} role="option" aria-selected={picked} data-triage={triage ? "true" : undefined}>
                  <button
                    type="button"
                    className="mc-suggest-opt"
                    data-active={picked ? "true" : undefined}
                    disabled={!picked && tagsFull}
                    title={!picked && tagsFull ? tx("mb.compose_tags_max") : undefined}
                    onClick={() => toggleTag(entry.tag)}
                  >
                    <span className="mc-suggest-sym" data-tone={picked ? "done" : undefined}>
                      <Icon name={picked ? "check" : "tag"} size={12} />
                    </span>
                    <span className="mc-suggest-lbl">{entry.tag}</span>
                    {entry.threads ? <span className="mc-suggest-meta">{entry.threads}</span> : null}
                  </button>
                </li>,
              ];
            })}
          </ul>
        ) : null}
        </PresenceSurface>
      </span>
      {tagError ? (
        <span className="mc-err" role="alert">
          {tagError}
        </span>
      ) : null}
    </span>
  );

  return (
    <div className="cc">
      <MailComposer
        project={slug}
        draftKey={draftKey}
        snapshot={snapshot}
        projectState={project}
        placeholder={tx("mb.message_channel", { project: title })}
        submitLabel={tx("mb.send")}
        canMutate={canMutate && !!slug}
        rows={1}
        autoFocus={autoFocus}
        suggestPlacement={suggestPlacement}
        tags={tags}
        tools={tools}
        insertTriggerRef={insertTrigger}
        onBackspaceAtStart={() => {
          if (!node) return false;
          setNode("");
          return true;
        }}
        onTriggerPick={handleTriggerPick}
        onSubmit={send}
      />
    </div>
  );
}
