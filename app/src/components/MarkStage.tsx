import { tx } from "../i18n";
import type { CSSProperties, SyntheticEvent } from "react";
import type { Pin } from "../state/comments";
import { CommentBox } from "./Comments";

export type Region = { x: number; y: number; w: number; h: number };

export const WHOLE_IMAGE: Region = { x: 0, y: 0, w: 1000, h: 1000 };

export interface ImageMarks {
  pins: Pin[];
  enabled: boolean;
  editable: boolean;
  label: string;
  onAdd: (region: Region, text: string) => void;
  onRemove: (n: number) => void;
  onEdit: (n: number, text: string) => void;
}

export function areaStyle(region: Region): CSSProperties {
  return {
    left: `${region.x / 10}%`,
    top: `${region.y / 10}%`,
    width: `${region.w / 10}%`,
    height: `${region.h / 10}%`,
  };
}

export function RegionPins({ pins }: { pins: Pin[] }) {
  return (
    <>
      {pins.map(({ n, comment }) =>
        comment.anchor.kind === "region" ? (
          <span key={n} className="cm-area" style={areaStyle(comment.anchor)} title={comment.text}>
            <span className="cm-pin">{n}</span>
          </span>
        ) : null,
      )}
    </>
  );
}

function boxPlace(region: Region): { docked: boolean; style?: CSSProperties } {
  const left = `clamp(0px, ${region.x / 10}%, calc(100% - var(--mv-cm-w)))`;
  if (region.y + region.h <= 800) {
    return { docked: false, style: { left, top: `calc(${(region.y + region.h) / 10}% + 6px)` } };
  }
  if (region.y >= 200) {
    return { docked: false, style: { left, bottom: `calc(${(1000 - region.y) / 10}% + 6px)` } };
  }
  return { docked: true };
}

const stay = {
  onPointerDown: (event: SyntheticEvent) => event.stopPropagation(),
  onDoubleClick: (event: SyntheticEvent) => event.stopPropagation(),
};

const keepFocus = (event: SyntheticEvent) => event.preventDefault();

export function regionHas(region: Region, x: number, y: number): boolean {
  return x >= region.x && x <= region.x + region.w && y >= region.y && y <= region.y + region.h;
}

export function pinAt(pins: Pin[], x: number, y: number): number | null {
  let best: { n: number; size: number } | null = null;
  for (const { n, comment } of pins) {
    const anchor = comment.anchor;
    if (anchor.kind !== "region" || !regionHas(anchor, x, y)) continue;
    const size = anchor.w * anchor.h;
    if (!best || size <= best.size) best = { n, size };
  }
  return best?.n ?? null;
}

export function MarkLayer({
  marks,
  draft,
  selected,
  editing,
  hot,
  onSelect,
  onSaveDraft,
  onCancelDraft,
  onEdit,
  onEditDone,
  onDelete,
}: {
  marks: ImageMarks;
  draft: Region | null;
  selected: number | null;
  editing: boolean;
  hot: number | null;
  onSelect: (n: number) => void;
  onSaveDraft: (text: string) => void;
  onCancelDraft: () => void;
  onEdit: () => void;
  onEditDone: (text: string | null) => void;
  onDelete: (n: number) => void;
}) {
  const place = draft ? boxPlace(draft) : null;
  const pick = marks.pins.find((pin) => pin.n === selected && pin.comment.anchor.kind === "region");
  const picked = pick && pick.comment.anchor.kind === "region" ? { pin: pick, place: boxPlace(pick.comment.anchor) } : null;
  return (
    <>
      {marks.pins.map(({ n, comment }) =>
        comment.anchor.kind === "region" ? (
          <span
            key={n}
            className={`cm-area${n === selected ? " sel" : ""}${n === hot ? " hot" : ""}`}
            style={areaStyle(comment.anchor)}
          >
            <button
              type="button"
              className="cm-pin"
              aria-label={tx("vt.comment_n", { n })}
              aria-pressed={n === selected}
              title={comment.text}
              onMouseDown={keepFocus}
              onClick={() => onSelect(n)}
              {...stay}
            >
              {n}
            </button>
          </span>
        ) : null,
      )}
      {draft ? <span className="cm-area drawing" style={areaStyle(draft)} /> : null}
      {draft && place ? (
        <div className={place.docked ? "mv-cm docked" : "mv-cm"} style={place.style} {...stay}>
          <CommentBox
            key={`${draft.x},${draft.y},${draft.w},${draft.h}`}
            label={marks.label}
            onCancel={onCancelDraft}
            onSave={onSaveDraft}
          />
        </div>
      ) : null}
      {picked && !draft ? (
        <div
          className={picked.place.docked ? "mv-cm mv-pop docked" : "mv-cm mv-pop"}
          style={picked.place.style}
          role="group"
          aria-label={tx("vt.comment_n", { n: picked.pin.n })}
          {...stay}
        >
          {editing ? (
            <CommentBox
              label={marks.label}
              ariaLabel={tx("vt.edit_n", { n: picked.pin.n })}
              initial={picked.pin.comment.text}
              onCancel={() => onEditDone(null)}
              onSave={(text) => onEditDone(text)}
            />
          ) : (
            <>
              <p className="mv-pop-text">
                <span className="cm-pin">{picked.pin.n}</span>
                <span>{picked.pin.comment.text}</span>
              </p>
              {marks.editable ? (
                <div className="mv-pop-acts">
                  <button type="button" onMouseDown={keepFocus} onClick={onEdit}>
                    {tx("vt.edit")}
                  </button>
                  <button
                    type="button"
                    className="danger"
                    onMouseDown={keepFocus}
                    onClick={() => onDelete(picked.pin.n)}
                  >
                    {tx("vt.delete")}
                  </button>
                </div>
              ) : null}
            </>
          )}
        </div>
      ) : null}
    </>
  );
}
