import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MarkdownView } from "../components/MarkdownView";
import type { LocatedMark } from "../state/annotations";
import { namespaceSvgIds, sanitizeSvg, type MermaidSvg, type SvgNode } from "../state/mermaidSvg";

const SVG_NS = 'xmlns="http://www.w3.org/2000/svg"';

const HOSTILE = `<svg ${SVG_NS} xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 200 100" width="200" height="100" style="--bg:#fff;background:url(https://evil.test/bg)" onload="alert(1)">
<style>
  @import url('https://fonts.googleapis.com/css2?family=Inter:wght@400;500&amp;display=swap');
  text { font-family: 'Inter', system-ui, sans-serif; }
</style>
<script>alert(1)</script>
<defs>
  <marker id="arrowhead" markerWidth="8" markerHeight="5" refX="7" refY="2.5" orient="auto">
    <polygon points="0 0, 8 2.5, 0 5" fill="var(--_arrow)" stroke="var(--_arrow)" stroke-width="0.75" stroke-linejoin="round" />
  </marker>
</defs>
<foreignObject width="10" height="10"><div xmlns="http://www.w3.org/1999/xhtml" onclick="alert(1)">html</div></foreignObject>
<image href="https://evil.test/a.png" width="10" height="10" />
<a href="https://evil.test/"><text x="1" y="1">linked</text></a>
<use href="#arrowhead" xlink:href="#arrowhead" />
<iframe src="https://evil.test/"></iframe>
<feImage href="https://evil.test/f.png" />
<blink>unknown</blink>
<rect x="1" y="2" width="30" height="20" rx="2" fill="url(https://evil.test/x)" stroke="var(--_node-stroke)" stroke-width="0.75" style="fill:red" onclick="alert(1)" href="https://evil.test/" xlink:href="https://evil.test/" data-id="A" />
<polyline class="edge xychart-line btn" points="0,0 10,10" fill="none" stroke="var(--_line)" stroke-width="1" marker-end="url(#arrowhead)" />
<g class="node" transform="translate(0,2)">
  <text x="5" y="5" text-anchor="middle" font-size="13" font-weight="500" fill="var(--_text)"><tspan x="5" dy="-3.9">Phase 0</tspan><tspan x="5" dy="16.9">基线锁定</tspan></text>
</g>
</svg>`;

function walk(node: SvgNode, visit: (node: SvgNode) => void): void {
  visit(node);
  for (const child of node.children) if (typeof child !== "string") walk(child, visit);
}

function nodes(svg: MermaidSvg): SvgNode[] {
  const all: SvgNode[] = [];
  walk(svg.root, (node) => all.push(node));
  return all;
}

const byTag = (svg: MermaidSvg, tag: string) => nodes(svg).filter((node) => node.tag === tag);

function propOf(attribute: string, value: string, prop: string): string | undefined {
  const escaped = value.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
  const svg = sanitizeSvg(`<svg ${SVG_NS} viewBox="0 0 10 10"><rect ${attribute}="${escaped}" /></svg>`);
  return byTag(svg!, "rect")[0]!.props[prop];
}

function parseMermaidSvg(svg: string, idPrefix: string): MermaidSvg | null {
  const parsed = sanitizeSvg(svg);
  return parsed && namespaceSvgIds(parsed, idPrefix);
}

