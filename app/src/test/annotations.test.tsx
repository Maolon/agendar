import { fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MarkdownView } from "../components/MarkdownView";
import {
  blockMetaMap,
  clearDrafts,
  createBlockAnchor,
  extractAnchorFromSelection,
  formatAnnotationsMarkdown,
  groupMarks,
  indexBlocks,
  loadDrafts,
  locateAnchors,
  MAX_MAIL_BODY,
  saveDrafts,
  scalarLength,
  scalarSlice,
  type AnnotationDraft,
  type BlockMeta,
  type LocatedMark,
  type ReportAnchor,
} from "../state/annotations";
import { parseMarkdown } from "../state/markdown";

const SHA = "4f1c9a2e7b10".padEnd(64, "0");

const DOC = [
  "# 结论先说",
  "",
  "Siri **新架构**需 A17 Pro 及以上 😀 ok",
  "",
  "| 机型 | 支持 |",
  "| --- | --- |",
  "| iPhone 15 | `否` |",
  "| iPhone 15 Pro | 是 |",
  "",
  "## 风险",
  "",
  "- 预计 2026 年 Q2 开放第三方",
  "  - 嵌套 [链接](https://a.test) 项",
  "",
  "> 引用 *一段*",
  "",
  "```ts",
  "const a = 1;",
  "```",
].join("\n");

function metas(text = DOC): BlockMeta[] {
  return indexBlocks(parseMarkdown(text));
}

function anchor(overrides: Partial<ReportAnchor>): ReportAnchor {
  return { doc: SHA, block: "0", line: 1, quote: "", prefix: "", suffix: "", start: 0, end: 0, section: [], ...overrides };
}

describe("Unicode scalars", () => {
  it("counts scalars like Rust chars().count(): CJK and surrogate-pair emoji are one each", () => {
    expect(scalarLength("abc")).toBe(3);
    expect(scalarLength("新架构")).toBe(3);
    expect(scalarLength("😀")).toBe(1);
    expect("😀".length).toBe(2);
    expect(scalarLength("a😀b👍🏽")).toBe(5);
  });

  it("slices by scalars without splitting a surrogate pair", () => {
    expect(scalarSlice("a😀b", 1, 2)).toBe("😀");
    expect(scalarSlice("a😀b", 2)).toBe("b");
    expect(scalarSlice("中文😀", -5, 2)).toBe("中文");
  });
});

describe("block index", () => {
  it("lists every block by path with its line, plain text and heading breadcrumb", () => {
    const byPath = blockMetaMap(metas());
    expect(byPath.get("0")).toMatchObject({ line: 1, text: "结论先说", section: ["结论先说"] });
    expect(byPath.get("1")).toMatchObject({ line: 3, text: "Siri 新架构需 A17 Pro 及以上 😀 ok", section: ["结论先说"] });
    expect(byPath.get("2")).toMatchObject({ line: 5, text: "" });
    expect(byPath.get("2.h")).toMatchObject({ line: 5, text: "机型 | 支持" });
    expect(byPath.get("2.r0")).toMatchObject({ line: 7, text: "iPhone 15 | 否" });
    expect(byPath.get("2.r1")).toMatchObject({ line: 8, text: "iPhone 15 Pro | 是" });
    expect(byPath.get("3")).toMatchObject({ line: 10, section: ["结论先说", "风险"] });
    expect(byPath.get("4.0")).toMatchObject({ line: 12, text: "预计 2026 年 Q2 开放第三方" });
    expect(byPath.get("4.0.0.0")).toMatchObject({ line: 13, text: "嵌套 链接 项", section: ["结论先说", "风险"] });
    expect(byPath.get("5.0")).toMatchObject({ line: 15, text: "引用 一段" });
    expect(byPath.get("6")).toMatchObject({ line: 17, text: "const a = 1;" });
  });
});

