import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { MarkdownView } from "../components/MarkdownView";
import { DeepLinkContext } from "../state/deepLinks";
import { parseInline, parseMarkdown, type MdBlock } from "../state/markdown";
import { makeProject } from "./fixtures";

const here = path.dirname(fileURLToPath(import.meta.url));

type Table = Extract<MdBlock, { kind: "table" }>;
type List = Extract<MdBlock, { kind: "ul" }>;

describe("shared Markdown parser", () => {

  it("parses GFM tables with alignment, optional outer pipes, escaped pipes and ragged rows", () => {
    const blocks = parseMarkdown(
      [
        "Intro line",
        "| Name | Score | Note |",
        "| :--- | ---: | :-: |",
        "| **a** | 1 | `x \\| y` |",
        "b | 2",
        "| c | 3 | d | extra |",
        "",
        "after",
      ].join("\n"),
    );
    expect(blocks.map((block) => block.kind)).toEqual(["p", "table", "p"]);
    const table = blocks[1] as Table;
    expect(table.headers).toEqual(["Name", "Score", "Note"]);
    expect(table.alignments).toEqual(["left", "right", "center"]);
    expect(table.rows).toEqual([
      ["**a**", "1", "`x | y`"],
      ["b", "2", ""],
      ["c", "3", "d"],
    ]);
  });

  it("parses a table without outer pipes and with no alignment", () => {
    const [table] = parseMarkdown("a | b\n--- | ---\n1 | 2") as [Table];
    expect(table).toEqual({
      kind: "table",
      line: 1,
      headers: ["a", "b"],
      alignments: [null, null],
      rows: [["1", "2"]],
      rowLines: [3],
    });
  });

  it("leaves pipes that are not a table as text", () => {
    expect(parseMarkdown("a | b\nnot a separator")).toEqual([{ kind: "p", line: 1, text: "a | b\nnot a separator" }]);
    expect(parseMarkdown("| a | b |\n| --- |")[0]!.kind).toBe("p");
  });

  it("parses task items and keeps plain items plain", () => {
    const [list] = parseMarkdown("- [ ] open\n- [x] done\n- [X] also done\n- plain\n- [link](https://a.test)") as [List];
    expect(list.items.map((item) => [item.text, item.checked])).toEqual([
      ["open", false],
      ["done", true],
      ["also done", true],
      ["plain", undefined],
      ["[link](https://a.test)", undefined],
    ]);
  });

  it("keeps heading levels one to six", () => {
    const blocks = parseMarkdown("# one\n## two\n### three\n#### four\n##### five\n###### six");
    expect(blocks.map((block) => (block.kind === "h" ? block.level : 0))).toEqual([1, 2, 3, 4, 5, 6]);
  });

  it("parses images as labels that never leak a bang and keep only https targets", () => {
    expect(parseInline("see ![diagram](https://cdn.test/a.png) now")).toEqual([
      { kind: "text", text: "see " },
      { kind: "image", alt: "diagram", href: "https://cdn.test/a.png" },
      { kind: "text", text: " now" },
    ]);
    expect(parseInline("![x](javascript:alert(1)) ![y](data:image/png;base64,AAA) ![z](file:///etc/passwd)")).toEqual([
      { kind: "image", alt: "x", href: null },
      { kind: "text", text: " " },
      { kind: "image", alt: "y", href: null },
      { kind: "text", text: " " },
      { kind: "image", alt: "z", href: null },
    ]);
  });
});

