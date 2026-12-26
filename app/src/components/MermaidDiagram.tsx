import {
  createElement,
  memo,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  type RefObject,
  type SyntheticEvent,
} from "react";
import { createPortal } from "react-dom";
import { tx } from "../i18n";
import { namespaceSvgIds, sanitizeSvg, type MermaidSvg, type SvgNode } from "../state/mermaidSvg";
import { Icon } from "./Icon";

type Renderer = typeof import("beautiful-mermaid");

const MAX_SOURCE = 64_000;
const MAX_CACHED = 64;

let loader: Promise<Renderer> | null = null;
let renderer: Renderer | null = null;
const drawn = new Map<string, MermaidSvg | null>();

function loadRenderer(): Promise<Renderer> {
  loader ??= import("beautiful-mermaid").then(
    (loaded) => {
      renderer = loaded;
      return loaded;
    },
    (cause: unknown) => {
      loader = null;
      throw cause;
    },
  );
  return loader;
}

function draw(using: Renderer, source: string): MermaidSvg | null {
  const cached = drawn.get(source);
  if (cached !== undefined) {
    drawn.delete(source);
    drawn.set(source, cached);
    return cached;
  }
  let svg: MermaidSvg | null = null;
  try {
    svg = sanitizeSvg(using.renderMermaidSVG(source, { transparent: true }));
  } catch {
  }
  drawn.set(source, svg);
  if (drawn.size > MAX_CACHED) {
    const oldest = drawn.keys().next();
    if (!oldest.done) drawn.delete(oldest.value);
  }
  return svg;
}

export interface MermaidDiagramProps {
  source: string;
  lang: string;
  path: string;
  line: number;
  add?: ReactNode;
  pins?: ReactNode;
  marked?: boolean | undefined;
  renderCode: () => ReactNode;
  copy: ReactNode;
}

export function MermaidDiagram({ source, lang, path, line, add, pins, marked, renderCode, copy }: MermaidDiagramProps) {
  const tooLong = source.length > MAX_SOURCE;
  const [ready, setReady] = useState(renderer !== null);
  const [unavailable, setUnavailable] = useState(false);
  useEffect(() => {
    if (ready || tooLong) return;
    let live = true;
    loadRenderer().then(
      () => {
        if (live) setReady(true);
      },
      () => {
        if (live) setUnavailable(true);
      },
    );
    return () => {
      live = false;
    };
  }, [ready, tooLong]);

  const plain = useMemo(() => {
    if (tooLong || unavailable) return null;
    return ready && renderer ? draw(renderer, source) : undefined;
  }, [source, ready, tooLong, unavailable]);
  const prefix = `mmd-${useId().replace(/[^A-Za-z0-9_-]/g, "")}`;
  const svg = useMemo(() => (plain ? namespaceSvgIds(plain, prefix) : null), [plain, prefix]);

  const [view, setView] = useState<"diagram" | "code">("diagram");
  const [fit, setFit] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const diagram = svg !== null && view === "diagram";
  const stageRef = useRef<HTMLDivElement | null>(null);
  const room = useContentBox(stageRef, diagram);
  const wide = svg !== null && (!room || room.width <= 0 || svg.naturalWidth > room.width + 0.5);

  return (
    <div
      className="md-codeblock md-mermaid"
      data-md-block={path}
      data-md-line={line}
      data-view={diagram ? "diagram" : "code"}
      data-marked={diagram && marked ? "" : undefined}
    >
      {add}
      <div className="md-mermaid-bar" data-md-chrome="">
        <span className="md-lang">{lang}</span>
        {diagram && pins ? <span className="md-mermaid-pins">{pins}</span> : null}
        {plain === null ? (
          <span className="md-mermaid-hint" data-md-chrome="">
            {tx("md.mermaid_fallback")}
          </span>
        ) : null}
        <span className="md-mermaid-tools">
          {diagram && svg ? (
            <>
              {wide ? (
                <button type="button" className="btn md-mermaid-btn md-mermaid-fit" onClick={() => setFit((on) => !on)}>
                  {fit ? tx("md.mermaid_actual") : tx("md.mermaid_fit")}
                </button>
              ) : null}
              <button
                type="button"
                className="btn md-mermaid-btn md-mermaid-icon"
                aria-label={tx("md.mermaid_expand")}
                title={tx("md.mermaid_expand")}
                onClick={() => setExpanded(true)}
              >
                <Icon name="maximize-2" size={13} />
              </button>
            </>
          ) : null}
          {svg ? (
            <span className="rp-seg md-mermaid-seg" role="group" aria-label={tx("md.mermaid")}>
              <button type="button" aria-pressed={view === "diagram"} onClick={() => setView("diagram")}>
                {tx("md.mermaid_diagram")}
              </button>
              <button type="button" aria-pressed={view === "code"} onClick={() => setView("code")}>
                {tx("md.mermaid_code")}
              </button>
            </span>
          ) : null}
          {copy}
        </span>
      </div>
      {diagram && svg ? (
        <div className="md-mermaid-stage" data-md-chrome="" data-fit={fit ? "" : undefined} tabIndex={0} ref={stageRef}>
          <SvgView svg={svg} width={svg.naturalWidth} height={svg.naturalHeight} />
        </div>
      ) : (
        renderCode()
      )}
      {expanded && svg && plain ? (
        <Lightbox plain={plain} prefix={`${prefix}-x`} lang={lang} copy={copy} onClose={() => setExpanded(false)} />
      ) : null}
    </div>
  );
}