describe("block anchors", () => {
  it("quotes the whole block, trimmed and capped at 200 scalars", () => {
    const long = `  ${"字".repeat(250)}  `;
    const made = createBlockAnchor(SHA, "4", long, 9, ["A"]);
    expect(scalarLength(made.quote)).toBe(200);
    expect(made).toMatchObject({ doc: SHA, block: "4", line: 9, start: 2, end: 202, prefix: "  ", section: ["A"] });
    expect(scalarLength(made.suffix)).toBe(32);
  });
});

describe("relocation", () => {
  const blocks = metas();

  it("hits directly when the block and offsets still hold the quote", () => {
    const [hit] = locateAnchors(blocks, [anchor({ block: "1", quote: "A17", start: 10, end: 13 })]);
    expect(hit).toMatchObject({ block: "1", start: 10, end: 13 });
    expect(hit!.unlocated).toBeUndefined();
  });

  it("finds the context inside the same block when offsets moved", () => {
    const [hit] = locateAnchors(blocks, [anchor({ block: "1", quote: "😀", prefix: "及以上 ", suffix: " ok", start: 0, end: 1 })]);
    expect(hit).toMatchObject({ block: "1", start: 22, end: 23 });
    expect(scalarSlice(blocks[1]!.text, hit!.start, hit!.end)).toBe("😀");
  });

  it("falls back to the quote alone inside the block, nearest the old offset", () => {
    const text = [{ path: "0", line: 1, text: "ab ab ab", section: [] }];
    const [hit] = locateAnchors(text, [anchor({ block: "0", quote: "ab", prefix: "zz", start: 5, end: 7 })]);
    expect(hit).toMatchObject({ start: 6, end: 8 });
  });

  it("searches the whole document when the block path changed", () => {
    const [hit] = locateAnchors(blocks, [
      anchor({ block: "9", quote: "Pro", prefix: "iPhone 15 ", suffix: " | 是", start: 0, end: 3 }),
    ]);
    expect(hit).toMatchObject({ block: "2.r1", start: 10, end: 13 });
    const [loose] = locateAnchors(blocks, [anchor({ block: "9", quote: "第三方", prefix: "nope" })]);
    expect(loose).toMatchObject({ block: "4.0", start: 15, end: 18 });
  });

  it("never drops an anchor it cannot find", () => {
    const lost = anchor({ block: "1", quote: "not in the report", start: 2, end: 19 });
    const [miss] = locateAnchors(blocks, [lost]);
    expect(miss).toEqual({ anchor: lost, block: "1", start: 2, end: 19, unlocated: true });
  });

  it("groups marks by block in document order", () => {
    const mark = (id: string, start: number, end: number): LocatedMark => ({ id, label: id, start, end, status: "open" });
    const grouped = groupMarks([
      { block: "1", mark: mark("b", 5, 6) },
      { block: "2.r0", mark: mark("c", 0, 1) },
      { block: "1", mark: mark("a", 0, 9) },
    ]);
    expect(grouped.get("1")!.map((m) => m.id)).toEqual(["a", "b"]);
    expect(grouped.get("2.r0")!.map((m) => m.id)).toEqual(["c"]);
  });
});

