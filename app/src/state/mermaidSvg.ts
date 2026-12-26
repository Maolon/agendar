export interface SvgNode {
  readonly tag: string;
  readonly props: Readonly<Record<string, string>>;
  readonly children: readonly (SvgNode | string)[];
}

export interface MermaidSvg {
  readonly root: SvgNode;
  readonly naturalWidth: number;
  readonly naturalHeight: number;
  readonly viewBox: string;
}

const SVG_NS = "http://www.w3.org/2000/svg";
const MAX_SVG_CHARS = 4_000_000;
const MAX_NODES = 40_000;
const MAX_DEPTH = 48;
const MAX_LABEL = 400;

const TAGS: ReadonlySet<string> = new Set([
  "svg",
  "defs",
  "g",
  "marker",
  "path",
  "rect",
  "circle",
  "ellipse",
  "line",
  "polyline",
  "polygon",
  "text",
  "tspan",
  "clipPath",
  "title",
]);
const TEXT_TAGS: ReadonlySet<string> = new Set(["text", "tspan", "title"]);

const NUM = String.raw`[+-]?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?`;
const LEN = `${NUM}(?:px|em|ex|%)?`;
const ONE_LENGTH = new RegExp(`^${LEN}$`);
const LENGTHS = new RegExp(`^${LEN}(?:[\\s,]+${LEN})*$`);
const VIEW_BOX = new RegExp(`^\\s*(${NUM})[\\s,]+(${NUM})[\\s,]+(${NUM})[\\s,]+(${NUM})\\s*$`);
const KEYWORD = /^[A-Za-z0-9][A-Za-z0-9.-]*$/;
const WORDS = /^[A-Za-z]+(?: [A-Za-z]+)*$/;
const PATH_DATA = /^[MmZzLlHhVvCcSsQqTtAa0-9eE.,+\-\s]*$/;
const POINTS = /^[0-9eE.,+\-\s]*$/;
const TRANSFORM = /^[A-Za-z0-9().,+\-\s]*$/;
const ID = /^[A-Za-z_][A-Za-z0-9_.:-]*$/;
const ID_PREFIX = /^[A-Za-z_][A-Za-z0-9_-]*$/;
const FRAGMENT_REF = /^url\(#([A-Za-z_][A-Za-z0-9_.:-]*)\)$/;
const UNSAFE_VALUE = /https?:|\/\/|data:|javascript:|expression\(|@import|[;\\<>]/i;
const PAINT =
  /^(?:[A-Za-z]+|#[0-9A-Fa-f]{3,8}|var\(--(?:bg|fg|_[a-z][a-z-]*)\)|(?:rgb|rgba|hsl|hsla)\([0-9.,%\s/]+\))$/;
const CLASS = /^(?:mono|xychart-[a-z0-9-]+)$/;

type Check = (value: string) => string | null;

const matching =
  (pattern: RegExp): Check =>
  (value) =>
    pattern.test(value) ? value : null;

const length = matching(ONE_LENGTH);
const lengths = matching(LENGTHS);
const keyword = matching(KEYWORD);

function fragment(value: string): string | null {
  if (UNSAFE_VALUE.test(value)) return null;
  return FRAGMENT_REF.test(value) ? value : null;
}

function paint(value: string): string | null {
  const trimmed = value.trim();
  if (!trimmed || UNSAFE_VALUE.test(trimmed)) return null;
  if (/url\(/i.test(trimmed)) return fragment(trimmed);
  return PAINT.test(trimmed) ? trimmed : null;
}

function reference(value: string): string | null {
  const trimmed = value.trim();
  return trimmed === "none" ? trimmed : fragment(trimmed);
}

function classes(value: string): string | null {
  const kept = value.split(/\s+/).filter((name) => CLASS.test(name));
  return kept.length ? kept.join(" ") : null;
}

const ATTRS: ReadonlyMap<string, readonly [prop: string, check: Check]> = new Map<string, readonly [string, Check]>([
  ["viewBox", ["viewBox", matching(VIEW_BOX)]],
  ["width", ["width", length]],
  ["height", ["height", length]],
  ["preserveAspectRatio", ["preserveAspectRatio", matching(WORDS)]],
  ["x", ["x", lengths]],
  ["y", ["y", lengths]],
  ["x1", ["x1", length]],
  ["y1", ["y1", length]],
  ["x2", ["x2", length]],
  ["y2", ["y2", length]],
  ["cx", ["cx", length]],
  ["cy", ["cy", length]],
  ["r", ["r", length]],
  ["rx", ["rx", length]],
  ["ry", ["ry", length]],
  ["dx", ["dx", lengths]],
  ["dy", ["dy", lengths]],
  ["d", ["d", matching(PATH_DATA)]],
  ["points", ["points", matching(POINTS)]],
  ["transform", ["transform", matching(TRANSFORM)]],
  ["markerWidth", ["markerWidth", length]],
  ["markerHeight", ["markerHeight", length]],
  ["markerUnits", ["markerUnits", keyword]],
  ["refX", ["refX", length]],
  ["refY", ["refY", length]],
  ["orient", ["orient", keyword]],
  ["id", ["id", matching(ID)]],
  ["class", ["className", classes]],
  ["fill", ["fill", paint]],
  ["fill-opacity", ["fillOpacity", length]],
  ["fill-rule", ["fillRule", keyword]],
  ["stroke", ["stroke", paint]],
  ["stroke-width", ["strokeWidth", length]],
  ["stroke-dasharray", ["strokeDasharray", (value) => (value === "none" ? value : lengths(value))]],
  ["stroke-dashoffset", ["strokeDashoffset", length]],
  ["stroke-linecap", ["strokeLinecap", keyword]],
  ["stroke-linejoin", ["strokeLinejoin", keyword]],
  ["stroke-opacity", ["strokeOpacity", length]],
  ["opacity", ["opacity", length]],
  ["text-anchor", ["textAnchor", keyword]],
  ["dominant-baseline", ["dominantBaseline", keyword]],
  ["alignment-baseline", ["alignmentBaseline", keyword]],
  ["font-size", ["fontSize", length]],
  ["font-weight", ["fontWeight", keyword]],
  ["font-style", ["fontStyle", keyword]],
  ["letter-spacing", ["letterSpacing", (value) => (value === "normal" ? value : length(value))]],
  ["marker-start", ["markerStart", reference]],
  ["marker-mid", ["markerMid", reference]],
  ["marker-end", ["markerEnd", reference]],
  ["clip-path", ["clipPath", reference]],
  ["role", ["role", keyword]],
  ["aria-label", ["aria-label", (value) => value.slice(0, MAX_LABEL)]],
  ["aria-hidden", ["aria-hidden", (value) => (value === "true" || value === "false" ? value : null)]],
]);

const REFERENCE_PROPS = ["fill", "stroke", "markerStart", "markerMid", "markerEnd", "clipPath"] as const;

interface Budget {
  nodes: number;
}

function sanitizeElement(element: Element, depth: number, budget: Budget): SvgNode | null {
  if (element.namespaceURI !== SVG_NS || !TAGS.has(element.localName)) return null;
  if (depth > 0 && element.localName === "svg") return null;
  if (depth > MAX_DEPTH) return null;
  budget.nodes += 1;
  if (budget.nodes > MAX_NODES) return null;

  const props: Record<string, string> = {};
  for (const attribute of Array.from(element.attributes)) {
    if (attribute.namespaceURI !== null) continue;
    const rule = ATTRS.get(attribute.name);
    if (!rule) continue;
    const value = rule[1](attribute.value);
    if (value !== null) props[rule[0]] = value;
  }
  const keepText = TEXT_TAGS.has(element.localName);
  if (!keepText && props.fill === undefined && element.hasAttribute("fill")) props.fill = "none";

  const children: (SvgNode | string)[] = [];
  for (const child of Array.from(element.childNodes)) {
    if (child.nodeType === 1) {
      const node = sanitizeElement(child as Element, depth + 1, budget);
      if (node) children.push(node);
    } else if (keepText && (child.nodeType === 3 || child.nodeType === 4)) {
      const text = child.nodeValue ?? "";
      if (text && !/^\s*\n\s*$/.test(text)) children.push(text);
    }
  }
  return Object.freeze({ tag: element.localName, props: Object.freeze(props), children: Object.freeze(children) });
}

function positive(value: string | undefined): number | null {
  if (value === undefined || !/^[+-]?[\d.]+(?:[eE][+-]?\d+)?(?:px)?$/.test(value)) return null;
  const parsed = Number.parseFloat(value);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : null;
}

export function sanitizeSvg(svg: string): MermaidSvg | null {
  if (!svg || svg.length > MAX_SVG_CHARS || typeof DOMParser === "undefined") return null;
  let doc: Document;
  try {
    doc = new DOMParser().parseFromString(svg, "image/svg+xml");
  } catch {
    return null;
  }
  const source = doc.documentElement;
  if (!source || doc.getElementsByTagName("parsererror").length > 0) return null;
  if (source.localName !== "svg" || source.namespaceURI !== SVG_NS) return null;

  const budget: Budget = { nodes: 0 };
  const root = sanitizeElement(source, 0, budget);
  if (!root || budget.nodes > MAX_NODES) return null;

  const box = root.props.viewBox ? VIEW_BOX.exec(root.props.viewBox) : null;
  const naturalWidth = positive(root.props.width) ?? (box ? positive(box[3]) : null);
  const naturalHeight = positive(root.props.height) ?? (box ? positive(box[4]) : null);
  if (naturalWidth === null || naturalHeight === null) return null;
  const viewBox = box ? root.props.viewBox! : `0 0 ${naturalWidth} ${naturalHeight}`;
  return Object.freeze({ root, naturalWidth, naturalHeight, viewBox });
}

function namespaceNode(node: SvgNode, prefix: string): SvgNode {
  const props: Record<string, string> = { ...node.props };
  if (props.id !== undefined) props.id = `${prefix}-${props.id}`;
  for (const name of REFERENCE_PROPS) {
    const match = props[name] !== undefined ? FRAGMENT_REF.exec(props[name]) : null;
    if (match) props[name] = `url(#${prefix}-${match[1]})`;
  }
  const children = node.children.map((child) => (typeof child === "string" ? child : namespaceNode(child, prefix)));
  return Object.freeze({ tag: node.tag, props: Object.freeze(props), children: Object.freeze(children) });
}

export function namespaceSvgIds(svg: MermaidSvg, idPrefix: string): MermaidSvg {
  const prefix = ID_PREFIX.test(idPrefix) ? idPrefix : "mmd";
  return Object.freeze({ ...svg, root: namespaceNode(svg.root, prefix) });
}
