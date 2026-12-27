import { useId, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { MailThreadState, ProjectState } from "../api/types";
import { useClient } from "../api/store";
import { tx } from "../i18n";
import {
  filterTags,
  isTriageTag,
  MAX_MAIL_TAGS,
  normalizeTag,
  orderTags,
  projectTags,
  withStandardTriageTags,
} from "../state/tags";
import { Icon } from "./Icon";

const SUGGESTIONS = 6;

interface Option {
  tag: string;
  fresh: boolean;
  count?: number;
}

export function MailTagEditor({
  project,
  thread,
  onDone,
  onRefresh,
}: {
  project: ProjectState;
  thread: MailThreadState;
  onDone: () => void;
  onRefresh: () => Promise<void> | void;
}) {
  const client = useClient();
  const base = useId();
  const field = useRef<HTMLInputElement | null>(null);
  const [tags, setTags] = useState<string[]>(orderTags(thread.tags ?? []));
  const [draft, setDraft] = useState("");
  const [active, setActive] = useState<number | null>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const full = tags.length >= MAX_MAIL_TAGS;
  const typed = draft.trim() ? normalizeTag(draft) : null;
  const invalid = draft.trim().length > 0 && typed === null;

  const vocab = withStandardTriageTags(projectTags(project)).filter((entry) => !tags.includes(entry.tag));
  const options: Option[] = [];
  if (!full) {
    const known = filterTags(vocab, typed ?? draft.trim().toLowerCase(), SUGGESTIONS).map((entry) => ({
      tag: entry.tag,
      fresh: false,
      count: entry.threads,
    }));
    const exists =
      typed !== null &&
      (tags.includes(typed) || isTriageTag(typed) || projectTags(project).some((entry) => entry.tag === typed));
    if (typed !== null && !exists) options.push({ tag: typed, fresh: true });
    options.push(...known);
  }
  const reuse = options[0]?.fresh && options[1]?.tag.startsWith(options[0].tag) ? 1 : 0;
  const activeIndex = Math.min(active ?? reuse, Math.max(options.length - 1, 0));

  async function save(next: string[]): Promise<void> {
    const before = tags;
    setTags(next);
    setBusy(true);
    setFailure(null);
    try {
      await client.mailSetTags({ project: project.summary.slug, thread_id: thread.id, tags: next });
      await onRefresh();
    } catch (cause) {
      setTags(before);
      setFailure(cause instanceof Error ? cause.message : tx("mb.send_failed"));
    } finally {
      setBusy(false);
    }
  }

  function add(tag: string): void {
    if (full || tags.includes(tag)) return;
    setDraft("");
    setActive(null);
    void save(orderTags([...tags, tag]));
    field.current?.focus();
  }

  function remove(tag: string): void {
    void save(tags.filter((item) => item !== tag));
    field.current?.focus();
  }

  function onKeyDown(event: ReactKeyboardEvent<HTMLInputElement>): void {
    if (event.nativeEvent.isComposing || event.key === "Process") return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      onDone();
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!options.length) return;
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive(Math.min(Math.max(activeIndex + step, 0), options.length - 1));
      return;
    }
    if (event.key === "Enter" || event.key === "Tab") {
      const option = options[activeIndex];
      if (event.key === "Tab" && !draft) return;
      event.preventDefault();
      if (option) add(option.tag);
      return;
    }
    if (event.key === "Backspace" && !draft && tags.length) {
      event.preventDefault();
      remove(tags[tags.length - 1]!);
    }
  }

  return (
    <div
      className="mb-tagedit"
      role="group"
      aria-label={tx("mb.tag_editor")}
      onBlur={(event) => {
        const next = event.relatedTarget;
        if (!(next instanceof Node) || !event.currentTarget.contains(next)) onDone();
      }}
    >
      <div className="mb-tagedit-box" onMouseDown={(event) => event.target === event.currentTarget && event.preventDefault()}>
        {tags.map((tag) => (
          <span key={tag} className="mb-tag topic mb-tagedit-chip">
            {tag}
            <button
              type="button"
              className="mb-tagedit-x"
              aria-label={tx("mb.tag_remove", { tag })}
              title={tx("mb.tag_remove", { tag })}
              disabled={busy}
              onClick={() => remove(tag)}
            >
              <Icon name="x" size={10} />
            </button>
          </span>
        ))}
        <input
          ref={field}
          className="mb-tagedit-in"
          type="text"
          role="combobox"
          aria-label={tx("mb.tag_add")}
          aria-expanded={options.length > 0}
          aria-controls={`${base}-list`}
          aria-autocomplete="list"
          aria-activedescendant={options[activeIndex] ? `${base}-o${activeIndex}` : undefined}
          aria-invalid={invalid || undefined}
          placeholder={full ? tx("mb.tag_max") : tx("mb.tag_placeholder")}
          maxLength={40}
          autoComplete="off"
          spellCheck={false}
          autoFocus
          readOnly={full}
          value={full ? "" : draft}
          onChange={(event) => {
            setDraft(event.target.value);
            setActive(null);
          }}
          onKeyDown={onKeyDown}
        />
      </div>
      {full ? <p className="mb-tagedit-hint">{tx("mb.tag_max")}</p> : null}
      {!full && invalid ? <p className="mb-tagedit-hint">{tx("mb.tag_invalid")}</p> : null}
      {options.length ? (
        <ul className="mb-tagedit-list" id={`${base}-list`} role="listbox" aria-label={tx("mb.tags")}>
          {options.map((option, index) => (
            <li
              key={`${option.fresh ? "new" : "tag"}:${option.tag}`}
              id={`${base}-o${index}`}
              role="option"
              aria-selected={index === activeIndex}
              data-active={index === activeIndex ? "true" : undefined}
              data-new={option.fresh ? "true" : undefined}
              className="mb-tagedit-opt"
              onMouseDown={(event) => event.preventDefault()}
              onMouseMove={() => setActive(index)}
              onClick={() => add(option.tag)}
            >
              <span className="mb-tagedit-name">{option.fresh ? tx("mb.tag_new", { tag: option.tag }) : option.tag}</span>
              {option.count !== undefined ? <span className="mb-tagedit-n">{option.count}</span> : null}
            </li>
          ))}
        </ul>
      ) : null}
      {failure ? (
        <p className="mb-err" role="alert">
          {failure}
        </p>
      ) : null}
    </div>
  );
}