describe("MarkdownView", () => {
  it("renders tables, tasks and headings as plain elements", () => {
    const { container } = render(
      <MarkdownView
        text={["# Title", "", "| 名称 | 值 |", "|:--|--:|", "| *中文* | `42` |", "", "- [x] shipped", "- [ ] pending"].join("\n")}
      />,
    );
    const table = container.querySelector(".md-table-wrap > table.md-table")!;
    expect(within(table as HTMLElement).getAllByRole("columnheader").map((th) => th.textContent)).toEqual(["名称", "值"]);
    const cells = table.querySelectorAll("td");
    expect(cells[0]!.querySelector("em")).toHaveTextContent("中文");
    expect(cells[1]!.querySelector("code.md-code")).toHaveTextContent("42");
    expect(cells[1]).toHaveAttribute("data-align", "right");
    expect(container.querySelector("h3.md-h1")).toHaveTextContent("Title");

    const boxes = screen.getAllByRole("checkbox");
    expect(boxes.map((box) => (box as HTMLInputElement).checked)).toEqual([true, false]);
    for (const box of boxes) expect(box).toBeDisabled();
  });

  it("never loads an image and links only https", () => {
    const { container } = render(
      <MarkdownView
        text={[
          "![remote](https://cdn.test/a.png) ![local](file:///x.png)",
          "[js](javascript:alert(1)) [plain](http://a.test) [data](data:text/html,hi) [ok](https://ok.test)",
          '<img src=x onerror="alert(1)"><script>alert(1)</script>',
        ].join("\n\n")}
      />,
    );
    expect(container.querySelector("img, script, iframe")).toBeNull();
    const hrefs = [...container.querySelectorAll("a")].map((anchor) => anchor.getAttribute("href"));
    expect(hrefs).toEqual(["https://cdn.test/a.png", "https://ok.test/"]);
    expect(container).toHaveTextContent("Image: remote");
    expect(container).toHaveTextContent("Image: local");
    expect(container).toHaveTextContent("[js](javascript:alert(1))");
    expect(container).toHaveTextContent('<img src=x onerror="alert(1)"><script>alert(1)</script>');
  });

  it("shows code with its language and copies it", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const { container } = render(<MarkdownView text={"```ts\nconst a = 1;\n```"} />);
    expect(container.querySelector(".md-codeblock")).not.toHaveClass("md-mermaid");
    const pre = container.querySelector("pre.md-pre")!;
    expect(pre).toHaveAttribute("data-lang", "ts");
    expect(pre).toHaveTextContent("const a = 1;");
    expect(pre.querySelector("button")).toBeNull();
    expect(container.querySelector(".md-lang")).toHaveTextContent("ts");

    await userEvent.click(screen.getByRole("button", { name: "Copy code" }));
    expect(writeText).toHaveBeenCalledWith("const a = 1;");
    expect(await screen.findByText("Copied")).toBeInTheDocument();
    await act(async () => undefined);
  });

  it("draws a Mermaid block as a diagram, its source and Copy one click away", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const source = "graph TD\n  A --> B";
    const { container } = render(<MarkdownView text={`\`\`\`mermaid\n${source}\n\`\`\``} />);
    const svg = await screen.findByRole("img", { name: "Mermaid diagram" });
    expect(svg.tagName).toBe("svg");
    expect(svg.closest(".md-codeblock.md-mermaid")).not.toBeNull();
    expect(svg.querySelectorAll("text")).toHaveLength(2);
    expect(container.querySelector(".md-lang")).toHaveTextContent("mermaid");
    expect(container.querySelector("pre")).toBeNull();
    expect(container.querySelector("style, script, foreignObject, img, iframe")).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "Code" }));
    const pre = container.querySelector("pre.md-pre")!;
    expect(pre).toHaveAttribute("data-lang", "mermaid");
    expect(pre.textContent).toBe(source);
    expect(container.querySelector("svg.md-mermaid-svg")).toBeNull();

    await userEvent.click(screen.getByRole("button", { name: "Copy code" }));
    expect(writeText).toHaveBeenCalledWith(source);
    expect(await screen.findByText("Copied")).toBeInTheDocument();
    await act(async () => undefined);
  });

  it("opens agendar:// links in the app outside Threads", async () => {
    const onOpen = vi.fn();
    const project = makeProject("alpha");
    render(
      <DeepLinkContext.Provider value={onOpen}>
        <MarkdownView text="See [the plan](agendar://step/core/one) and agendar://step/core/two." links={{ active: project }} />
      </DeepLinkContext.Provider>,
    );
    await userEvent.click(screen.getByRole("button", { name: "Open the plan" }));
    expect(onOpen).toHaveBeenCalledWith({ kind: "step", project: "alpha", node: "core/one" });
    await userEvent.click(screen.getByRole("button", { name: /core\/two/ }));
    expect(onOpen).toHaveBeenLastCalledWith({ kind: "step", project: "alpha", node: "core/two" });
  });

  it("holds no HTML sinks in the Markdown, Mermaid and report sources", () => {
    for (const file of [
      "../components/MarkdownView.tsx",
      "../components/MailMarkdown.tsx",
      "../components/Report.tsx",
      "../state/markdown.ts",
      "../components/MermaidDiagram.tsx",
      "../state/mermaidSvg.ts",
    ]) {
      const source = readFileSync(path.join(here, file), "utf8");
      expect(source, file).not.toMatch(/dangerouslySetInnerHTML|\.innerHTML|<iframe|<img|<script/);
    }
    for (const file of ["../components/MermaidDiagram.tsx", "../state/mermaidSvg.ts"]) {
      const source = readFileSync(path.join(here, file), "utf8");
      expect(source, file).not.toMatch(/\beval\s*\(|new Function\b|insertAdjacentHTML|outerHTML|document\.write/);
    }
  });
});
