import { useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import type { Snapshot } from "../api/types";
import { tx } from "../i18n";
import {
  HANDOFF_HOP_CHOICES,
  matchThreadChoices,
  threadChoices,
  type ThreadChoice,
  type ThreadKey,
} from "../state/threadLinks";
import { shortProjectTitle } from "./TrayPopover";

const MAX_ROWS = 40;

interface ThreadPickerProps {
  snapshot: Snapshot | undefined;
  label: string;
  exclude?: ThreadKey | undefined;
  openOnly?: boolean;
  picked?: ThreadKey[];
  placement?: "up" | "down";
  hops?: { value: number; onChange: (hops: number) => void } | undefined;
  footer?: ReactNode;
  within?: RefObject<HTMLElement | null>;
  onPick: (choice: ThreadChoice) => void;
  onClose: () => void;
}

export function ThreadPicker({
  snapshot,
  label,
  exclude,
  openOnly = false,
  picked = [],
  placement = "up",
  hops,
  footer,
  within,
  onPick,
  onClose,
}: ThreadPickerProps) {
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const root = useRef<HTMLDivElement | null>(null);
  const close = useRef(onClose);
  close.current = onClose;
  const all = useMemo(() => threadChoices(snapshot, { exclude, openOnly }), [snapshot, exclude, openOnly]);
  const shown = useMemo(() => matchThreadChoices(all, query).slice(0, MAX_ROWS), [all, query]);
  const isPicked = (choice: ThreadChoice) =>
    picked.some((key) => key.project === choice.project && key.threadId === choice.threadId);
  const at = shown.length ? Math.min(active, shown.length - 1) : 0;

  useEffect(() => {
    function onPointerDown(event: MouseEvent): void {
      const target = event.target as Node | null;
      if (root.current?.contains(target) || within?.current?.contains(target)) return;
      close.current();
    }
    document.addEventListener("mousedown", onPointerDown);
    return () => document.removeEventListener("mousedown", onPointerDown);
  }, [within]);

  function pick(choice: ThreadChoice | undefined): void {
    if (!choice || isPicked(choice)) return;
    onPick(choice);
  }

  function onKeyDown(event: KeyboardEvent<HTMLElement>): void {
    if (event.key === "Escape") {
      event.preventDefault();
      event.nativeEvent.preventDefault();
      event.stopPropagation();
      onClose();
    } else if (event.key === "ArrowDown" && shown.length) {
      event.preventDefault();
      setActive((current) => (current + 1) % shown.length);
    } else if (event.key === "ArrowUp" && shown.length) {
      event.preventDefault();
      setActive((current) => (current - 1 + shown.length) % shown.length);
    } else if (event.key === "Enter" && event.target instanceof HTMLInputElement) {
      event.preventDefault();
      pick(shown[at]);
    }
  }

  return (
    <div
      ref={root}
      className={`xt-pick ${placement}`}
      role="dialog"
      aria-label={label}
      data-kind={hops ? "handoff" : "ref"}
      onKeyDown={onKeyDown}
    >
      <div className="xt-pick-h">
        <span className="xt-pick-t">{label}</span>
        <span className="mc-suggest-hint">↑↓ · ↵ · Esc</span>
      </div>
      <input
        type="search"
        className="xt-pick-q"
        value={query}
        placeholder={tx("xt.pick.search")}
        aria-label={tx("xt.pick.search")}
        autoFocus
        onChange={(event) => {
          setQuery(event.target.value);
          setActive(0);
        }}
      />
      {hops ? (
        <div className="xt-hops" role="radiogroup" aria-label={tx("xt.ho.hops_label")}>
          <span className="xt-hops-t">{tx("xt.ho.hops_label")}</span>
          {HANDOFF_HOP_CHOICES.map((value) => (
            <button
              key={value}
              type="button"
              role="radio"
              className="xt-hop"
              aria-checked={hops.value === value}
              onClick={() => hops.onChange(value)}
            >
              {value}
            </button>
          ))}
        </div>
      ) : null}
      {shown.length ? (
        <ul className="xt-pick-list" role="listbox" aria-label={label}>
          {shown.map((choice, index) => {
            const already = isPicked(choice);
            return (
              <li key={`${choice.project}/${choice.threadId}`} role="option" aria-selected={index === at} aria-disabled={already || undefined}>
                <button
                  type="button"
                  className="mc-suggest-opt xt-pick-opt"
                  data-active={index === at ? "true" : undefined}
                  data-status={choice.status}
                  disabled={already}
                  title={`#${choice.project} · ${choice.title}`}
                  onMouseEnter={() => setActive(index)}
                  onClick={() => pick(choice)}
                >
                  <span className="xt-pick-proj">{`#${shortProjectTitle(choice.projectTitle)}`}</span>
                  <span className="mc-suggest-lbl">{choice.title}</span>
                  {already ? (
                    <span className="mc-suggest-meta">{tx("xt.pick.added")}</span>
                  ) : choice.status === "resolved" ? (
                    <span className="mc-suggest-meta">{tx("xt.status.resolved")}</span>
                  ) : null}
                </button>
              </li>
            );
          })}
        </ul>
      ) : (
        <div className="mc-suggest-empty">{all.length ? tx("xt.pick.no_match") : tx(openOnly ? "xt.pick.none_open" : "xt.pick.none")}</div>
      )}
      {footer}
    </div>
  );
}