describe("Mermaid SVG sanitizer", () => {
  it("drops styles, scripts, embeds, links and every attribute that is not listed", () => {
    const svg = parseMermaidSvg(HOSTILE, "d1")!;
    const tags = new Set(nodes(svg).map((node) => node.tag));
    expect([...tags].sort()).toEqual(["defs", "g", "marker", "polygon", "polyline", "rect", "svg", "text", "tspan"]);

    const props = new Set(nodes(svg).flatMap((node) => Object.keys(node.props)));
    for (const name of ["style", "onclick", "onClick", "onload", "href", "xlinkHref", "xlink:href", "src", "data-id", "xmlns"]) {
      expect(props.has(name), name).toBe(false);
    }
    const flat = JSON.stringify(svg);
    for (const leak of ["evil.test", "googleapis", "@import", "alert(", "Inter", "linked", "html", "unknown"]) {
      expect(flat, leak).not.toContain(leak);
    }
    expect(byTag(svg, "rect")[0]!.props).toEqual({
      x: "1",
      y: "2",
      width: "30",
      height: "20",
      rx: "2",
      fill: "none",
      stroke: "var(--_node-stroke)",
      strokeWidth: "0.75",
    });
    expect(svg.root.props).toEqual({ viewBox: "0 0 200 100", width: "200", height: "100" });
  });

  it("keeps primitives with React prop names and text in document order", () => {
    const svg = parseMermaidSvg(HOSTILE, "d1")!;
    expect(byTag(svg, "polygon")[0]!.props).toEqual({
      points: "0 0, 8 2.5, 0 5",
      fill: "var(--_arrow)",
      stroke: "var(--_arrow)",
      strokeWidth: "0.75",
      strokeLinejoin: "round",
    });
    const text = byTag(svg, "text")[0]!;
    expect(text.props).toEqual({ x: "5", y: "5", textAnchor: "middle", fontSize: "13", fontWeight: "500", fill: "var(--_text)" });
    expect(text.children.map((child) => (typeof child === "string" ? child : child.children.join("")))).toEqual([
      "Phase 0",
      "基线锁定",
    ]);
    expect(byTag(svg, "g")[0]!.props).toEqual({ transform: "translate(0,2)" });
    expect(byTag(svg, "polyline")[0]!.props.className).toBe("xychart-line");
    expect(Object.isFrozen(svg.root) && Object.isFrozen(svg.root.props) && Object.isFrozen(svg.root.children)).toBe(true);
  });

  it("namespaces every id and internal reference, so two diagrams never share a marker", () => {
    const one = parseMermaidSvg(HOSTILE, "d1")!;
    const two = parseMermaidSvg(HOSTILE, "d2")!;
    expect(byTag(one, "marker")[0]!.props.id).toBe("d1-arrowhead");
    expect(byTag(one, "polyline")[0]!.props.markerEnd).toBe("url(#d1-arrowhead)");
    expect(byTag(two, "marker")[0]!.props.id).toBe("d2-arrowhead");
    expect(byTag(two, "polyline")[0]!.props.markerEnd).toBe("url(#d2-arrowhead)");

    const ids = (svg: MermaidSvg) => nodes(svg).flatMap((node) => (node.props.id ? [node.props.id] : []));
    expect(ids(one).filter((id) => ids(two).includes(id))).toEqual([]);

    const plain = sanitizeSvg(HOSTILE)!;
    expect(byTag(plain, "marker")[0]!.props.id).toBe("arrowhead");
    expect(namespaceSvgIds(plain, "d1")).toEqual(one);
    expect(byTag(namespaceSvgIds(plain, 'x" onload="1'), "marker")[0]!.props.id).toBe("mmd-arrowhead");
    expect(byTag(plain, "marker")[0]!.props.id).toBe("arrowhead");
  });

  it("allows only internal fragment references and plain paint values", () => {
    for (const value of [
      "url(https://evil.test/x)",
      "url(http://evil.test/x)",
      "url(//evil.test/x)",
      "url(data:image/svg+xml;base64,AAAA)",
      "url('#a')",
      "url(#a) url(https://evil.test/x)",
      "javascript:alert(1)",
      "expression(alert(1))",
      "red;background:url(x)",
      "\\72 ed",
      "@import url(x)",
      "<b>",
      "var(--amber)",
      "var(--_line, url(https://evil.test/x))",
      "image-set(x)",
    ]) {
      expect(propOf("fill", value, "fill"), value).toBe("none");
      expect(propOf("stroke", value, "stroke"), value).toBeUndefined();
    }
    for (const value of ["none", "#fff", "#1D1D1F", "currentColor", "red", "var(--_line)", "var(--bg)", "rgb(1, 2, 3)", "url(#grad)"]) {
      expect(propOf("fill", value, "fill"), value).toBe(value);
    }
    for (const value of ["url(https://evil.test/x)", "url(#a);x", "arrowhead", "url(#1bad)"]) {
      expect(propOf("marker-end", value, "markerEnd"), value).toBeUndefined();
      expect(propOf("clip-path", value, "clipPath"), value).toBeUndefined();
    }
    expect(propOf("marker-start", "url(#a.b:c-d)", "markerStart")).toBe("url(#a.b:c-d)");

    expect(propOf("transform", "rotate(-90,26,262) translate(0, 2)", "transform")).toBe("rotate(-90,26,262) translate(0, 2)");
    for (const value of ["translate(1,2) url(#x)", "rotate(1);x", "matrix(1 0 0 1 0 0)'", "scale(2)/*x*/"]) {
      expect(propOf("transform", value, "transform"), value).toBeUndefined();
    }
    expect(propOf("id", "ok-1", "id")).toBe("ok-1");
    expect(propOf("id", "1 bad", "id")).toBeUndefined();
    expect(propOf("width", "calc(100% - 1px)", "width")).toBeUndefined();
    expect(propOf("d", "M0,0 L1,1 javascript", "d")).toBeUndefined();
    expect(propOf("stroke-dasharray", "6 4", "strokeDasharray")).toBe("6 4");
  });

  it("returns null for invalid XML, a root that is not SVG, or no size", () => {
    expect(parseMermaidSvg("", "d")).toBeNull();
    expect(parseMermaidSvg("<svg", "d")).toBeNull();
    expect(parseMermaidSvg(`<svg ${SVG_NS} viewBox="0 0 10 10"><rect></svg>`, "d")).toBeNull();
    expect(parseMermaidSvg('<html xmlns="http://www.w3.org/1999/xhtml"><body /></html>', "d")).toBeNull();
    expect(parseMermaidSvg(`<g ${SVG_NS}><svg viewBox="0 0 10 10" /></g>`, "d")).toBeNull();
    expect(parseMermaidSvg('<svg viewBox="0 0 10 10"><rect /></svg>', "d")).toBeNull();
    expect(parseMermaidSvg(`<svg ${SVG_NS} viewBox="0 0 0 0" width="0" height="0" />`, "d")).toBeNull();
    expect(parseMermaidSvg(`<svg ${SVG_NS}><rect /></svg>`, "d")).toBeNull();
  });

  it("reads the natural size from width and height, else from the viewBox", () => {
    const sized = parseMermaidSvg(`<svg ${SVG_NS} viewBox="0 0 1850.07 133.8" width="1850.07" height="133.8" />`, "d")!;
    expect([sized.naturalWidth, sized.naturalHeight, sized.viewBox]).toEqual([1850.07, 133.8, "0 0 1850.07 133.8"]);

    const boxed = parseMermaidSvg(`<svg ${SVG_NS} viewBox="0 0 420 295" width="100%" />`, "d")!;
    expect([boxed.naturalWidth, boxed.naturalHeight, boxed.viewBox]).toEqual([420, 295, "0 0 420 295"]);

    const bare = parseMermaidSvg(`<svg ${SVG_NS} width="64" height="32" />`, "d")!;
    expect([bare.naturalWidth, bare.naturalHeight, bare.viewBox]).toEqual([64, 32, "0 0 64 32"]);
  });

  it("never keeps a nested svg document", () => {
    const svg = parseMermaidSvg(`<svg ${SVG_NS} viewBox="0 0 10 10"><svg viewBox="0 0 1 1"><rect /></svg><circle r="1" /></svg>`, "d")!;
    expect(nodes(svg).map((node) => node.tag)).toEqual(["svg", "circle"]);
  });
});