function renderNode(node: SvgNode | string, key: number): ReactNode {
  if (typeof node === "string") return node;
  const props = { ...node.props, key };
  return node.children.length
    ? createElement(node.tag, props, node.children.map(renderNode))
    : createElement(node.tag, props);
}

const SvgView = memo(function SvgView({ svg, width, height }: { svg: MermaidSvg; width: number; height: number }) {
  const children = useMemo(() => svg.root.children.map(renderNode), [svg]);
  return createElement(
    "svg",
    {
      className: "md-mermaid-svg",
      viewBox: svg.viewBox,
      width,
      height,
      role: "img",
      "aria-label": tx("md.mermaid"),
      focusable: "false",
    },
    children,
  );
});

interface Box {
  width: number;
  height: number;
}

function useContentBox(ref: RefObject<HTMLElement | null>, active: boolean): Box | null {
  const [box, setBox] = useState<Box | null>(null);
  useLayoutEffect(() => {
    const node = ref.current;
    if (!active || !node) return;
    const measure = () => {
      const style = window.getComputedStyle(node);
      const pad = (value: string) => Number.parseFloat(value) || 0;
      const width = node.clientWidth - pad(style.paddingLeft) - pad(style.paddingRight);
      const height = node.clientHeight - pad(style.paddingTop) - pad(style.paddingBottom);
      setBox((last) => (last && last.width === width && last.height === height ? last : { width, height }));
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [ref, active]);
  return active ? box : null;
}

const ZOOM_STEPS = [0.1, 0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3, 4] as const;
const ZOOM_MIN = ZOOM_STEPS[0];
const FIT_MAX = 2;
const PAN_STEP = 80;
const PAN_KEYS = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] } as const;

const contain = (event: SyntheticEvent) => event.stopPropagation();

