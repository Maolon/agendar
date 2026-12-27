import { describe, expect, it } from "vitest";
import { parseSync } from "vite";
import { commentsIn, withoutComments } from "../../../scripts/check-comments.mjs";

const texts = (file: string, source: string) =>
  commentsIn(file, source, parseSync).map((comment) => comment.text);

describe("comment lint", () => {
  it("finds every Rust comment and nothing inside literals", () => {
    const source = [
      "//! crate",
      'let a = "// no \\" // no"; // yes',
      'let b = r#"/* no " */"#; /* a /* nested */ b */',
      "let c = '\"'; let d: &'static str = \"/* no */\"; let e = '\\''; // tail",
      'let f = br"\\"; let g = b\'"\'; let r#type = 1; // end',
    ].join("\n");
    expect(texts("a.rs", source)).toEqual(["//! crate", "// yes", "/* a /* nested */ b */", "// tail", "// end"]);
  });

  it("keeps clap help text but not other comments beside it", () => {
    const source = "#[derive(Debug, Args)]\nstruct A {\n  /// Shown by --help.\n  a: u8, // no\n}";
    expect(texts("a.rs", source)).toEqual(["// no"]);
    expect(texts("b.rs", "/// Not help.\nstruct A;")).toEqual(["/// Not help."]);
  });

  it("reads TSX like a parser: links, text, regular expressions and templates are not comments", () => {
    const source = "const a = <p>https://x.y {/* yes */}</p>; const r = /\\/\\/x/; const t = `// ${1 /* in */}`;";
    expect(texts("a.tsx", source)).toEqual(["/* yes */", "/* in */"]);
  });

  it("lets compiler directives through", () => {
    expect(texts("a.ts", '/// <reference types="vite/client" />\n// @ts-expect-error\nlet a: 1 = 2;\n// why')).toEqual([
      "// why",
    ]);
  });

  it("finds CSS comments outside strings", () => {
    expect(texts("a.css", 'a::after { content: "/* no */"; } /* yes */')).toEqual(["/* yes */"]);
  });

  it("removes a comment with its line, and leaves the code around it as it was", () => {
    const strip = (file: string, source: string) => withoutComments(source, commentsIn(file, source, parseSync));
    expect(strip("a.rs", "//! crate\n\n// a\nfn a() {\n    // b\n\n    b(/* c */ 1); // d\n}\n")).toBe(
      "fn a() {\n    b(1);\n}\n",
    );
    expect(strip("a.ts", "let a = 1;\n\n/** b */\nlet b = 2;\n\n// c\n\nlet c = 3;\n")).toBe(
      "let a = 1;\n\nlet b = 2;\n\nlet c = 3;\n",
    );
    expect(strip("a.tsx", "const a = (\n  <p>\n    {/* b */}\n    <b>{c /* d */}</b>\n  </p>\n);\nfunction e() {/* f */}\n")).toBe(
      "const a = (\n  <p>\n    <b>{c}</b>\n  </p>\n);\nfunction e() {}\n",
    );
  });
});