const OWNER = String.raw`flowchart LR
  P0["Phase 0\n基线锁定"] -->|"冻结基准"| P1["Phase 1\n数据准备"]
  P1 -->|"统一数据池"| P2["Phase 2\n轻量模型对比"]
  P2 -->|"单模态最佳配置"| P3["Phase 3\n融合消融"]
  P3 -->|"最强轻量方案"| P4["Phase 4\n数据增强"]
  P4 -->|"全维度评估"| P5["Phase 5\n鲁棒性与效率"]
  P5 -->|"最终基线"| P6["Phase 6\n论文产出"]`;

const DIAGRAMS: [name: string, source: string, labels: string[]][] = [
  ["flowchart LR", OWNER, ["Phase 0", "基线锁定", "冻结基准", "单模态最佳配置", "鲁棒性与效率", "Phase 6", "论文产出"]],
  [
    "sequenceDiagram",
    "sequenceDiagram\n  participant A as Agent\n  participant V as Vault\n  A->>V: append pulse\n  V-->>A: ack\n  Note over A,V: blocker freezes",
    ["Agent", "Vault", "append pulse", "ack", "blocker freezes"],
  ],
  [
    "stateDiagram-v2",
    "stateDiagram-v2\n  [*] --> Planned\n  Planned --> Doing: claim\n  Doing --> Blocked: ask\n  Blocked --> Doing: answer\n  Doing --> [*]",
    ["Planned", "Doing", "Blocked", "claim", "answer"],
  ],
  [
    "classDiagram",
    "classDiagram\n  class Vault {\n    +String root\n    +append(event) Result\n  }\n  class Reducer {\n    +fold(events) State\n  }\n  Vault <|-- Reducer",
    ["Vault", "Reducer"],
  ],
  [
    "erDiagram",
    "erDiagram\n  PROJECT ||--o{ STEP : has\n  STEP {\n    string id PK\n    string title\n  }",
    ["PROJECT", "STEP", "has", "title"],
  ],
  [
    "xychart-beta",
    'xychart-beta\n  title "Weekly pulses"\n  x-axis [Mon, Tue, Wed]\n  y-axis "Count" 0 --> 40\n  bar [12, 18, 25]\n  line [10, 15, 22]',
    ["Weekly pulses", "Mon", "Wed", "Count"],
  ],
];

