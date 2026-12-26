import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { tx, type MessageKey } from "../i18n";
import { shortcut } from "../state/shortcut";
import { Icon, type IconName } from "./Icon";

export type AnnotateTool = "freehand" | "ellipse" | "arrow" | "rect" | "text";
type Point = [number, number];

export type Shape =
  | { kind: "freehand"; color: string; width: number; points: Point[] }
  | { kind: "ellipse" | "rect" | "arrow"; color: string; width: number; from: Point; to: Point }
  | { kind: "text"; color: string; width: number; at: Point; text: string };

export const ANNOTATE_COLORS = ["#ef4444", "#f59e0b", "#06b6d4", "#ffffff"] as const;
const COLOR_NAME: Record<(typeof ANNOTATE_COLORS)[number], MessageKey> = {
  "#ef4444": "ann.red",
  "#f59e0b": "ann.amber",
  "#06b6d4": "ann.cyan",
  "#ffffff": "ann.white",
};
const WIDTHS = [
  { px: 2, label: "ann.thin" },
  { px: 4, label: "ann.medium" },
  { px: 7, label: "ann.thick" },
] as const satisfies readonly { px: number; label: MessageKey }[];
const TOOLS: { tool: AnnotateTool; icon: IconName; label: MessageKey }[] = [
  { tool: "freehand", icon: "pen-tool", label: "ann.freehand" },
  { tool: "ellipse", icon: "circle", label: "ann.ellipse" },
  { tool: "arrow", icon: "arrow-up-right", label: "ann.arrow" },
  { tool: "rect", icon: "square", label: "ann.rect" },
  { tool: "text", icon: "type", label: "ann.text" },
];

export const ANNOTATE_MAX_SIDE = 2400;

export function fitSize(width: number, height: number, max = ANNOTATE_MAX_SIDE): { width: number; height: number } {
  const long = Math.max(width, height);
  if (!long) return { width: 1, height: 1 };
  const scale = long > max ? max / long : 1;
  return { width: Math.max(1, Math.round(width * scale)), height: Math.max(1, Math.round(height * scale)) };
}

function inkOn(color: string): string {
  return color === "#ffffff" || color === "#f59e0b" || color === "#06b6d4" ? "#111111" : "#ffffff";
}

function roundRectPath(ctx: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
  const radius = Math.min(r, h / 2, w / 2);
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.lineTo(x + w - radius, y);
  ctx.arcTo(x + w, y, x + w, y + radius, radius);
  ctx.lineTo(x + w, y + h - radius);
  ctx.arcTo(x + w, y + h, x + w - radius, y + h, radius);
  ctx.lineTo(x + radius, y + h);
  ctx.arcTo(x, y + h, x, y + h - radius, radius);
  ctx.lineTo(x, y + radius);
  ctx.arcTo(x, y, x + radius, y, radius);
  ctx.closePath();
}

export function drawShape(ctx: CanvasRenderingContext2D, shape: Shape): void {
  ctx.save();
  ctx.strokeStyle = shape.color;
  ctx.fillStyle = shape.color;
  ctx.lineWidth = shape.width;
  ctx.lineCap = "round";
  ctx.lineJoin = "round";
  switch (shape.kind) {
    case "freehand": {
      const [first, ...rest] = shape.points;
      if (!first) break;
      ctx.beginPath();
      ctx.moveTo(first[0], first[1]);
      if (!rest.length) {
        ctx.lineTo(first[0] + 0.01, first[1]);
      }
      for (let index = 0; index < rest.length - 1; index += 1) {
        const point = rest[index]!;
        const next = rest[index + 1]!;
        ctx.quadraticCurveTo(point[0], point[1], (point[0] + next[0]) / 2, (point[1] + next[1]) / 2);
      }
      const last = rest[rest.length - 1];
      if (last) ctx.lineTo(last[0], last[1]);
      ctx.stroke();
      break;
    }
    case "ellipse": {
      const cx = (shape.from[0] + shape.to[0]) / 2;
      const cy = (shape.from[1] + shape.to[1]) / 2;
      const rx = Math.abs(shape.to[0] - shape.from[0]) / 2;
      const ry = Math.abs(shape.to[1] - shape.from[1]) / 2;
      ctx.beginPath();
      ctx.ellipse(cx, cy, Math.max(rx, 0.5), Math.max(ry, 0.5), 0, 0, Math.PI * 2);
      ctx.stroke();
      break;
    }
    case "rect": {
      const x = Math.min(shape.from[0], shape.to[0]);
      const y = Math.min(shape.from[1], shape.to[1]);
      ctx.strokeRect(x, y, Math.abs(shape.to[0] - shape.from[0]), Math.abs(shape.to[1] - shape.from[1]));
      break;
    }
    case "arrow": {
      const [x1, y1] = shape.from;
      const [x2, y2] = shape.to;
      const angle = Math.atan2(y2 - y1, x2 - x1);
      const head = Math.max(shape.width * 4, 12);
      const baseX = x2 - Math.cos(angle) * head * 0.8;
      const baseY = y2 - Math.sin(angle) * head * 0.8;
      ctx.beginPath();
      ctx.moveTo(x1, y1);
      ctx.lineTo(baseX, baseY);
      ctx.stroke();
      ctx.beginPath();
      ctx.moveTo(x2, y2);
      ctx.lineTo(x2 - head * Math.cos(angle - Math.PI / 7), y2 - head * Math.sin(angle - Math.PI / 7));
      ctx.lineTo(x2 - head * Math.cos(angle + Math.PI / 7), y2 - head * Math.sin(angle + Math.PI / 7));
      ctx.closePath();
      ctx.fill();
      break;
    }
    case "text": {
      const size = Math.max(shape.width * 5, 14);
      ctx.font = `600 ${size}px -apple-system, BlinkMacSystemFont, "Helvetica Neue", sans-serif`;
      ctx.textBaseline = "middle";
      const padX = size * 0.5;
      const height = size * 1.6;
      const width = (ctx.measureText?.(shape.text).width ?? shape.text.length * size * 0.6) + padX * 2;
      const [x, y] = shape.at;
      roundRectPath(ctx, x, y - height / 2, width, height, height / 2);
      ctx.fill();
      ctx.fillStyle = inkOn(shape.color);
      ctx.fillText(shape.text, x + padX, y);
      break;
    }
  }
  ctx.restore();
}

