import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(resolve(root, "app/package.json"));

const DIRECTIVE =
  /^(?:\/\/\/\s*<reference\s|\/\/\s*@ts-(?:expect-error|nocheck)\b|\/\/\s*@vitest-environment\b|\/\*\s*@vite-ignore\s*\*\/|\/\*\s*[@#]__PURE__\s*\*\/)/;
const CLAP_DERIVE = /#\[derive\([^\]]*\b(?:Parser|Args|Subcommand|ValueEnum)\b/;
const SOURCE = ["*.rs", "*.ts", "*.tsx", "*.js", "*.mjs", "*.css", "*.udl"];

export function rustComments(source) {
  const found = [];
  const rawString = /(?:b|c)?r(#*)"/y;
  const charLiteral = /b?'(?:\\(?:u\{[^}]*\}|x[0-9a-fA-F]{2}|.)|[^\\'])'/suy;
  const word = /[A-Za-z_][A-Za-z0-9_]*/y;
  const match = (pattern, at) => {
    pattern.lastIndex = at;
    return pattern.exec(source);
  };
  let i = 0;
  while (i < source.length) {
    if (source.startsWith("//", i)) {
      const newline = source.indexOf("\n", i);
      const end = newline < 0 ? source.length : newline;
      found.push({ start: i, text: source.slice(i, end) });
      i = end;
      continue;
    }
    if (source.startsWith("/*", i)) {
      const start = i;
      let depth = 0;
      do {
        if (source.startsWith("/*", i)) {
          depth += 1;
          i += 2;
        } else if (source.startsWith("*/", i)) {
          depth -= 1;
          i += 2;
        } else i += 1;
      } while (depth > 0 && i < source.length);
      found.push({ start, text: source.slice(start, i) });
      continue;
    }
    const raw = match(rawString, i);
    if (raw) {
      const close = source.indexOf(`"${raw[1]}`, i + raw[0].length);
      i = close < 0 ? source.length : close + 1 + raw[1].length;
      continue;
    }
    if (source[i] === '"') {
      i += 1;
      while (i < source.length && source[i] !== '"') i += source[i] === "\\" ? 2 : 1;
      i += 1;
      continue;
    }
    const skipped = match(charLiteral, i) ?? match(word, i);
    i += skipped ? skipped[0].length : 1;
  }
  return found;
}

export function cssComments(source) {
  const token = /"(?:\\[\s\S]|[^"\\])*"|'(?:\\[\s\S]|[^'\\])*'|\/\*[\s\S]*?\*\//g;
  return [...source.matchAll(token)]
    .filter(([text]) => text.startsWith("/*"))
    .map((found) => ({ start: found.index, text: found[0] }));
}

export function scriptComments(file, source, parseSync) {
  const { comments, errors } = parseSync(file, source);
  if (errors.length > 0) throw new Error(`${file}: ${errors[0].message}`);
  return comments.map(({ start, end }) => ({ start, text: source.slice(start, end) }));
}

export function commentsIn(file, source, parseSync) {
  const helpText = file.endsWith(".rs") && CLAP_DERIVE.test(source);
  const all = /\.(?:rs|udl)$/.test(file)
    ? rustComments(source)
    : file.endsWith(".css")
      ? cssComments(source)
      : scriptComments(file, source, parseSync);
  return all.filter(({ text }) => !DIRECTIVE.test(text) && !(helpText && /^\/\/\/(?!\/)/.test(text)));
}

export function withoutComments(source, comments) {
  let out = "";
  let from = 0;
  for (let { start, text } of comments) {
    let end = start + text.length;
    const jsx = /\{\s*$/.exec(source.slice(from, start));
    const close = /^\s*\}/.exec(source.slice(end));
    if (text.startsWith("/*") && jsx && close && /(?:>|\}|\n)\s*$/.test(out + source.slice(from, start - jsx[0].length))) {
      const before = source.slice(0, start - jsx[0].length).trimEnd();
      if (/(?:>|\})$/.test(before) && !/=>$/.test(before)) {
        start -= jsx[0].length;
        end += close[0].length;
      }
    }
    out += source.slice(from, start);
    from = end;
    const lineStart = out.lastIndexOf("\n") + 1;
    const rest = /^[ \t]*(?:\r?\n|$)/.exec(source.slice(from));
    if (out.slice(lineStart).trim() === "" && rest) {
      out = out.slice(0, lineStart);
      from += rest[0].length;
      const blank = /^(?:[ \t]*\r?\n)+/.exec(source.slice(from));
      if (blank && (out === "" || /(?:\n[ \t]*|[{([][ \t]*)\n$/.test(out))) from += blank[0].length;
    } else if (rest || /^[)\]},;]/.test(source.slice(from).trimStart())) out = out.replace(/[ \t]+$/, "");
    else if (/[\s([{]$/.test(out)) from += /^[ \t]*/.exec(source.slice(from))[0].length;
  }
  return out + source.slice(from);
}

async function main() {
  const fix = process.argv.includes("--fix");
  const { parseSync } = await import(pathToFileURL(require.resolve("vite")).href);
  const listed = execFileSync(
    "git",
    ["ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", ...SOURCE],
    { cwd: root, encoding: "utf8", maxBuffer: 1 << 26 },
  );
  const files = [...new Set(listed.split("\0"))].filter((file) => file && existsSync(resolve(root, file))).sort();
  let total = 0;
  for (const file of files) {
    const source = readFileSync(resolve(root, file), "utf8");
    const comments = commentsIn(file, source, parseSync);
    total += comments.length;
    if (fix && comments.length > 0) writeFileSync(resolve(root, file), withoutComments(source, comments));
    if (fix) continue;
    for (const { start, text } of comments) {
      const line = source.slice(0, start).split("\n").length;
      console.error(`${file}:${line}  ${text.split("\n")[0].slice(0, 100)}`);
    }
  }
  if (fix) console.log(`Removed ${total} comments.`);
  else if (total > 0) {
    console.error(`\n${total} comments. Comments are not allowed: say it in a name, a type or a test.`);
    console.error("node scripts/check-comments.mjs --fix removes them.");
    process.exit(1);
  } else console.log(`No comments in ${files.length} files.`);
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main();