const fence = (source: string) => `\`\`\`mermaid\n${source}\n\`\`\``;
const FORBIDDEN = "style, script, foreignObject, image, use, a, img, iframe, [style], [href], [onclick]";

async function drawn(container: HTMLElement, count = 1): Promise<SVGSVGElement[]> {
  const found = await screen.findAllByRole("img", { name: "Mermaid diagram" });
  expect(found).toHaveLength(count);
  expect(container.querySelectorAll("svg.md-mermaid-svg")).toHaveLength(count);
  return found as unknown as SVGSVGElement[];
}

function clipboard() {
  const writeText = vi.fn(() => Promise.resolve());
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  return writeText;
}

describe("Mermaid diagrams in MarkdownView", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it.each(DIAGRAMS)("draws %s as plain SVG elements", async (_name, source, labels) => {
    const { container } = render(<MarkdownView text={fence(source)} />);
    const [svg] = await drawn(container);
    expect(svg!.namespaceURI).toBe("http://www.w3.org/2000/svg");
    expect(Number(svg!.getAttribute("width"))).toBeGreaterThan(0);
    expect(Number(svg!.getAttribute("height"))).toBeGreaterThan(0);
    expect(svg!.getAttribute("viewBox")).toMatch(/^0 0 [\d.]+ [\d.]+$/);
    expect(svg!.querySelectorAll("text").length).toBeGreaterThan(0);
    for (const label of labels) expect(svg!.textContent, label).toContain(label);
    expect(container.querySelector(FORBIDDEN)).toBeNull();
    expect(container.querySelector("pre")).toBeNull();
    expect(container.querySelector(".md-mermaid-hint")).toBeNull();
    for (const edge of svg!.querySelectorAll("[marker-end], [marker-start]")) {
      for (const name of ["marker-end", "marker-start"]) {
        const ref = edge.getAttribute(name);
        if (!ref) continue;
        const id = /^url\(#(.+)\)$/.exec(ref)?.[1];
        expect(id, ref).toBeTruthy();
        expect(svg!.querySelector(`marker[id="${id}"]`), ref).not.toBeNull();
      }
    }
  });

  it("keeps the owner's flowchart whole: seven two-line nodes and six labelled edges", async () => {
    const { container } = render(<MarkdownView text={fence(OWNER)} />);
    const [svg] = await drawn(container);
    const lines = [...svg!.querySelectorAll("tspan")].map((tspan) => tspan.textContent);
    expect(lines).toHaveLength(14);
    expect(lines.slice(0, 2)).toEqual(["Phase 0", "基线锁定"]);
    expect(svg!.querySelectorAll("polyline[marker-end]")).toHaveLength(6);
    expect(Number(svg!.getAttribute("width"))).toBeGreaterThan(1500);
    expect(container.querySelector(".md-mermaid-stage")).not.toHaveAttribute("data-fit");
  });

  it("toggles Diagram and Code, and copies the exact source in both", async () => {
    const writeText = clipboard();
    const { container } = render(<MarkdownView text={fence(OWNER)} />);
    await drawn(container);
    const group = screen.getByRole("group", { name: "Mermaid diagram" });
    expect(group).toHaveClass("rp-seg");
    const diagram = within(group).getByRole("button", { name: "Diagram" });
    const code = within(group).getByRole("button", { name: "Code" });
    expect(diagram).toHaveAttribute("aria-pressed", "true");
    expect(code).toHaveAttribute("aria-pressed", "false");

    await userEvent.click(screen.getByRole("button", { name: "Copy code" }));
    expect(writeText).toHaveBeenLastCalledWith(OWNER);

    await userEvent.click(code);
    expect(code).toHaveAttribute("aria-pressed", "true");
    expect(container.querySelector("svg.md-mermaid-svg")).toBeNull();
    expect(container.querySelector(".md-mermaid-stage")).toBeNull();
    const pre = container.querySelector(".md-mermaid > pre.md-pre")!;
    expect(pre).toHaveAttribute("data-lang", "mermaid");
    expect(pre.textContent).toBe(OWNER);
    expect(screen.queryByRole("button", { name: "Fit" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Expand diagram" })).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "Copy code" }));
    expect(writeText).toHaveBeenCalledTimes(2);
    expect(writeText).toHaveBeenLastCalledWith(OWNER);

    await userEvent.click(diagram);
    expect(container.querySelector("pre")).toBeNull();
    expect(container.querySelector("svg.md-mermaid-svg")).not.toBeNull();
    await act(async () => undefined);
  });

  it("switches the stage between 100% and Fit", async () => {
    const { container } = render(<MarkdownView text={fence(OWNER)} />);
    const [svg] = await drawn(container);
    const natural = svg!.getAttribute("width");
    const stage = container.querySelector(".md-mermaid-stage")!;
    expect(stage).not.toHaveAttribute("data-fit");

    await userEvent.click(screen.getByRole("button", { name: "Fit" }));
    expect(stage).toHaveAttribute("data-fit", "");
    expect(container.querySelector("svg.md-mermaid-svg")).toHaveAttribute("width", natural);
    expect(screen.queryByRole("button", { name: "Fit" })).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "100%" }));
    expect(stage).not.toHaveAttribute("data-fit");
    expect(screen.getByRole("button", { name: "Fit" })).toBeInTheDocument();
  });

  it("offers Fit only when the diagram is wider than its stage", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(640);
    const { container } = render(<MarkdownView text={[fence(OWNER), fence("flowchart LR\n  A --> B")].join("\n\n")} />);
    await drawn(container, 2);
    const cards = container.querySelectorAll<HTMLElement>(".md-mermaid");
    expect(within(cards[0]!).getByRole("button", { name: "Fit" })).toBeInTheDocument();
    expect(within(cards[1]!).queryByRole("button", { name: "Fit" })).toBeNull();
    expect(within(cards[1]!).getByRole("button", { name: "Expand diagram" })).toBeInTheDocument();
  });

  it("expands into a dialog with zoom, Fit and Copy; Escape closes it and nothing behind hears it", async () => {
    const writeText = clipboard();
    const behind = vi.fn();
    const { container } = render(
      <div onKeyDown={behind} onClick={behind}>
        <MarkdownView text={fence(OWNER)} />
      </div>,
    );
    const [inline] = await drawn(container);
    const natural = Number(inline!.getAttribute("width"));
    const expand = screen.getByRole("button", { name: "Expand diagram" });
    expect(expand).toHaveAttribute("title", "Expand diagram");
    behind.mockClear();
    await userEvent.click(expand);
    behind.mockClear();

    const dialog = screen.getByRole("dialog", { name: "Mermaid diagram" });
    expect(dialog).toHaveAttribute("aria-modal", "true");
    expect(container.contains(dialog)).toBe(false);
    expect(dialog.parentElement!.parentElement).toBe(document.body);
    expect(dialog.closest("[data-md-chrome]")).not.toBeNull();
    const big = dialog.querySelector("svg.md-mermaid-svg")!;
    expect(big.textContent).toBe(inline!.textContent);
    expect(dialog.querySelector(FORBIDDEN)).toBeNull();
    const ids = (root: Element) => [...root.querySelectorAll("[id]")].map((el) => el.id);
    expect(ids(big).length).toBeGreaterThan(0);
    expect(ids(big).filter((id) => ids(inline!).includes(id))).toEqual([]);
    expect(big.querySelector("polyline")!.getAttribute("marker-end")).toBe(`url(#${ids(big)[0]})`);

    const fit = within(dialog).getByRole("button", { name: "Fit" });
    const scale = dialog.querySelector(".md-mermaid-scale")!;
    const width = () => Number(dialog.querySelector("svg.md-mermaid-svg")!.getAttribute("width"));
    expect(fit).toHaveAttribute("aria-pressed", "true");
    expect(scale).toHaveTextContent("100%");

    await userEvent.click(within(dialog).getByRole("button", { name: "Zoom in" }));
    expect(fit).toHaveAttribute("aria-pressed", "false");
    expect(scale).toHaveTextContent("125%");
    expect(width()).toBeCloseTo(natural * 1.25, 1);

    await userEvent.click(within(dialog).getByRole("button", { name: "Zoom out" }));
    await userEvent.click(within(dialog).getByRole("button", { name: "Zoom out" }));
    expect(scale).toHaveTextContent("75%");
    expect(width()).toBeCloseTo(natural * 0.75, 1);

    await userEvent.click(scale);
    expect(scale).toHaveTextContent("100%");
    expect(width()).toBeCloseTo(natural, 1);

    await userEvent.keyboard("+");
    expect(scale).toHaveTextContent("125%");
    await userEvent.click(fit);
    expect(fit).toHaveAttribute("aria-pressed", "true");
    expect(scale).toHaveTextContent("100%");

    await userEvent.click(within(dialog).getByRole("button", { name: "Copy code" }));
    expect(writeText).toHaveBeenLastCalledWith(OWNER);

    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(behind).not.toHaveBeenCalled();
    expect(expand).toHaveFocus();
    expect(container.querySelector("svg.md-mermaid-svg")).not.toBeNull();
    await act(async () => undefined);
  });

  it("fits the expanded diagram to the measured stage, and closes from its button or the backdrop", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(925);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(600);
    const { container } = render(<MarkdownView text={fence(OWNER)} />);
    const [inline] = await drawn(container);
    const natural = Number(inline!.getAttribute("width"));

    await userEvent.click(screen.getByRole("button", { name: "Expand diagram" }));
    let dialog = screen.getByRole("dialog");
    const scale = dialog.querySelector(".md-mermaid-scale")!;
    const shown = Number(dialog.querySelector("svg.md-mermaid-svg")!.getAttribute("width"));
    expect(shown).toBeLessThanOrEqual(925);
    expect(shown).toBeCloseTo(925, 0);
    expect(scale).toHaveTextContent(`${Math.round((925 / natural) * 100)}%`);
    await userEvent.click(within(dialog).getByRole("button", { name: "Zoom in" }));
    expect(scale).toHaveTextContent("75%");

    await userEvent.click(within(dialog).getByRole("button", { name: "Close diagram" }));
    expect(screen.queryByRole("dialog")).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "Expand diagram" }));
    dialog = screen.getByRole("dialog");
    await userEvent.click(dialog.querySelector(".md-mermaid-lb-stage")!);
    expect(screen.getByRole("dialog")).toBeInTheDocument();
    await userEvent.click(dialog.parentElement!);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("gives two diagrams in one document disjoint marker ids", async () => {
    const { container } = render(
      <MarkdownView text={[fence("flowchart LR\n  A --> B"), "Between.", fence("flowchart LR\n  C --> D")].join("\n\n")} />,
    );
    const [first, second] = await drawn(container, 2);
    const markers = (svg: SVGSVGElement) => [...svg.querySelectorAll("marker")].map((marker) => marker.id);
    expect(markers(first!)).toHaveLength(2);
    expect(markers(second!)).toHaveLength(2);
    expect(new Set([...markers(first!), ...markers(second!)]).size).toBe(4);
    for (const id of [...markers(first!), ...markers(second!)]) expect(id).toMatch(/^mmd-[A-Za-z0-9_-]+-arrowhead/);

    const end = (svg: SVGSVGElement) => svg.querySelector("polyline")!.getAttribute("marker-end")!;
    expect(end(first!)).toBe(`url(#${markers(first!)[0]})`);
    expect(end(second!)).toBe(`url(#${markers(second!)[0]})`);
    expect(end(first!)).not.toBe(end(second!));
    expect(document.querySelectorAll(`[id="${markers(first!)[0]}"]`)).toHaveLength(1);
  });

  it("stays an annotatable block: the + button, its path and line, and marks in the source view", async () => {
    const source = "flowchart LR\n  A --> B";
    const onBlockAnnotate = vi.fn();
    const onSelectMark = vi.fn();
    const mark: LocatedMark = { id: "m1", label: "1", start: 0, end: 9, status: "open", active: true };
    const { container } = render(
      <MarkdownView
        text={`Intro.\n\n${fence(source)}`}
        annotatable
        onBlockAnnotate={onBlockAnnotate}
        marksByBlock={new Map([["1", [mark]]])}
        onSelectMark={onSelectMark}
      />,
    );
    await drawn(container);
    const card = container.querySelector<HTMLElement>(".md-codeblock.md-mermaid")!;
    expect(card).toHaveAttribute("data-md-block", "1");
    expect(card).toHaveAttribute("data-md-line", "3");
    expect(card.querySelector(":scope > button.md-add")).not.toBeNull();
    await userEvent.click(within(card).getByRole("button", { name: "Comment on this block" }));
    expect(onBlockAnnotate).toHaveBeenCalledWith(expect.objectContaining({ path: "1", line: 3, text: source }));

    for (const selector of [".md-mermaid-bar", ".md-mermaid-stage"]) {
      expect(card.querySelector(selector), selector).toHaveAttribute("data-md-chrome");
    }
    expect(card).toHaveAttribute("data-marked");
    const pinned = card.querySelector('.md-mermaid-bar [data-mark-id="m1"]')!;
    expect(pinned).toHaveAttribute("data-active");
    expect(card.querySelector("mark")).toBeNull();
    await userEvent.click(within(pinned as HTMLElement).getByRole("button", { name: "Comment 1" }));
    expect(onSelectMark).toHaveBeenCalledWith("m1");

    await userEvent.click(within(card).getByRole("button", { name: "Code" }));
    const check = () => {
      const run = card.querySelector("pre.md-pre[data-lang='mermaid'] > code > span[data-o]")!;
      expect(run).toHaveAttribute("data-o", "0");
      expect(run).toHaveAttribute("data-l", String([...source].length));
      const highlight = run.querySelector("mark.an-mark")!;
      expect(highlight).toHaveAttribute("data-mark-id", "m1");
      expect(highlight).toHaveTextContent("flowchart");
      expect(run.querySelector(".an-pin")).toHaveTextContent("1");
      expect(card.querySelectorAll('[data-mark-id="m1"]')).toHaveLength(1);
      expect(card.querySelector(".md-mermaid-pins")).toBeNull();
      expect(card).not.toHaveAttribute("data-marked");
    };
    check();
    await userEvent.click(within(card).getByRole("button", { name: "Diagram" }));
    await userEvent.click(within(card).getByRole("button", { name: "Code" }));
    check();
    await userEvent.click(card.querySelector("mark.an-mark")!);
    expect(onSelectMark).toHaveBeenCalledTimes(2);
  });

  it.each([
    ["an unsupported diagram type", "gantt\n  title Plan\n  section A\n  Task one :a1, 2026-01-01, 30d"],
    ["malformed Mermaid", "sequenceDiagram\n  A->>"],
    ["a malformed header", "flowchart XX\n  A --> B"],
    ["text that is not Mermaid", "this is not a diagram"],
    ["an empty diagram", "flowchart LR"],
    ["a source past the size cap", `flowchart LR${"\n  A --> B".repeat(7200)}`],
  ])("falls back to the source for %s", async (_name, source) => {
    const writeText = clipboard();
    const { container } = render(<MarkdownView text={fence(source)} />);
    const hint = await screen.findByText("Source view (diagram could not be rendered)");
    expect(hint).toHaveClass("md-mermaid-hint");
    expect(hint).toHaveAttribute("data-md-chrome");
    expect(hint.closest(".md-mermaid-bar")).not.toBeNull();
    const card = container.querySelector(".md-codeblock.md-mermaid")!;
    expect(card).toHaveAttribute("data-view", "code");
    const pre = card.querySelector(":scope > pre.md-pre")!;
    expect(pre).toHaveAttribute("data-lang", "mermaid");
    expect(pre.textContent).toBe(source);
    expect(container.querySelector("svg.md-mermaid-svg, .md-mermaid-stage")).toBeNull();
    expect(screen.queryByRole("button", { name: "Diagram" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Expand diagram" })).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    await userEvent.click(screen.getByRole("button", { name: "Copy code" }));
    expect(writeText).toHaveBeenCalledWith(source);
    await act(async () => undefined);
  });

  it("leaves other fenced blocks alone", () => {
    const { container } = render(<MarkdownView text={"```ts\nconst a = 1;\n```"} />);
    expect(container.querySelector(".md-mermaid")).toBeNull();
    expect(container.querySelector(".md-codeblock > .md-code-h")).not.toBeNull();
  });
});

describe("Mermaid diagram styles", () => {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const read = (file: string) => readFileSync(path.join(here, "..", file), "utf8");
  const css = read("styles/markdown.css");
  const tokens = read("styles/tokens.css");
  const from = css.indexOf("\n.md-mermaid {");
  const to = css.indexOf("\n.md-table-wrap {");
  const rules = css.slice(from, to);

  it("is one section of the Markdown stylesheet", () => {
    expect(from).toBeGreaterThan(0);
    expect(to).toBeGreaterThan(from);
    expect(css.slice(0, from)).not.toContain("md-mermaid");
    expect(css.slice(to)).not.toContain("md-mermaid");
  });

  it("themes the diagram from tokens alone: no literal colour, no amber, nothing remote", () => {
    expect(rules).not.toMatch(/#[0-9a-fA-F]{3,8}\b|rgba?\(|hsla?\(/);
    expect(rules).not.toMatch(/amber/);
    expect(rules).not.toMatch(/@import|@font-face|url\(|https?:/);
    const used = new Set([...rules.matchAll(/var\((--[A-Za-z0-9_-]+)/g)].map((match) => match[1]!));
    expect(used.size).toBeGreaterThan(10);
    for (const name of used) {
      const local = new RegExp(`(?:^|[\\s;{])${name}:`).test(rules);
      expect(local || tokens.includes(`${name}:`), name).toBe(true);
    }
    for (const [, name, value] of rules.matchAll(/(--[A-Za-z0-9_-]+):\s*([^;]+);/g)) {
      expect(value, name).not.toMatch(new RegExp(`var\\(${name}\\b[,)]`));
    }
  });

  it("defines every variable and class the renderer's dropped stylesheet supplied", () => {
    const block = /\n\.md-mermaid-svg \{([^}]*)\}/.exec(rules)?.[1] ?? "";
    for (const name of [
      "--bg",
      "--_text",
      "--_text-sec",
      "--_text-muted",
      "--_text-faint",
      "--_line",
      "--_arrow",
      "--_node-fill",
      "--_node-stroke",
      "--_group-fill",
      "--_group-hdr",
      "--_inner-stroke",
      "--_key-badge",
      ...Array.from({ length: 8 }, (_, index) => `--xychart-color-${index}`),
      ...Array.from({ length: 8 }, (_, index) => `--xychart-bar-fill-${index}`),
    ]) {
      expect(block, name).toMatch(new RegExp(`(?:^|\\s)${name}:`));
    }
    expect(block).not.toMatch(/(?:^|\s)--fg:/);
    for (const name of [
      "mono",
      "xychart-grid",
      "xychart-bar",
      "xychart-line",
      "xychart-line-shadow",
      "xychart-dot",
      "xychart-label",
      "xychart-axis-title",
      "xychart-title",
      ...Array.from({ length: 8 }, (_, index) => `xychart-color-${index}`),
    ]) {
      expect(rules, name).toContain(`.md-mermaid-svg .${name} {`);
    }
  });

  it("scrolls a wide diagram inside its stage and keeps Copy visible", () => {
    const body = (selector: string) => {
      const start = rules.indexOf(`\n${selector} {`);
      expect(start, selector).toBeGreaterThanOrEqual(0);
      return rules.slice(start, rules.indexOf("}", start));
    };
    expect(body(".md-mermaid-stage")).toMatch(/overflow-x: auto;[^]*overflow-y: hidden;/);
    expect(body(".md-mermaid-bar")).toContain("border-bottom: 1px solid var(--line);");
    expect(body(".md-mermaid-stage[data-fit] > .md-mermaid-svg")).toMatch(/max-width: 100%;[^]*height: auto;/);
    expect(rules).not.toMatch(/\.md-mermaid-copy[^{]*\{[^}]*opacity: 0/);
  });
});