interface ImageAnnotatorProps {
  src: string;
  initialShapes?: Shape[];
  onApply: (result: { dataUrl: string; shapes: Shape[] }) => void;
  onCancel: () => void;
}

interface TextDraft {
  at: Point;
  left: number;
  top: number;
  value: string;
}

export function ImageAnnotator({ src, initialShapes = [], onApply, onCancel }: ImageAnnotatorProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const imageRef = useRef<HTMLImageElement | null>(null);
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const [size, setSize] = useState<{ width: number; height: number } | null>(null);
  const [shapes, setShapes] = useState<Shape[]>(initialShapes);
  const [drawing, setDrawing] = useState<Shape | null>(null);
  const [tool, setTool] = useState<AnnotateTool>("freehand");
  const [color, setColor] = useState<string>(ANNOTATE_COLORS[0]);
  const [width, setWidth] = useState<number>(WIDTHS[1].px);
  const [text, setText] = useState<TextDraft | null>(null);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialogRef.current?.focus();
    return () => {
      if (opener?.isConnected) opener.focus();
    };
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    const image = imageRef.current;
    if (!canvas || !image || !size) return;
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.clearRect(0, 0, size.width, size.height);
    ctx.drawImage(image, 0, 0, size.width, size.height);
    for (const shape of shapes) drawShape(ctx, shape);
    if (drawing) drawShape(ctx, drawing);
  }, [shapes, drawing, size]);

  function locate(event: { clientX: number; clientY: number }): { point: Point; scale: number; css: Point } {
    const canvas = canvasRef.current;
    const rect = canvas?.getBoundingClientRect();
    const cssX = event.clientX - (rect?.left ?? 0);
    const cssY = event.clientY - (rect?.top ?? 0);
    const scale = rect && rect.width > 0 && size ? size.width / rect.width : 1;
    return { point: [cssX * scale, cssY * scale], scale, css: [cssX, cssY] };
  }

  function commitText(draft: TextDraft | null = text): void {
    const value = draft?.value.trim();
    if (draft && value) {
      setShapes((current) => [...current, { kind: "text", color, width: width * scaleNow(), at: draft.at, text: value }]);
    }
    setText(null);
  }

  function scaleNow(): number {
    const rect = canvasRef.current?.getBoundingClientRect();
    return rect && rect.width > 0 && size ? size.width / rect.width : 1;
  }

  function onPointerDown(event: PointerEvent<HTMLCanvasElement>): void {
    if (event.button !== 0 || !size) return;
    const { point, scale, css } = locate(event);
    if (tool === "text") {
      commitText();
      setText({ at: point, left: css[0], top: css[1], value: "" });
      return;
    }
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const stroke = width * scale;
    setDrawing(
      tool === "freehand"
        ? { kind: "freehand", color, width: stroke, points: [point] }
        : { kind: tool, color, width: stroke, from: point, to: point },
    );
  }

  function onPointerMove(event: PointerEvent<HTMLCanvasElement>): void {
    if (!drawing) return;
    const { point } = locate(event);
    setDrawing((current) => {
      if (!current) return current;
      if (current.kind === "freehand") return { ...current, points: [...current.points, point] };
      if (current.kind === "text") return current;
      return { ...current, to: point };
    });
  }

  function onPointerUp(event: PointerEvent<HTMLCanvasElement>): void {
    if (!drawing) return;
    event.currentTarget.releasePointerCapture?.(event.pointerId);
    const { point } = locate(event);
    let done: Shape = drawing;
    if (done.kind === "freehand") done = { ...done, points: [...done.points, point] };
    else if (done.kind !== "text") done = { ...done, to: point };
    setShapes((current) => [...current, done]);
    setDrawing(null);
  }

  function undo(): void {
    setShapes((current) => current.slice(0, -1));
  }

  function apply(): void {
    const canvas = canvasRef.current;
    if (!canvas || !size) return;
    const pending = text?.value.trim();
    const all: Shape[] =
      text && pending ? [...shapes, { kind: "text", color, width: width * scaleNow(), at: text.at, text: pending }] : shapes;
    const ctx = canvas.getContext("2d");
    if (ctx && imageRef.current) {
      ctx.clearRect(0, 0, size.width, size.height);
      ctx.drawImage(imageRef.current, 0, 0, size.width, size.height);
      for (const shape of all) drawShape(ctx, shape);
    }
    onApply({ dataUrl: canvas.toDataURL("image/png"), shapes: all });
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>): void {
    const mod = event.metaKey || event.ctrlKey;
    const inText = event.target instanceof HTMLInputElement;
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      if (inText) setText(null);
      else onCancel();
      return;
    }
    if (mod && event.key === "Enter") {
      event.preventDefault();
      event.stopPropagation();
      apply();
      return;
    }
    if (mod && event.key.toLowerCase() === "z" && !inText) {
      event.preventDefault();
      event.stopPropagation();
      undo();
      return;
    }
    event.stopPropagation();
  }

  return (
    <div className="ann-backdrop" onKeyDown={onKeyDown}>
      <div className="overlay-drag" data-tauri-drag-region="deep" aria-hidden="true" />
      <div
        className="ann"
        role="dialog"
        aria-modal="true"
        aria-label={tx("ann.title")}
        tabIndex={-1}
        ref={dialogRef}
      >
        <div className="ann-bar" role="toolbar" aria-label={tx("ann.tools")} data-tauri-drag-region="deep">
          <div className="ann-group">
            {TOOLS.map((entry) => (
              <button
                key={entry.tool}
                type="button"
                className="ann-tool"
                aria-pressed={tool === entry.tool}
                aria-label={tx(entry.label)}
                title={tx(entry.label)}
                onClick={() => {
                  commitText();
                  setTool(entry.tool);
                }}
              >
                <Icon name={entry.icon} size={15} />
              </button>
            ))}
          </div>
          <div className="ann-group">
            {ANNOTATE_COLORS.map((swatch) => (
              <button
                key={swatch}
                type="button"
                className="ann-swatch"
                aria-pressed={color === swatch}
                aria-label={tx(COLOR_NAME[swatch])}
                title={tx(COLOR_NAME[swatch])}
                style={{ background: swatch }}
                onClick={() => setColor(swatch)}
              />
            ))}
          </div>
          <div className="ann-group">
            {WIDTHS.map((entry) => (
              <button
                key={entry.px}
                type="button"
                className="ann-width"
                aria-pressed={width === entry.px}
                aria-label={tx(entry.label)}
                title={tx(entry.label)}
                onClick={() => setWidth(entry.px)}
              >
                <i style={{ height: entry.px }} aria-hidden="true" />
              </button>
            ))}
          </div>
          <div className="ann-group">
            <button
              type="button"
              className="ann-tool"
              aria-label={tx("ann.undo")}
              title={`${tx("ann.undo")} (${shortcut("mod+z")})`}
              disabled={!shapes.length}
              onClick={undo}
            >
              <Icon name="undo-2" size={15} />
            </button>
            <button
              type="button"
              className="ann-tool"
              aria-label={tx("ann.clear")}
              title={tx("ann.clear")}
              disabled={!shapes.length}
              onClick={() => setShapes([])}
            >
              <Icon name="trash-2" size={15} />
            </button>
          </div>
          <div className="ann-end">
            <button type="button" className="btn" onClick={onCancel}>
              {tx("ann.cancel")}
            </button>
            <button type="button" className="btn primary" onClick={apply} disabled={!size}>
              {tx("ann.apply")}
              <kbd>{shortcut("mod+enter")}</kbd>
            </button>
          </div>
        </div>
        <div className="ann-stage">
          <img
            ref={imageRef}
            src={src}
            alt=""
            hidden
            onLoad={(event) => {
              const image = event.currentTarget;
              setSize(fitSize(image.naturalWidth, image.naturalHeight));
            }}
            onError={() => setFailed(true)}
          />
          {failed ? <p className="ann-failed">{tx("ann.failed")}</p> : null}
          <div className="ann-canvas-wrap">
            <canvas
              ref={canvasRef}
              className="ann-canvas"
              data-tool={tool}
              width={size?.width ?? 1}
              height={size?.height ?? 1}
              aria-label={tx("ann.canvas")}
              onPointerDown={onPointerDown}
              onPointerMove={onPointerMove}
              onPointerUp={onPointerUp}
            />
            {text ? (
              <input
                className="ann-text"
                style={{ left: text.left, top: text.top, borderColor: color }}
                autoFocus
                maxLength={80}
                aria-label={tx("ann.text_label")}
                value={text.value}
                onChange={(event) => setText({ ...text, value: event.target.value })}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !event.metaKey && !event.ctrlKey) {
                    event.preventDefault();
                    event.stopPropagation();
                    commitText();
                  }
                }}
              />
            ) : null}
          </div>
        </div>
      </div>
    </div>
  );
}