describe("message body", () => {
  const item = (n: number, text = `comment ${n}`): { anchor: ReportAnchor; text: string } => ({
    anchor: anchor({ quote: `quoted\ntext ${n}`, line: 40 + n, section: ["结论先说", "表格"] }),
    text,
  });

  it("formats numbered items with section, line, folded quote and comment (zh)", () => {
    const [body, ...rest] = formatAnnotationsMarkdown("报告 (v3)", SHA, [item(1), item(2, "第一行\n第二行")], "zh-Hans");
    expect(rest).toEqual([]);
    expect(body).toBe(
      [
        "**批注 · 报告 (v3)**（2 条 · `report:4f1c9a2e7b10`）",
        "",
        "1. §结论先说 › 表格 · L41",
        "   > quoted text 1",
        "   comment 1",
        "",
        "2. §结论先说 › 表格 · L42",
        "   > quoted text 2",
        "   第一行",
        "   第二行",
      ].join("\n"),
    );
  });

  it("uses the English and Traditional headers and omits an empty section", () => {
    const plain = { anchor: anchor({ quote: "x", line: 3 }), text: "y" };
    const [en] = formatAnnotationsMarkdown("Plan", SHA, [plain], "en");
    expect(en).toBe("**Annotations · Plan** (1 · `report:4f1c9a2e7b10`)\n\n1. L3\n   > x\n   y");
    const [hant] = formatAnnotationsMarkdown("Plan", SHA, [plain], "zh-Hant");
    expect(hant!.startsWith("**批註 · Plan**（1 條 · ")).toBe(true);
  });

  it("caps the sent quote at 120 scalars", () => {
    const [body] = formatAnnotationsMarkdown("T", SHA, [{ anchor: anchor({ quote: "😀".repeat(200) }), text: "c" }], "en");
    const quoteLine = body!.split("\n").find((line) => line.includes("> "))!;
    expect(scalarLength(quoteLine.trim())).toBe(2 + 120 + 1);
  });

  it("splits at item boundaries into bodies of at most 4000 scalars, numbering across them", () => {
    const items = Array.from({ length: 20 }, (_, index) => item(index + 1, "批".repeat(290)));
    const bodies = formatAnnotationsMarkdown("长报告", SHA, items, "zh-Hans");
    expect(bodies.length).toBeGreaterThan(1);
    for (const body of bodies) expect(scalarLength(body)).toBeLessThanOrEqual(MAX_MAIL_BODY);
    expect(bodies[0]!.startsWith("**批注 · 长报告**（20 条 · ")).toBe(true);
    bodies.slice(1).forEach((body, index) => {
      expect(body.startsWith(`**批注 · 长报告**（续 ${index + 2}/${bodies.length} · `)).toBe(true);
    });
    const numbers = bodies.flatMap((body) => [...body.matchAll(/^(\d+)\. §/gm)].map((match) => Number(match[1])));
    expect(numbers).toEqual(Array.from({ length: 20 }, (_, index) => index + 1));
    expect(bodies.join("").split("批".repeat(290)).length - 1).toBe(20);
  });

  it("uses (cont. n/m) for English continuations", () => {
    const items = Array.from({ length: 20 }, (_, index) => item(index + 1, "x".repeat(300)));
    const bodies = formatAnnotationsMarkdown("Long", SHA, items, "en");
    expect(bodies[1]!.startsWith(`**Annotations · Long** (cont. 2/${bodies.length} · `)).toBe(true);
  });

  it("shortens only a comment too long to fit even alone", () => {
    const [body, ...rest] = formatAnnotationsMarkdown("T", SHA, [item(1, "y".repeat(5000))], "en");
    expect(rest).toEqual([]);
    expect(scalarLength(body!)).toBeLessThanOrEqual(MAX_MAIL_BODY);
    expect(body!.endsWith("…")).toBe(true);
  });
});

describe("draft store", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    window.localStorage.clear();
  });

  const draft = (id: string): AnnotationDraft => ({ id, anchor: anchor({ quote: id }), text: `t-${id}`, createdAt: 1 });

  it("keeps drafts per project and report in localStorage", () => {
    saveDrafts("alpha", SHA, [draft("a"), draft("b")]);
    expect(window.localStorage.getItem(`agendar.annot.v1:alpha:${SHA}`)).toContain('"t-a"');
    expect(loadDrafts("alpha", SHA).map((d) => d.id)).toEqual(["a", "b"]);
    expect(loadDrafts("beta", SHA)).toEqual([]);
    clearDrafts("alpha", SHA);
    expect(window.localStorage.getItem(`agendar.annot.v1:alpha:${SHA}`)).toBeNull();
    expect(loadDrafts("alpha", SHA)).toEqual([]);
  });

  it("drops malformed entries and survives corrupt JSON", () => {
    window.localStorage.setItem(`agendar.annot.v1:p:${SHA}`, JSON.stringify([draft("ok"), { id: 3 }, null]));
    expect(loadDrafts("p", SHA).map((d) => d.id)).toEqual(["ok"]);
    window.localStorage.setItem(`agendar.annot.v1:q:${SHA}`, "{not json");
    expect(loadDrafts("q", SHA)).toEqual([]);
  });

  it("falls back to memory when storage throws", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("quota");
    });
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("denied");
    });
    saveDrafts("m", SHA, [draft("kept")]);
    expect(loadDrafts("m", SHA).map((d) => d.id)).toEqual(["kept"]);
    clearDrafts("m", SHA);
    expect(loadDrafts("m", SHA)).toEqual([]);
  });
});