function Lightbox({
  plain,
  prefix,
  lang,
  copy,
  onClose,
}: {
  plain: MermaidSvg;
  prefix: string;
  lang: string;
  copy: ReactNode;
  onClose: () => void;
}) {
  const svg = useMemo(() => namespaceSvgIds(plain, prefix), [plain, prefix]);
  const [fit, setFit] = useState(true);
  const [zoom, setZoom] = useState(1);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const room = useContentBox(stageRef, true);
  const fitScale =
    room && room.width > 0 && room.height > 0
      ? Math.max(ZOOM_MIN, Math.min(room.width / svg.naturalWidth, room.height / svg.naturalHeight, FIT_MAX))
      : 1;
  const scale = fit ? fitScale : zoom;
  const zoomTo = (next: number) => {
    setFit(false);
    setZoom(next);
  };
  const larger = ZOOM_STEPS.find((step) => step > scale + 0.001);
  const smaller = [...ZOOM_STEPS].reverse().find((step) => step < scale - 0.001);

  const [opener] = useState(() => (document.activeElement instanceof HTMLElement ? document.activeElement : null));
  const panelRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    panelRef.current?.focus({ preventScroll: true });
    return () => {
      if (opener?.isConnected) opener.focus({ preventScroll: true });
    };
  }, [opener]);

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    event.stopPropagation();
    if (event.key === "Tab") {
      const stops = [...event.currentTarget.querySelectorAll<HTMLElement>("button:not(:disabled), [tabindex='0']")];
      const first = stops[0];
      const last = stops[stops.length - 1];
      if (!first || !last) return;
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
      return;
    }
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
      return;
    }
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    if ((event.key === "+" || event.key === "=") && larger) zoomTo(larger);
    else if ((event.key === "-" || event.key === "_") && smaller) zoomTo(smaller);
    else if (event.key === "0") zoomTo(1);
    else if (event.key in PAN_KEYS && event.target !== stageRef.current) {
      const [x, y] = PAN_KEYS[event.key as keyof typeof PAN_KEYS];
      event.preventDefault();
      stageRef.current?.scrollBy?.({ left: x * PAN_STEP, top: y * PAN_STEP });
    }
  };

  const drag = useRef<{ x: number; y: number; left: number; top: number } | null>(null);
  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    event.stopPropagation();
    if (event.pointerType !== "mouse" || event.button !== 0) return;
    const stage = event.currentTarget;
    drag.current = { x: event.clientX, y: event.clientY, left: stage.scrollLeft, top: stage.scrollTop };
    stage.setPointerCapture?.(event.pointerId);
  };
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const from = drag.current;
    if (!from) return;
    event.currentTarget.scrollLeft = from.left - (event.clientX - from.x);
    event.currentTarget.scrollTop = from.top - (event.clientY - from.y);
  };
  const endDrag = () => {
    drag.current = null;
  };

  const size = (natural: number) => Math.max(1, Math.floor(natural * scale * 100) / 100);

  return createPortal(
    <div
      className="md-mermaid-lb"
      data-md-chrome=""
      onKeyDown={onKeyDown}
      onKeyUp={contain}
      onClick={(event) => {
        event.stopPropagation();
        if (event.target === event.currentTarget) onClose();
      }}
      onDoubleClick={contain}
      onMouseDown={contain}
      onMouseUp={contain}
      onPointerDown={contain}
      onWheel={contain}
    >
      <div className="overlay-drag" data-tauri-drag-region="deep" aria-hidden="true" />
      <section
        className="md-mermaid-lb-panel"
        role="dialog"
        aria-modal="true"
        aria-label={tx("md.mermaid")}
        tabIndex={-1}
        ref={panelRef}
      >
        <header className="md-mermaid-bar md-mermaid-lb-bar" data-tauri-drag-region="deep">
          <span className="md-lang">{lang}</span>
          <span className="md-mermaid-tools">
            <span className="md-mermaid-zoom" role="group">
              <button
                type="button"
                className="btn md-mermaid-btn md-mermaid-icon"
                aria-label={tx("md.mermaid_zoom_out")}
                title={tx("md.mermaid_zoom_out")}
                disabled={!smaller}
                onClick={() => smaller && zoomTo(smaller)}
              >
                <Icon name="zoom-out" size={14} />
              </button>
              <button
                type="button"
                className="btn md-mermaid-btn md-mermaid-scale"
                title={tx("md.mermaid_actual")}
                onClick={() => zoomTo(1)}
              >
                {Math.round(scale * 100)}%
              </button>
              <button
                type="button"
                className="btn md-mermaid-btn md-mermaid-icon"
                aria-label={tx("md.mermaid_zoom_in")}
                title={tx("md.mermaid_zoom_in")}
                disabled={!larger}
                onClick={() => larger && zoomTo(larger)}
              >
                <Icon name="zoom-in" size={14} />
              </button>
            </span>
            <button
              type="button"
              className="btn md-mermaid-btn md-mermaid-fit"
              aria-pressed={fit}
              onClick={() => (fit ? zoomTo(1) : setFit(true))}
            >
              {tx("md.mermaid_fit")}
            </button>
            {copy}
            <button
              type="button"
              className="btn md-mermaid-btn md-mermaid-icon"
              aria-label={tx("md.mermaid_close")}
              title={tx("md.mermaid_close")}
              onClick={onClose}
            >
              <Icon name="x" size={14} />
            </button>
          </span>
        </header>
        <div
          className="md-mermaid-lb-stage"
          data-fit={fit ? "" : undefined}
          tabIndex={0}
          ref={stageRef}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={endDrag}
          onPointerCancel={endDrag}
        >
          <SvgView svg={svg} width={size(svg.naturalWidth)} height={size(svg.naturalHeight)} />
        </div>
      </section>
    </div>,
    document.body,
  );
}
