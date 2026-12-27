export type MdInline =
  | { kind: "text"; text: string }
  | { kind: "code"; text: string }
  | { kind: "strong" | "em" | "del"; children: MdInline[] }
  | { kind: "link"; href: string; children: MdInline[] }
  | { kind: "app"; href: string; children: MdInline[] }
  | { kind: "image"; alt: string; href: string | null }
  | { kind: "asset"; alt: string; name: string };

export interface MdListItem {
  text: string;
  line: number;
  children: MdBlock[];
  checked?: boolean;
}

export type MdAlign = "left" | "center" | "right" | null;
export type MdLevel = 1 | 2 | 3 | 4 | 5 | 6;

export type MdBlock =
  | { kind: "p"; line: number; text: string }
  | { kind: "h"; line: number; level: MdLevel; text: string }
  | { kind: "ul"; line: number; items: MdListItem[] }
  | { kind: "ol"; line: number; start: number; items: MdListItem[] }
  | { kind: "quote"; line: number; blocks: MdBlock[] }
  | { kind: "code"; line: number; lang: string; text: string }
  | { kind: "hr"; line: number }
  | { kind: "table"; line: number; headers: string[]; alignments: MdAlign[]; rows: string[][]; rowLines: number[] };

const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([\w+#.-]*)\s*$/;
const HEADING = /^ {0,3}(#{1,6})\s+(.*?)(?:\s+#+)?\s*$/;
const QUOTE = /^ {0,3}>\s?(.*)$/;
const RULE = /^ {0,3}([-*_])(?:\s*\1){2,}\s*$/;
const TASK = /^\[([ xX])\](?:\s+|$)/;
const DELIM_CELL = /^\s*(:?)-+(:?)\s*$/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;

interface Item {
  indent: number;
  ordered: boolean;
  start: number;
  text: string;
}

function indentOf(line: string): number {
  let width = 0;
  for (const char of line) {
    if (char === " ") width += 1;
    else if (char === "\t") width += 4;
    else break;
  }
  return width;
}

function listItem(line: string): Item | null {
  const match = ITEM.exec(line);
  if (!match) return null;
  const marker = match[2]!;
  const ordered = /\d/.test(marker);
  return {
    indent: indentOf(match[1]!),
    ordered,
    start: ordered ? Number.parseInt(marker, 10) : 1,
    text: match[3]!,
  };
}

function isBlank(line: string): boolean {
  return line.trim() === "";
}

function startsBlock(line: string): boolean {
  return FENCE.test(line) || HEADING.test(line) || QUOTE.test(line) || RULE.test(line) || listItem(line) !== null;
}

function dedent(lines: string[], by: number): string[] {
  return lines.map((line) => {
    let cut = 0;
    while (cut < by && cut < line.length && line[cut] === " ") cut += 1;
    return line.slice(cut);
  });
}

function splitRow(line: string): string[] {
  let row = line.trim();
  if (row.startsWith("|")) row = row.slice(1);
  if (row.endsWith("|") && !row.endsWith("\\|")) row = row.slice(0, -1);
  const cells: string[] = [];
  let cell = "";
  for (let index = 0; index < row.length; index += 1) {
    const char = row[index]!;
    if (char === "\\" && row[index + 1] === "|") {
      cell += "|";
      index += 1;
    } else if (char === "|") {
      cells.push(cell.trim());
      cell = "";
    } else cell += char;
  }
  cells.push(cell.trim());
  return cells;
}

function delimiterRow(line: string): MdAlign[] | null {
  if (!line.includes("|") && !line.includes("-")) return null;
  const cells = splitRow(line);
  const aligns: MdAlign[] = [];
  for (const cell of cells) {
    const match = DELIM_CELL.exec(cell);
    if (!match) return null;
    aligns.push(match[1] && match[2] ? "center" : match[2] ? "right" : match[1] ? "left" : null);
  }
  return aligns;
}

function tableAt(lines: string[], at: number): MdAlign[] | null {
  const head = lines[at];
  const delim = lines[at + 1];
  if (head === undefined || delim === undefined || !head.includes("|") || !delim.includes("|")) return null;
  if (indentOf(head) > 3 || startsBlock(head)) return null;
  const aligns = delimiterRow(delim);
  return aligns && aligns.length === splitRow(head).length ? aligns : null;
}

function taskOf(text: string): { text: string; checked?: boolean } {
  const match = TASK.exec(text);
  if (!match) return { text };
  return { text: text.slice(match[0].length), checked: match[1] !== " " };
}

export function parseMarkdown(source: string): MdBlock[] {
  const lines = source.replace(/\r\n?/g, "\n").split("\n");
  return parseBlocks(lines, lines.map((_, index) => index + 1));
}

function parseBlocks(lines: string[], nos: number[]): MdBlock[] {
  const blocks: MdBlock[] = [];
  let at = 0;
  while (at < lines.length) {
    const line = lines[at]!;
    const no = nos[at] ?? 1;
    if (isBlank(line)) {
      at += 1;
      continue;
    }

    const fence = FENCE.exec(line);
    if (fence) {
      const mark = fence[1]!;
      const body: string[] = [];
      at += 1;
      while (at < lines.length && !lines[at]!.trim().startsWith(mark[0]!.repeat(mark.length))) {
        body.push(lines[at]!);
        at += 1;
      }
      at += 1;
      blocks.push({ kind: "code", line: no, lang: fence[2] ?? "", text: body.join("\n") });
      continue;
    }

    const heading = HEADING.exec(line);
    if (heading) {
      blocks.push({ kind: "h", line: no, level: heading[1]!.length as MdLevel, text: heading[2]! });
      at += 1;
      continue;
    }

    if (RULE.test(line)) {
      blocks.push({ kind: "hr", line: no });
      at += 1;
      continue;
    }

    if (QUOTE.test(line)) {
      const body: string[] = [];
      const bodyNos: number[] = [];
      while (at < lines.length && QUOTE.test(lines[at]!)) {
        body.push(QUOTE.exec(lines[at]!)![1]!);
        bodyNos.push(nos[at]!);
        at += 1;
      }
      blocks.push({ kind: "quote", line: no, blocks: parseBlocks(body, bodyNos) });
      continue;
    }

    const first = listItem(line);
    if (first) {
      at = parseList(lines, nos, at, first, blocks);
      continue;
    }

    const aligns = tableAt(lines, at);
    if (aligns) {
      const width = aligns.length;
      const fit = (cells: string[]) => Array.from({ length: width }, (_, column) => cells[column] ?? "");
      const headers = fit(splitRow(line));
      const rows: string[][] = [];
      const rowLines: number[] = [];
      at += 2;
      while (at < lines.length && !isBlank(lines[at]!) && lines[at]!.includes("|") && !startsBlock(lines[at]!)) {
        rows.push(fit(splitRow(lines[at]!)));
        rowLines.push(nos[at]!);
        at += 1;
      }
      blocks.push({ kind: "table", line: no, headers, alignments: aligns, rows, rowLines });
      continue;
    }

    const text: string[] = [line.trim()];
    at += 1;
    while (at < lines.length && !isBlank(lines[at]!) && !startsBlock(lines[at]!) && !tableAt(lines, at)) {
      text.push(lines[at]!.trim());
      at += 1;
    }
    blocks.push({ kind: "p", line: no, text: text.join("\n") });
  }
  return blocks;
}

function parseList(lines: string[], nos: number[], at: number, first: Item, out: MdBlock[]): number {
  const items: MdListItem[] = [];
  const listLine = nos[at] ?? 1;
  let current: { line: number; text: string[]; nested: string[]; nestedNos: number[] } | null = null;
  const flush = () => {
    if (!current) return;
    const task = taskOf(current.text.join("\n"));
    items.push({ ...task, line: current.line, children: parseBlocks(current.nested, current.nestedNos) });
  };

  while (at < lines.length) {
    const line = lines[at]!;
    const item = listItem(line);

    if (isBlank(line)) {
      let next = at + 1;
      while (next < lines.length && isBlank(lines[next]!)) next += 1;
      const after = next < lines.length ? lines[next]! : undefined;
      const continues =
        after !== undefined &&
        (indentOf(after) > first.indent ||
          ((): boolean => {
            const nextItem = listItem(after);
            return nextItem !== null && nextItem.indent <= first.indent && nextItem.ordered === first.ordered;
          })());
      if (!continues) break;
      if (current && indentOf(after) > first.indent && !listItem(after)) {
        current.nested.push("");
        current.nestedNos.push(nos[at]!);
      }
      at = next;
      continue;
    }

    if (item && item.indent <= first.indent + 1) {
      if (item.ordered !== first.ordered) break;
      flush();
      current = { line: nos[at]!, text: [item.text], nested: [], nestedNos: [] };
      at += 1;
      continue;
    }

    if (indentOf(line) > first.indent && current) {
      const depth = Math.max(first.indent + 2, Math.min(indentOf(line), first.indent + 4));
      if (item || current.nested.length) {
        current.nested.push(...dedent([line], depth));
        current.nestedNos.push(nos[at]!);
      } else current.text.push(line.trim());
      at += 1;
      continue;
    }

    if (current && !startsBlock(line) && !current.nested.length) {
      current.text.push(line.trim());
      at += 1;
      continue;
    }
    break;
  }
  flush();
  out.push(
    first.ordered
      ? { kind: "ol", line: listLine, start: first.start, items }
      : { kind: "ul", line: listLine, items },
  );
  return at;
}

const WORD = /[\p{L}\p{N}_]/u;
const URL_CHAR = /[^\s<>"'`，。、；：！？（）「」『』【】《》]/u;

function isWord(char: string | undefined): boolean {
  return char !== undefined && WORD.test(char);
}

function isSpace(char: string | undefined): boolean {
  return char === undefined || /\s/.test(char);
}

export function safeHref(href: string): string | null {
  try {
    const url = new URL(href);
    return url.protocol === "https:" ? url.href : null;
  } catch {
    return null;
  }
}

function codeEnd(text: string, at: number): { end: number; inner: string } | null {
  let ticks = 0;
  while (text[at + ticks] === "`") ticks += 1;
  const fence = "`".repeat(ticks);
  let from = at + ticks;
  for (;;) {
    const close = text.indexOf(fence, from);
    if (close < 0) return null;
    let run = 0;
    while (text[close + run] === "`") run += 1;
    if (run === ticks) {
      let inner = text.slice(at + ticks, close);
      if (inner.length > 1 && inner.startsWith(" ") && inner.endsWith(" ") && inner.trim()) inner = inner.slice(1, -1);
      return { end: close + ticks, inner };
    }
    from = close + run;
  }
}

function findCloser(text: string, delim: string, from: number): number {
  const underscore = delim[0] === "_";
  let at = from;
  while (at < text.length) {
    if (text[at] === "`") {
      const code = codeEnd(text, at);
      if (code) {
        at = code.end;
        continue;
      }
    }
    if (text.startsWith(delim, at)) {
      const before = text[at - 1];
      const after = text[at + delim.length];
      const flanking = !isSpace(before) && at > from;
      const inRun = delim.length === 1 && (before === delim || after === delim);
      if (flanking && !inRun && (!underscore || !isWord(after))) return at;
    }
    at += 1;
  }
  return -1;
}

function bracketLink(text: string, at: number): { label: string; href: string; end: number } | null {
  let depth = 0;
  let close = -1;
  for (let index = at; index < text.length; index += 1) {
    const char = text[index];
    if (char === "\\") {
      index += 1;
      continue;
    }
    if (char === "[") depth += 1;
    else if (char === "]") {
      depth -= 1;
      if (depth === 0) {
        close = index;
        break;
      }
    }
  }
  if (close < 0 || text[close + 1] !== "(") return null;
  let end = -1;
  let parens = 0;
  for (let index = close + 2; index < text.length; index += 1) {
    const char = text[index];
    if (char === "(") parens += 1;
    else if (char === ")") {
      if (parens === 0) {
        end = index;
        break;
      }
      parens -= 1;
    } else if (char === "\n") break;
  }
  if (end < 0) return null;
  const href = text.slice(close + 2, end).trim();
  if (!href || /\s/.test(href)) return null;
  return { label: text.slice(at + 1, close), href, end: end + 1 };
}

function bareUrl(text: string, at: number): string | null {
  if (!text.startsWith("https://", at) || isWord(text[at - 1])) return null;
  let end = at + "https://".length;
  while (end < text.length && URL_CHAR.test(text[end]!)) end += 1;
  let url = text.slice(at, end);
  for (;;) {
    const tail = url.at(-1);
    if (tail && ".,;:!?".includes(tail)) url = url.slice(0, -1);
    else if (tail === ")" && (url.match(/\(/g)?.length ?? 0) < (url.match(/\)/g)?.length ?? 0)) url = url.slice(0, -1);
    else break;
  }
  return url.length > "https://".length ? url : null;
}

export function inlineText(nodes: MdInline[]): string {
  return nodes
    .map((node) =>
      node.kind === "text" || node.kind === "code"
        ? node.text
        : node.kind === "image" || node.kind === "asset"
          ? node.alt
          : inlineText(node.children),
    )
    .join("");
}

function plainLabel(label: string): string {
  return inlineText(parseInline(label));
}

export function parseInline(text: string): MdInline[] {
  const out: MdInline[] = [];
  let plain = "";
  const push = (node: MdInline) => {
    if (plain) out.push({ kind: "text", text: plain });
    plain = "";
    out.push(node);
  };

  let at = 0;
  while (at < text.length) {
    const char = text[at]!;

    if (char === "\\" && at + 1 < text.length && /[\\`*_~[\]()#>|!-]/.test(text[at + 1]!)) {
      plain += text[at + 1];
      at += 2;
      continue;
    }

    if (char === "`") {
      const code = codeEnd(text, at);
      if (code) {
        push({ kind: "code", text: code.inner });
        at = code.end;
        continue;
      }
      while (text[at] === "`") plain += text[at++];
      continue;
    }

    if (char === "!" && text[at + 1] === "[") {
      const image = bracketLink(text, at + 1);
      if (image) {
        const assetMatch = /^asset:([A-Za-z0-9._-]{1,80})$/.exec(image.href.trim());
        const assetName = assetMatch?.[1];
        if (assetName && !assetName.includes("..") && assetName !== ".") {
          push({ kind: "asset", alt: plainLabel(image.label), name: assetName });
        } else {
          push({ kind: "image", alt: plainLabel(image.label), href: safeHref(image.href) });
        }
        at = image.end;
        continue;
      }
    }

    if (char === "[") {
      const link = bracketLink(text, at);
      if (link) {
        if (link.href.startsWith("agendar://")) {
          push({ kind: "app", href: link.href, children: parseInline(link.label) });
          at = link.end;
          continue;
        }
        const href = safeHref(link.href);
        if (href) {
          push({ kind: "link", href, children: parseInline(link.label) });
          at = link.end;
          continue;
        }
      }
    }

    if (char === "h") {
      const url = bareUrl(text, at);
      if (url) {
        const href = safeHref(url);
        if (href) {
          push({ kind: "link", href, children: [{ kind: "text", text: url }] });
          at += url.length;
          continue;
        }
      }
    }

    const delim =
      text.startsWith("**", at) || text.startsWith("__", at)
        ? text.slice(at, at + 2)
        : text.startsWith("~~", at)
          ? "~~"
          : char === "*" || char === "_"
            ? char
            : null;
    if (delim) {
      const after = text[at + delim.length];
      const opens = !isSpace(after) && (delim[0] !== "_" || !isWord(text[at - 1]));
      if (opens) {
        const close = findCloser(text, delim, at + delim.length);
        if (close > 0) {
          const kind = delim === "~~" ? "del" : delim.length === 2 ? "strong" : "em";
          push({ kind, children: parseInline(text.slice(at + delim.length, close)) });
          at = close + delim.length;
          continue;
        }
      }
      plain += delim;
      at += delim.length;
      continue;
    }

    plain += char;
    at += 1;
  }
  if (plain) out.push({ kind: "text", text: plain });
  return out;
}