function renderDoc(text = DOC) {
  const view = render(<MarkdownView text={text} annotatable />);
  const root = view.container.firstElementChild!;
  const meta = blockMetaMap(metas(text));
  return { root, meta, ...view };
}

function find(el: Element, needle: string): { node: Text; at: number } {
  const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
  for (let node = walker.nextNode() as Text | null; node; node = walker.nextNode() as Text | null) {
    const at = node.data.indexOf(needle);
    if (at >= 0) return { node, at };
  }
  throw new Error(`no text ${needle}`);
}

function select(start: { node: Node; at: number }, end: { node: Node; at: number }): Selection {
  const range = document.createRange();
  range.setStart(start.node, start.at);
  range.setEnd(end.node, end.at);
  const selection = window.getSelection()!;
  selection.removeAllRanges();
  selection.addRange(range);
  return selection;
}

describe("selection anchors", () => {
  afterEach(() => window.getSelection()?.removeAllRanges());

  it("maps a selection across inline formatting to exact scalar offsets, with context", () => {
    const { root, meta } = renderDoc();
    const p = root.querySelector('[data-md-block="1"]')!;
    const from = find(p, "架构");
    const to = find(p, "Pro");
    const got = extractAnchorFromSelection(root, select(from, { node: to.node, at: to.at + 3 }), SHA, meta)!;
    expect(got).toMatchObject({ doc: SHA, block: "1", line: 3, quote: "架构需 A17 Pro", start: 6, end: 17, section: ["结论先说"] });
    expect(got.prefix).toBe("Siri 新");
    expect(got.suffix).toBe(" 及以上 😀 ok");
    expect(scalarSlice(meta.get("1")!.text, got.start, got.end)).toBe(got.quote);
  });

  it("counts an emoji as one scalar in offsets", () => {
    const { root, meta } = renderDoc();
    const p = root.querySelector('[data-md-block="1"]')!;
    const emoji = find(p, "😀");
    const got = extractAnchorFromSelection(root, select(emoji, { node: emoji.node, at: emoji.at + 2 }), SHA, meta)!;
    expect(got).toMatchObject({ quote: "😀", start: 22, end: 23, suffix: " ok" });
  });

  it("clamps a selection crossing blocks to the block it starts in, and trims whitespace", () => {
    const { root, meta } = renderDoc();
    const from = find(root.querySelector('[data-md-block="1"]')!, " 及以上");
    const to = find(root.querySelector('[data-md-block="2.r0"]')!, "15");
    const got = extractAnchorFromSelection(root, select(from, to), SHA, meta)!;
    expect(got).toMatchObject({ block: "1", quote: "及以上 😀 ok", start: 18, end: 26, suffix: "" });
  });

  it("anchors table rows with the cell separator in the row text", () => {
    const { root, meta } = renderDoc();
    const row = root.querySelector('[data-md-block="2.r0"]')!;
    expect(row).toHaveAttribute("data-md-line", "7");
    const code = find(row, "否");
    const got = extractAnchorFromSelection(root, select(code, { node: code.node, at: code.at + 1 }), SHA, meta)!;
    expect(got).toMatchObject({ block: "2.r0", line: 7, quote: "否", start: 12, end: 13, prefix: "iPhone 15 | " });
  });

  it("anchors a nested list item to its own path and line", () => {
    const { root, meta } = renderDoc();
    const item = root.querySelector('[data-md-block="4.0.0.0"]')!;
    expect(item.tagName).toBe("LI");
    const link = find(item, "链接");
    const got = extractAnchorFromSelection(root, select(link, { node: link.node, at: link.at + 2 }), SHA, meta)!;
    expect(got).toMatchObject({ block: "4.0.0.0", line: 13, quote: "链接", start: 3, end: 5 });
  });

  it("skips code block chrome and offsets code text", () => {
    const { root, meta } = renderDoc();
    const block = root.querySelector('[data-md-block="6"]')!;
    expect(block.querySelector(".md-code-h")).toHaveAttribute("data-md-chrome");
    const one = find(block.querySelector("pre")!, "1;");
    const got = extractAnchorFromSelection(root, select(one, { node: one.node, at: one.at + 1 }), SHA, meta)!;
    expect(got).toMatchObject({ block: "6", quote: "1", start: 10, end: 11, prefix: "const a = " });
  });

  it("resolves element boundaries (a whole paragraph selected) to the block text", () => {
    const { root, meta } = renderDoc();
    const quoteP = root.querySelector('[data-md-block="5.0"]')!;
    const got = extractAnchorFromSelection(root, select({ node: quoteP, at: 0 }, { node: quoteP, at: quoteP.childNodes.length }), SHA, meta)!;
    expect(got).toMatchObject({ block: "5.0", quote: "引用 一段", start: 0, end: 5, line: 15 });
  });

  it("returns null for an empty selection, a selection outside the report, or chrome only", () => {
    const { root, meta } = renderDoc();
    expect(extractAnchorFromSelection(root, null, SHA, meta)).toBeNull();
    const p = root.querySelector('[data-md-block="1"]')!;
    const at = find(p, "Siri");
    expect(extractAnchorFromSelection(root, select(at, at), SHA, meta)).toBeNull();
    const outside = document.createElement("p");
    outside.textContent = "elsewhere";
    document.body.append(outside);
    const text = outside.firstChild!;
    expect(extractAnchorFromSelection(root, select({ node: text, at: 0 }, { node: text, at: 4 }), SHA, meta)).toBeNull();
    outside.remove();
    const lang = find(root.querySelector(".md-lang")!, "ts");
    expect(extractAnchorFromSelection(root, select(lang, { node: lang.node, at: 2 }), SHA, meta)).toBeNull();
  });

  it("keeps offsets exact with marks rendered, ignoring pin labels", () => {
    const text = "Alpha beta gamma delta";
    const marks = new Map([["0", [{ id: "m1", label: "1", start: 6, end: 10, status: "open" as const }]]]);
    const view = render(<MarkdownView text={text} annotatable marksByBlock={marks} />);
    const root = view.container.firstElementChild!;
    const meta = blockMetaMap(metas(text));
    const from = find(root, "gamma");
    const got = extractAnchorFromSelection(root, select(from, { node: from.node, at: from.at + 5 }), SHA, meta)!;
    expect(got).toMatchObject({ quote: "gamma", start: 11, end: 16 });
  });
});

