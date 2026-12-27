import { writeFile } from "node:fs/promises";
import path from "node:path";
import { APP_ONLY_FIXTURES, FIXTURE_NAMES } from "./fixtures/index.mjs";
import { compileWebkit, runConformance, UsageError } from "./runner.mjs";

const USAGE = `Agendar plugin conformance kit 1.1.0

Usage:
  agendar-plugin-check <plugin-directory> [options]
  agendar-plugin-check --fixture <name> [options]
  agendar-plugin-check --all-fixtures [options]

Options:
  --actors <0..64>       Actor count (default: 6)
  --stage <scale>       Studio stage scale (default: 0.78125)
  --dpr <1..3>          Device pixel ratio (default: 1)
  --css-width <px>      Host viewport width (default: fixture-specific)
  --css-height <px>     Host viewport height (default: fixture-specific)
  --duration <ms>       Running measurement duration (default: fixture-specific)
  --frames <file>       Per-frame .csv or .json rows (single run only)
  --raf <file.csv>      Per-sample host rAF timestamps and gaps
  --sprite-only        Measure the same host paint loop without mounting a plugin
  --report <file>       Also write the structured JSON report
  --list-fixtures      List first-party fixture names
  --version            Print the kit version
  --help               Show this help

Exit codes: 0 pass, 1 conformance failure, 2 usage/environment error.
App-only fixtures: ${APP_ONLY_FIXTURES.join(", ")} (use ship-gate.mjs).`;

async function main(argv) {
  const options = parse(argv);
  if (options.help) return { output: USAGE, code: 0 };
  if (options.version) return { output: "1.1.0", code: 0 };
  if (options.listFixtures) return { output: FIXTURE_NAMES.join("\n"), code: 0 };
  if (APP_ONLY_FIXTURES.includes(options.fixture)) throw new UsageError(`${options.fixture} needs the real app; run it through ship-gate.mjs.`);
  const compiler = await compileWebkit();
  try {
    if (options.allFixtures) {
      const reports = [];
      for (const fixture of FIXTURE_NAMES) {
        const report = await runConformance({ ...options, fixture, directory: null, webkitBinary: compiler.binary, webkitBundle: compiler.bundle, webkitBinaryBytes: compiler.bytes });
        reports.push(report);
        process.stderr.write(`${fixture}: ${report.outcome} (actual ${report.actual.outcome}${report.actual.code === null ? "" : ` code ${report.actual.code}`})\n`);
      }
      const aggregate = {
        schema: "agendar-plugin-conformance-suite/1",
        outcome: reports.every((report) => report.outcome === "pass") ? "pass" : "fail",
        fixtures: reports,
        covered: reports.length,
        engine: "native headless WKWebView",
      };
      if (options.report) await writeFile(options.report, `${JSON.stringify(aggregate, null, 2)}\n`);
      return { output: JSON.stringify(aggregate, null, 2), code: aggregate.outcome === "pass" ? 0 : 1 };
    }
    const report = await runConformance({ ...options, webkitBinary: compiler.binary, webkitBundle: compiler.bundle, webkitBinaryBytes: compiler.bytes });
    if (options.report) await writeFile(options.report, `${JSON.stringify(report, null, 2)}\n`);
    return { output: JSON.stringify(report, null, 2), code: report.outcome === "pass" ? 0 : 1 };
  } finally {
    await compiler.cleanup();
  }
}

function parse(argv) {
  const out = { directory: null, fixture: null, allFixtures: false, actors: undefined, stage: undefined, dpr: undefined, cssW: undefined, cssH: undefined, durationMs: undefined, frames: null, raf: null, spriteOnly: false, report: null };
  const positional = [];
  for (let index = 0; index < argv.length; index += 1) {
    const argument = argv[index];
    if (argument === "--help" || argument === "-h") out.help = true;
    else if (argument === "--version") out.version = true;
    else if (argument === "--all-fixtures") out.allFixtures = true;
    else if (argument === "--list-fixtures") out.listFixtures = true;
    else if (argument === "--fixture") out.fixture = required(argv, ++index, "--fixture");
    else if (argument === "--actors") out.actors = integer(required(argv, ++index, "--actors"), 0, 64, "--actors");
    else if (argument === "--stage") out.stage = decimal(required(argv, ++index, "--stage"), 0.05, 4, "--stage");
    else if (argument === "--dpr") out.dpr = decimal(required(argv, ++index, "--dpr"), 1, 3, "--dpr");
    else if (argument === "--css-width") out.cssW = integer(required(argv, ++index, "--css-width"), 1, 8192, "--css-width");
    else if (argument === "--css-height") out.cssH = integer(required(argv, ++index, "--css-height"), 1, 8192, "--css-height");
    else if (argument === "--duration") out.durationMs = integer(required(argv, ++index, "--duration"), 500, 60_000, "--duration");
    else if (argument === "--frames") out.frames = path.resolve(required(argv, ++index, "--frames"));
    else if (argument === "--raf") out.raf = path.resolve(required(argv, ++index, "--raf"));
    else if (argument === "--sprite-only") out.spriteOnly = true;
    else if (argument === "--report") out.report = path.resolve(required(argv, ++index, "--report"));
    else if (argument.startsWith("-")) throw new UsageError(`Unknown option: ${argument}`);
    else positional.push(argument);
  }
  if (out.help || out.version || out.listFixtures) return out;
  const modes = Number(Boolean(out.allFixtures)) + Number(Boolean(out.fixture)) + Number(positional.length > 0);
  if (modes !== 1 || positional.length > 1) throw new UsageError("Choose exactly one plugin directory, --fixture, or --all-fixtures.");
  if (out.allFixtures && (out.frames || out.raf)) throw new UsageError("--frames and --raf are available only for a single fixture or plugin run.");
  if (out.allFixtures && out.spriteOnly) throw new UsageError("--sprite-only is available only for a single fixture or plugin run.");
  if (!out.allFixtures && !out.fixture) out.directory = path.resolve(positional[0]);
  if (out.frames && ![".csv", ".json"].includes(path.extname(out.frames))) throw new UsageError("--frames requires a .csv or .json file.");
  if (out.raf && path.extname(out.raf) !== ".csv") throw new UsageError("--raf requires a .csv file.");
  return out;
}

function required(argv, index, flag) {
  if (index >= argv.length || argv[index].startsWith("--")) throw new UsageError(`${flag} requires a value.`);
  return argv[index];
}
function integer(value, min, max, flag) {
  const number = Number(value);
  if (!Number.isSafeInteger(number) || number < min || number > max) throw new UsageError(`${flag} must be an integer from ${min} to ${max}.`);
  return number;
}
function decimal(value, min, max, flag) {
  const number = Number(value);
  if (!Number.isFinite(number) || number < min || number > max) throw new UsageError(`${flag} must be a number from ${min} to ${max}.`);
  return number;
}

try {
  const result = await main(process.argv.slice(2));
  process.stdout.write(`${result.output}\n`);
  process.exitCode = result.code;
} catch (error) {
  const known = error instanceof UsageError;
  process.stderr.write(`plugin-kit: ${known ? error.message : `environment failure: ${error.message}`}\n`);
  if (known) process.stderr.write("Run with --help for usage.\n");
  process.exitCode = 2;
}
