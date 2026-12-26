import { useEffect, useId, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import type { ProjectMailTag } from "../api/types";
import { tx } from "../i18n";
import { filterTags, isTriageTag, orderTags, withStandardTriageTags } from "../state/tags";
import { PresenceSurface } from "../motion";
import { Icon } from "./Icon";

export const TAG_PILLS_SHOWN = 3;

export function TagPill({ tag, onPick }: { tag: string; onPick?: ((tag: string) => void) | undefined }) {
  const triage = isTriageTag(tag) ? "true" : undefined;
  if (!onPick)
    return (
      <span className="mb-tag topic" data-triage={triage}>
        {tag}
      </span>
    );
  return (
    <button
      type="button"
      className="mb-tag topic"
      data-triage={triage}
      title={tx("mb.tag_show", { tag })}
      onClick={(event) => {
        event.stopPropagation();
        onPick(tag);
      }}
    >
      {tag}
    </button>
  );
}

export function TagPills({
  tags,
  max = TAG_PILLS_SHOWN,
  onPick,
  className,
}: {
  tags: string[] | undefined;
  max?: number;
  onPick?: ((tag: string) => void) | undefined;
  className?: string;
}) {
  if (!tags?.length) return null;
  const ordered = orderTags(tags);
  const shown = ordered.slice(0, max);
  const rest = ordered.slice(max);
  return (
    <span className={`mb-tags${className ? ` ${className}` : ""}`} role="group" aria-label={tx("mb.tags")}>
      {shown.map((tag) => (
        <TagPill key={tag} tag={tag} onPick={onPick} />
      ))}
      {rest.length ? (
        <span className="mb-tag-more" title={rest.join(", ")} aria-label={tx("mb.tag_more", { n: rest.length })}>
          {`+${rest.length}`}
        </span>
      ) : null}
    </span>
  );
}

export function TagFilter({
  value,
  tags,
  onChange,
}: {
  value: string | undefined;
  tags: ProjectMailTag[];
  onChange: (tag: string | undefined) => void;
}) {
  const base = useId();
  const wrap = useRef<HTMLDivElement | null>(null);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const options = filterTags(withStandardTriageTags(tags), query);
  const firstScope = options.findIndex((option) => !isTriageTag(option.tag));
  const sectioned = options.some((option) => isTriageTag(option.tag)) && firstScope !== -1;
  const activeIndex = Math.min(active, Math.max(options.length - 1, 0));

  useEffect(() => {
    if (!open) return;
    function onDown(event: MouseEvent): void {
      if (event.target instanceof Node && wrap.current?.contains(event.target)) return;
      setOpen(false);
    }
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [open]);

  function pick(tag: string): void {
    setOpen(false);
    setQuery("");
    onChange(tag);
  }

  function onKeyDown(event: ReactKeyboardEvent<HTMLInputElement>): void {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
      return;
    }
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!options.length) return;
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive(Math.min(Math.max(activeIndex + step, 0), options.length - 1));
      return;
    }
    if (event.key === "Enter") {
      event.preventDefault();
      const option = options[activeIndex];
      if (option) pick(option.tag);
    }
  }

  return (
    <div className="mb-tagfilter" ref={wrap}>
      {value ? (
        <span className="mb-tagfilter-on">
          <button
            type="button"
            className="mb-tagfilter-btn"
            aria-pressed="true"
            aria-haspopup="listbox"
            aria-expanded={open}
            title={tx("mb.tag_filter")}
            onClick={() => setOpen((current) => !current)}
          >
            {value}
          </button>
          <button
            type="button"
            className="mb-tagfilter-x"
            aria-label={tx("mb.tag_clear")}
            title={tx("mb.tag_clear")}
            onClick={() => {
              setOpen(false);
              onChange(undefined);
            }}
          >
            <Icon name="x" size={11} />
          </button>
        </span>
      ) : (
        <button
          type="button"
          className="mb-tagfilter-btn"
          aria-pressed="false"
          aria-haspopup="listbox"
          aria-expanded={open}
          title={tx("mb.tag_filter")}
          onClick={() => setOpen((current) => !current)}
        >
          {tx("mb.tags")}
        </button>
      )}
      <PresenceSurface open={open} preset="popover">
      {open ? (
        <div className="mb-tagfilter-pop">
          <input
            className="mb-tagfilter-in"
            type="text"
            aria-label={tx("mb.tag_filter")}
            aria-controls={`${base}-list`}
            aria-activedescendant={options[activeIndex] ? `${base}-o${activeIndex}` : undefined}
            placeholder={tx("mb.tag_filter_ph")}
            autoComplete="off"
            spellCheck={false}
            autoFocus
            value={query}
            onChange={(event) => {
              setQuery(event.target.value);
              setActive(0);
            }}
            onKeyDown={onKeyDown}
          />
          {options.length ? (
            <ul className="mb-tagfilter-list" id={`${base}-list`} role="listbox" aria-label={tx("mb.tags")}>
              {options.map((option, index) => {
                const triage = isTriageTag(option.tag);
                const section =
                  sectioned && (index === 0 || index === firstScope) ? (
                    <li key={`sec:${triage ? "type" : "scope"}`} role="presentation" className="mb-tagfilter-sec">
                      {triage ? tx("mb.tag_type") : tx("mb.tag_scope")}
                    </li>
                  ) : null;
                return [
                  section,
                  <li
                    key={option.tag}
                    id={`${base}-o${index}`}
                    role="option"
                    aria-selected={value === option.tag}
                    data-active={index === activeIndex ? "true" : undefined}
                    data-triage={triage ? "true" : undefined}
                    className="mb-tagfilter-opt"
                    onMouseMove={() => setActive(index)}
                    onClick={() => pick(option.tag)}
                  >
                    <span className="mb-tagfilter-name">{option.tag}</span>
                    <span className="mb-tagfilter-n">{option.threads}</span>
                  </li>,
                ];
              })}
            </ul>
          ) : (
            <p className="mb-tagfilter-empty">{tags.length ? tx("mb.tag_empty") : tx("mb.tag_none")}</p>
          )}
        </div>
      ) : null}
      </PresenceSurface>
    </div>
  );
}