describe("MarkdownView annotation rendering", () => {
  it("puts paths and lines on blocks in every view, and offset spans only when annotatable", () => {
    const plain = render(<MarkdownView text={DOC} />);
    expect(plain.container.querySelector('p[data-md-block="1"]')).toHaveAttribute("data-md-line", "3");
    expect(plain.container.querySelector('tr[data-md-block="2.h"]')).not.toBeNull();
    expect(plain.container.querySelector("[data-o]")).toBeNull();
    expect(plain.container.querySelector(".md-add, mark")).toBeNull();
    plain.unmount();

    const { root } = renderDoc();
    expect(root).toHaveClass("md-annot");
    for (const meta of metas()) {
      const el = root.querySelector(`[data-md-block="${meta.path}"]`)!;
      const spans = [...el.querySelectorAll("[data-o]")].filter((span) => span.closest("[data-md-block]") === el);
      const total = spans.reduce((sum, span) => sum + Number(span.getAttribute("data-l")), 0);
      const seps = meta.path.includes(".r") || meta.path.endsWith(".h") ? (meta.text.split(" | ").length - 1) * 3 : 0;
      expect(total + seps).toBe(scalarLength(meta.text));
    }
  });

  it("splits text along overlapping marks without changing the text, with a pin at each end", () => {
    const onSelectMark = vi.fn();
    const marks = new Map<string, LocatedMark[]>([
      [
        "0",
        [
          { id: "a", label: "1", start: 0, end: 10, status: "open", active: true },
          { id: "b", label: "2", start: 6, end: 16, status: "addressed", draft: true },
        ],
      ],
    ]);
    const { container } = render(
      <MarkdownView text={"Alpha **beta** gamma delta"} annotatable marksByBlock={marks} onSelectMark={onSelectMark} />,
    );
    const p = container.querySelector('[data-md-block="0"]')!;
    const a = [...p.querySelectorAll('mark[data-mark-id="a"]')];
    const b = [...p.querySelectorAll('mark[data-mark-id="b"]')];
    expect(a.map((m) => m.textContent).join("")).toBe("Alpha beta");
    expect(b.map((m) => m.textContent).join("")).toBe("beta gamma");
    expect(a[0]).toHaveAttribute("data-active");
    expect(b[0]).toHaveAttribute("data-draft");
    expect(b[0]).toHaveAttribute("data-status", "addressed");
    expect(p.querySelector('mark[data-mark-id="a"] > mark[data-mark-id="b"]')).toHaveTextContent("beta");
    const pins = [...p.querySelectorAll(".an-pin")];
    expect(pins.map((pin) => pin.textContent)).toEqual(["1", "2"]);
    for (const pin of pins) expect(pin).toHaveAttribute("data-md-chrome");
    const clone = p.cloneNode(true) as Element;
    for (const pin of clone.querySelectorAll("[data-md-chrome]")) pin.remove();
    expect(clone.textContent).toBe("Alpha beta gamma delta");

    fireEvent.click(pins[1]!);
    expect(onSelectMark).toHaveBeenCalledWith("b");
    fireEvent.click(a[0]!);
    expect(onSelectMark).toHaveBeenLastCalledWith("a");
  });

  it("offers a + per text block that hands over the block's meta", () => {
    const onBlockAnnotate = vi.fn();
    const { container } = render(<MarkdownView text={DOC} annotatable onBlockAnnotate={onBlockAnnotate} />);
    const row = container.querySelector('[data-md-block="2.r1"]')!;
    fireEvent.click(row.querySelector("button.md-add")!);
    expect(onBlockAnnotate).toHaveBeenCalledWith(
      expect.objectContaining({ path: "2.r1", line: 8, text: "iPhone 15 Pro | 是", section: ["结论先说"] }),
    );
    expect(container.querySelector('[data-md-block="2"] > button.md-add')).toBeNull();
    expect(container.querySelector('ul[data-md-block="4"] > button.md-add')).toBeNull();
    expect(container.querySelectorAll("button.md-add")).toHaveLength(
      metas().filter((meta) => meta.text.trim()).length,
    );
  });

  it("stays plain React: no mark or offset span leaks raw HTML", () => {
    const hostile = '<img src=x onerror="alert(1)"> **<b>x</b>**';
    const marks = new Map([["0", [{ id: "m", label: "1", start: 0, end: 5, status: "open" as const }]]]);
    const { container } = render(<MarkdownView text={hostile} annotatable marksByBlock={marks} />);
    expect(container.querySelector("img, b, script")).toBeNull();
    expect(container.querySelector("mark")).toHaveTextContent("<img");
  });
});
