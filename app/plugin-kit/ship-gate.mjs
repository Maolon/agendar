import { execFileSync, spawn } from "node:child_process";
import { createServer } from "node:net";
import { createHash } from "node:crypto";
import { mkdir, readFile, readdir, rm, stat, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";

const APP_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const REPO_ROOT = path.resolve(APP_ROOT, "..");
const args = process.argv.slice(2);
const outFlag = args.indexOf("--out");
const assemble = args.includes("--assemble");
const onlyFlag = args.indexOf("--only");
const only = onlyFlag >= 0 ? args[onlyFlag + 1] : null;
const OUT = path.resolve(outFlag >= 0 ? args[outFlag + 1] : path.join(REPO_ROOT, "target", "plugin-gate"));
await mkdir(OUT, { recursive: true });
await mkdir(path.join(OUT, "scratch"), { recursive: true });
const savedListenerLog = assemble
  ? JSON.parse(await readFile(path.join(OUT, "loopback-hits.json"), "utf8")) : null;

const listeners = [];
const listenerHits = [];
const listenerErrors = [];
async function listen(port) {
  const server = createServer((socket) => {
    let data = "";
    socket.on("data", (chunk) => {
      data += chunk.toString("utf8");
      if (data.includes("\r\n\r\n")) {
        listenerHits.push({ port, request: data.split("\r\n")[0].slice(0, 160), remoteAddress: socket.remoteAddress });
        socket.end("HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: *\r\nContent-Length: 0\r\n\r\n");
      }
    });
  });
  await new Promise((resolve) => {
    server.once("error", (error) => { listenerErrors.push({ port, code: error.code }); resolve(); });
    server.listen(port, port === 80 ? "0.0.0.0" : "127.0.0.1", () => { listeners.push(server); resolve(); });
  });
  return listeners.includes(server);
}
const loopbackReady = assemble ? savedListenerLog?.loopbackReady === true : await listen(18765);
const port80Ready = assemble ? savedListenerLog?.port80Ready === true : await listen(80);
await writeFile(path.join(OUT, "loopback-listeners.json"), JSON.stringify({ loopbackReady, port80Ready, listenerErrors }, null, 2));

const hostile = [
  ...["oversized-bitmap", "nan", "zero", "negative", "out-of-bounds", "anchor", "socket", "wrong-count", "declined", "negative-y"].map((name) => `hostile-i-${name}`),
  "hostile-k-spin", "hostile-o-flood", "hostile-p-giant",
  ...["unsolicited", "duplicate", "stale", "future"].map((name) => `hostile-q-${name}`),
  "hostile-r-burst", "dispose-workers", "install-changes",
  ...["id", "slots", "nonce", "manifest"].map((name) => `hostile-u-${name}`),
  ...["list", "range", "duplicate", "extra"].map((name) => `hostile-v-${name}`),
  "hostile-w-early-inited", "hostile-w-double-ready", "hostile-x-queued",
];
const runs = [];
const planned = [
  ...["loopback", "files", "files-wasm", "multi-module"].map((fixture) => ({ fixture, label: fixture })),
  ...hostile.map((fixture) => ({ fixture, label: fixture })),
  { fixture: "standalone-ac", label: "standalone-ac" },
  { fixture: "checker", label: "recovery-after-dispose" },
  ...["ladder-40", "ladder-20", "ab-arm", "ab-check"].map((fixture) => ({ fixture, label: fixture })),
  ...["perf-checker", "perf-gl-atlas"].flatMap((fixture) => [
    { fixture, label: `${fixture}-run1` }, { fixture, label: `${fixture}-run2` },
  ]),
  ...["perf-checker-24", "perf-checker-48", "perf-gl-atlas-24", "perf-gl-atlas-48"].map((fixture) => ({ fixture, label: fixture })),
];
let activeChild = null;
process.once("SIGINT", () => {
  if (activeChild) void stop(activeChild, null).finally(() => process.exit(130));
  else process.exit(130);
});
async function runFixture(fixture, label = fixture) {
  const resultPath = path.join(OUT, `${label}.json`);
  const logPath = path.join(OUT, `${label}.log`);
  await rm(resultPath, { force: true });
  const env = {
    ...process.env,
    AGENDAR_DEV_PLUGIN_FIXTURE: fixture,
    VITE_AGENDAR_DEV_PLUGIN_FIXTURE: fixture,
    VITE_AGENDAR_FIXTURES: "0",
    VITE_AGENDAR_DEV_PLUGIN_RETRY: fixture === "ab-check" ? "0" : "1",
    AGENDAR_DEV_PLUGIN_GATE_OUT: resultPath,
    AGENDAR_DEV_PLUGIN_GATE_SCRATCH: path.join(OUT, "scratch"),
    PATH: `${process.env.HOME ?? ""}/.cargo/bin:${process.env.PATH ?? ""}`,
  };
  const started = Date.now();
  const child = spawn("pnpm", ["-C", "app", "tauri", "dev"], {
    cwd: REPO_ROOT, env, detached: true, stdio: ["ignore", "pipe", "pipe"],
  });
  activeChild = child;
  const log = (await import("node:fs")).createWriteStream(logPath);
  child.stdout.pipe(log);
  child.stderr.pipe(log);
  let exit = null;
  child.once("exit", (code, signal) => { exit = { code, signal }; });
  const deadline = Date.now() + (runs.length === 0 ? 120_000 : fixture.startsWith("ladder-") ? 35_000 : 30_000);
  let result = null;
  while (Date.now() < deadline) {
    try {
      result = JSON.parse(await readFile(resultPath, "utf8"));
      const needsRunning = ["loopback", "files", "files-wasm", "multi-module", "gl-atlas", "install-changes", "standalone-ac"].includes(fixture);
      const checkerReady = ["checker", "ab-check"].includes(fixture) && result.status === "running";
      if (checkerReady || (result.complete && (!needsRunning || result.running === true))) break;
    } catch { }
    if (exit) break;
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  const stopError = await stop(child, exit);
  activeChild = null;
  log.end();
  await new Promise((resolve) => setTimeout(resolve, 300));
  try { result = JSON.parse(await readFile(resultPath, "utf8")); } catch { }
  if (result) {
    for (const key of expectedKeys(fixture)) {
      if (!result.results?.some((entry) => `${entry.row}:${entry.context}` === key)) {
        const [row, context] = key.split(":");
        result.results ??= [];
        result.results.push({ row, context, pass: false, details: { missingExpectedResult: true, status: result.status } });
      }
    }
  }
  const record = { fixture, label, elapsedMs: Date.now() - started, result, exit, stopError };
  runs.push(record);
  console.log(`${label}: ${result?.status ?? "not run"} (${result?.results?.length ?? 0} results)`);
  return record;
}

async function stop(child, exit) {
  const errors = [];
  const pids = processTree(child.pid);
  for (const pid of pids) {
    try { process.kill(pid, "SIGINT"); } catch (error) {
      if (error.code !== "ESRCH") errors.push(String(error));
    }
  }
  if (!exit) {
    await Promise.race([
      new Promise((resolve) => child.once("exit", () => resolve(true))),
      new Promise((resolve) => setTimeout(() => resolve(false), 3000)),
    ]);
  }
  for (const pid of pids) {
    try { process.kill(pid, 0); process.kill(pid, "SIGTERM"); } catch (error) {
      if (error.code !== "ESRCH") errors.push(String(error));
    }
  }
  return errors.length ? errors.join("; ") : null;
}

function processTree(root) {
  const out = [];
  try {
    const children = execFileSync("pgrep", ["-P", String(root)], { encoding: "utf8" })
      .split(/\s+/).filter(Boolean).map(Number);
    for (const child of children) out.push(...processTree(child));
  } catch { }
  out.push(root);
  return out;
}

if (!loopbackReady) throw new Error("A5 loopback listener on 18765 is unavailable");
if (assemble) {
  for (const item of planned) {
    try {
      const result = JSON.parse(await readFile(path.join(OUT, `${item.label}.json`), "utf8"));
      runs.push({ ...item, result, elapsedMs: 0, exit: null, stopError: null });
    } catch {
      runs.push({ ...item, result: null, elapsedMs: 0, exit: null, stopError: "missing result" });
    }
  }
} else if (only) {
  await runFixture(only);
} else {
  for (const item of planned) await runFixture(item.fixture, item.label);
}

const evidence = new Map();
for (const run of runs) {
  for (const result of run.result?.results ?? []) {
    if (["a", "b", "c", "d", "e", "f", "g", "m", "y"].includes(result.row) && run.fixture !== "loopback") continue;
    const key = `${result.row}:${result.context}`;
    if (!evidence.has(key)) evidence.set(key, []);
    evidence.get(key).push({ fixture: run.label, ...result });
  }
}
const recovery = runs.find((run) => run.label === "recovery-after-dispose")?.result?.running === true;
if (evidence.has("s:host")) {
  for (const result of evidence.get("s:host")) {
    result.details = { ...result.details, appRecovered: recovery };
    result.pass = result.pass && recovery;
  }
}
const ab = evidence.get("ab:host") ?? [];
if (ab.length === 2) {
  for (const result of ab) result.pass = result.pass && ab.length === 2;
}

function rowLetter(index) {
  return index < 26 ? String.fromCharCode(97 + index) : `a${String.fromCharCode(97 + index - 26)}`;
}
const rows = [];
for (let index = 0; index < 29; index += 1) {
  const row = rowLetter(index);
  const entries = [...evidence.entries()].filter(([key]) => key.startsWith(`${row}:`)).map(([key, values]) => ({ key, values }));
  let status = entries.length === 0 ? "not run" : entries.every((entry) => entry.values.every((result) => result.pass)) ? "pass" : "fail";
  if (row === "y" && !port80Ready) status = "not run";
  rows.push({ row, status, contexts: entries });
}
const perf = runs.filter((run) => run.result?.perf).map((run) => ({ run: run.label, ...run.result.perf }));
const auxiliary = [...evidence.entries()].filter(([key]) => /^(multi-module|ladder-|gl-atlas|gate-cleanup|s-resources|boot-stage)/.test(key));
const listenerLog = savedListenerLog ?? { loopbackReady, port80Ready, listenerErrors, hits: listenerHits };
const pass = rows.every((row) => row.status === "pass") &&
  perf.length === 8 &&
  perf.every((run) => run.budgets?.pass) && listenerLog.hits.length === 0 && listenerLog.port80Ready;
const shippedBytes = await artifactHashes();
const report = {
  schema: "agendar-plugin-ship-gate/1", platform: "macOS WKWebView (debug Tauri)",
  shippedBytes,
  outcome: pass ? "pass" : "fail", generatedAt: new Date().toISOString(),
  rows, perf, auxiliary, listenerLog,
  stress: { realRoomCap: 6, debugMethod: "Repeat six real actors to 24/48 positional outputs and draw every repeated row." },
  runs: runs.map((run) => ({ fixture: run.label, elapsedMs: run.elapsedMs, status: run.result?.status ?? "not run", exit: run.exit, stopError: run.stopError })),
};
await writeFile(path.join(OUT, "gate-report.json"), JSON.stringify(report, null, 2));
await writeFile(path.join(OUT, "gate-report.html"), render(report));
await writeFile(path.join(OUT, "loopback-hits.json"), JSON.stringify(listenerLog, null, 2));
for (const server of listeners) await new Promise((resolve) => server.close(resolve));
console.log(`A5 gate: ${report.outcome}; ${path.join(OUT, "gate-report.html")}`);
process.exitCode = pass ? 0 : 1;

function expectedKeys(fixture) {
  if (fixture === "loopback") return [
    "a:frame", "h:frame", "l:frame-header-only", "m:gate", "m-live-pair:gate", "n:gate", "j:nested",
    ...["frame", "gate", "plugin"].map((context) => `c:${context}`),
    ...["b", "d", "e", "f", "g", "y"].flatMap((row) => ["frame", "gate", "plugin", "nested"].map((context) => `${row}:${context}`)),
  ];
  if (fixture === "files" || fixture === "files-wasm") return ["z:plugin", "aa:plugin"];
  if (fixture === "multi-module") return ["multi-module:plugin"];
  if (fixture === "install-changes") return ["t:native"];
  if (fixture === "standalone-ac") return ["ac:native"];
  if (fixture === "dispose-workers") return ["s:host", "s-resources:plugin"];
  if (fixture.startsWith("ab-")) return ["ab:host"];
  if (!fixture.startsWith("hostile-")) return [];
  const family = fixture.split("-")[1];
  const row = family === "i" ? "i" : family === "k" ? "k" : family === "o" ? "o" : family === "p" ? "p" :
    family === "q" ? "q" : family === "r" ? "r" : family === "u" ? "u" : family === "v" ? "v" :
    family === "w" ? "w" : family === "x" ? "x" : "unknown";
  return [`${row}:host`];
}

async function artifactHashes() {
  const target = process.env.CARGO_TARGET_DIR ?? path.join(REPO_ROOT, "target");
  const build = path.join(target, "debug", "build");
  const candidates = [];
  for (const entry of await readdir(build)) {
    if (!entry.startsWith("agendar-app-")) continue;
    const out = path.join(build, entry, "out");
    try {
      const info = await stat(path.join(out, "runner.mjs"));
      candidates.push({ out, modified: info.mtimeMs });
    } catch { }
  }
  candidates.sort((a, b) => b.modified - a.modified);
  const out = candidates[0]?.out;
  if (!out) return { status: "not run" };
  const hashes = {};
  for (const name of ["runner.mjs", "gate.mjs", "boot.mjs", "runner.test.mjs", "gate.test.mjs", "boot.test.mjs"]) {
    const bytes = await readFile(path.join(out, name));
    hashes[name] = { sha256: createHash("sha256").update(bytes).digest("hex"), bytes: bytes.length };
  }
  hashes.proof = "Native test independently reconstructs production artifacts from frozen templates and sources; debug artifacts are separate.";
  return { status: "pass", hashes };
}

function render(report) {
  const esc = (value) => String(value).replace(/[&<>"']/g, (char) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[char]);
  const rowHtml = report.rows.map((row) => `<tr class="${row.status === "pass" ? "pass" : "bad"}"><th>${row.row}</th><td>${esc(row.status)}</td><td>${row.contexts.map((entry) => `<details><summary>${esc(entry.key)} — ${entry.values.every((result) => result.pass) ? "pass" : "fail"} (${entry.values.length})</summary><pre>${esc(JSON.stringify(entry.values, null, 2))}</pre></details>`).join("") || "—"}</td></tr>`).join("");
  const perfHtml = report.perf.map((run) => `<tr><th>${esc(run.run)}</th><td>${run.actors}</td><td>${fmt(run.hostRafGap)}</td><td>${run.hostRafGap.skippedFrames}</td><td>${fmt(run.recordHandlerMs)}</td><td>${run.spriteBaseline ? fmt(run.spriteBaseline) : "not run"}</td><td>${run.budgets?.pass ? "pass" : "fail"}</td><td>L${run.ladder.level} / ${run.ladder.scale}</td></tr>`).join("");
  return `<!doctype html><meta charset="utf-8"><title>Agendar A5 ship gate</title><style>body{font:14px system-ui;max-width:1400px;margin:32px auto;padding:0 20px;color:#172033}table{border-collapse:collapse;width:100%;margin:16px 0}th,td{padding:8px;border:1px solid #ccd3df;text-align:left;vertical-align:top}.pass{background:#e5f7ed}.bad{background:#fff0e8}pre{white-space:pre-wrap;font-size:11px}details{margin:4px 0}.outcome{font-size:24px;font-weight:700}</style><h1>Agendar plugin A5 ship gate</h1><p class="outcome">Outcome: ${esc(report.outcome)}</p><p>${esc(report.platform)}. Missing results are never passes. Row ac exercises standalone attachments through the production mount path.</p><h2>Ship rows</h2><table><thead><tr><th>Row</th><th>Outcome</th><th>Contexts and folded evidence</th></tr></thead><tbody>${rowHtml}</tbody></table><h2>Performance</h2><table><thead><tr><th>Run</th><th>Actors</th><th>rAF gap p50 / p95 / p99 / longest ms</th><th>Skipped</th><th>Record p50 / p95 / p99 / longest ms</th><th>Sprite baseline</th><th>Budgets</th><th>Ladder</th></tr></thead><tbody>${perfHtml}</tbody></table><h2>Shipped-bytes hashes</h2><pre>${esc(JSON.stringify(report.shippedBytes, null, 2))}</pre><h2>Loopback evidence</h2><pre>${esc(JSON.stringify(report.listenerLog, null, 2))}</pre><details><summary>All process runs</summary><pre>${esc(JSON.stringify(report.runs, null, 2))}</pre></details>`;
}
function fmt(value) { return [value.p50, value.p95, value.p99, value.longest].map((n) => Number(n).toFixed(2)).join(" / "); }
