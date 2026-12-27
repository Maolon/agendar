import { describe, expect, it } from "vitest";
import { parseMarkdown, type MdBlock } from "../state/markdown";

type Of<K extends MdBlock["kind"]> = Extract<MdBlock, { kind: K }>;

describe("Markdown source lines", () => {
  it("gives each top-level block the 1-based line it starts on, across blank lines", () => {
    const blocks = parseMarkdown(
      [
        "# Title",
        "",
        "",
        "First paragraph",
        "continues here",
        "",
        "```ts",
        "let a = 1;",
        "",
        "```",
        "---",
        "## Next",
        "tail",
      ].join("\n"),
    );
    expect(blocks.map((block) => [block.kind, block.line])).toEqual([
      ["h", 1],
      ["p", 4],
      ["code", 7],
      ["hr", 11],
      ["h", 12],
      ["p", 13],
    ]);
    expect((blocks[2] as Of<"code">).text).toBe("let a = 1;\n");
  });

  it("counts CRLF sources the same", () => {
    const blocks = parseMarkdown("a\r\n\r\nb\r\n");
    expect(blocks.map((block) => block.line)).toEqual([1, 3]);
  });

  it("tracks the header and every body row of a table", () => {
    const blocks = parseMarkdown(["intro", "", "| a | b |", "| --- | --- |", "| 1 | 2 |", "| 3 | 4 |", "", "after"].join("\n"));
    const table = blocks[1] as Of<"table">;
    expect(table.line).toBe(3);
    expect(table.rowLines).toEqual([5, 6]);
    expect(blocks[2]!.line).toBe(8);
  });

  it("tracks list items and nested lists, including loose items after blank lines", () => {
    const blocks = parseMarkdown(
      [
        "Intro",
        "",
        "1. one",
        "   - nested a",
        "   - nested b",
        "2. two",
        "",
        "3. three",
        "",
        "   more about three",
      ].join("\n"),
    );
    const list = blocks[1] as Of<"ol">;
    expect(list.line).toBe(3);
    expect(list.items.map((item) => item.line)).toEqual([3, 6, 8]);
    const nested = list.items[0]!.children[0] as Of<"ul">;
    expect(nested.line).toBe(4);
    expect(nested.items.map((item) => item.line)).toEqual([4, 5]);
    const loose = list.items[2]!.children[0] as Of<"p">;
    expect(loose).toMatchObject({ kind: "p", text: "more about three", line: 10 });
  });

  it("tracks blocks inside blockquotes, nested quotes included", () => {
    const blocks = parseMarkdown(["text", "", "> quoted line", ">", "> - item", "> > deeper"].join("\n"));
    const quote = blocks[1] as Of<"quote">;
    expect(quote.line).toBe(3);
    expect(quote.blocks.map((block) => [block.kind, block.line])).toEqual([
      ["p", 3],
      ["ul", 5],
      ["quote", 6],
    ]);
    expect((quote.blocks[1] as Of<"ul">).items[0]!.line).toBe(5);
    expect((quote.blocks[2] as Of<"quote">).blocks[0]!.line).toBe(6);
  });

  it("keeps rules and headings on their own lines", () => {
    const blocks = parseMarkdown(["***", "### h3", "para", "- - -"].join("\n"));
    expect(blocks.map((block) => [block.kind, block.line])).toEqual([
      ["hr", 1],
      ["h", 2],
      ["p", 3],
      ["hr", 4],
    ]);
  });
});
