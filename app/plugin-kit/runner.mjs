import { execFile, spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { mkdir, mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { fixtureDefinition } from "./fixtures/index.mjs";
import { materializeFixture } from "./fixtures/load.mjs";
import { verifyPluginDirectory } from "./verify.mjs";

const exec = promisify(execFile);
export const KIT_ROOT = path.dirname(fileURLToPath(import.meta.url));
const DEFAULT_STAGE = 1200 / 1536;

export class UsageError extends Error {}

export async function compileWebkit() {
  if (process.platform !== "darwin") throw new UsageError("The native WKWebView runner requires macOS with swiftc installed.");
  const temporary = await mkdtemp(path.join(tmpdir(), "agendar-plugin-webkit-"));
  const executableDirectory = path.join(temporary, "PluginKit.app/Contents/MacOS");
  const binary = path.join(executableDirectory, "plugin-kit-webkit");
  try {
    await mkdir(executableDirectory, { recursive: true });
    await writeFile(path.join(temporary, "PluginKit.app/Contents/Info.plist"), `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>plugin-kit-webkit</string>
<key>CFBundleIdentifier</key><string>app.agendar.plugin-kit.headless</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>1.1.0</string>
</dict></plist>`);
    await exec("swiftc", ["-O", "-swift-version", "5", path.join(KIT_ROOT, "webkit.swift"), "-o", binary], { timeout: 120_000 });
    const info = await stat(binary);
    return {
      binary, bundle: path.join(temporary, "PluginKit.app"), bytes: info.size,
      cleanup: () => rm(temporary, { recursive: true, force: true }),
    };
  } catch (error) {
    await rm(temporary, { recursive: true, force: true });
    throw new UsageError(`Cannot compile the WKWebView runner: ${error.stderr?.toString().trim() || error.message}`);
  }
}

export async function runConformance(options) {
  const definition = options.fixture ? fixtureDefinition(options.fixture) : null;
  if (options.fixture && !definition) throw new UsageError(`Unknown fixture: ${options.fixture}`);
  let materialized = null;
  let directory = options.directory;
  if (definition) {
    materialized = await materializeFixture(options.fixture);
    directory = materialized.root;
  }
  try {
    const verification = await verifyPluginDirectory(directory);
    const settings = settingsFor(options, definition);
    if (verification.ok && definition?.themeGrant) await applyStandaloneThemeGrant(verification);
    if (!verification.ok) {
      const report = {
        schema: "agendar-plugin-conformance-result/1", fixture: options.fixture ?? null,
        outcome: "fail", expected: definition?.expected ?? { outcome: "pass" },
        actual: { outcome: "fail", code: null, reason: "verification" },
        verification: publicVerification(verification), lifecycle: [], violations: [], transitions: [], frames: [], measures: {},
        environment: { actors: settings.actors, stage: settings.stage, dpr: settings.dpr },
      };
      if (options.frames) await writeFrames(options.frames, []);
      if (options.raf) await writeRaf(options.raf, []);
      return report;
    }
    if (!options.webkitBinary) throw new UsageError("The WKWebView runner has not been compiled.");
    const hostReport = await runWebkit(verification, settings, options);
    const report = {
      schema: "agendar-plugin-conformance-result/1",
      fixture: options.fixture ?? null,
      expected: definition?.expected ?? { outcome: "pass" },
      verification: publicVerification(verification),
      ...hostReport,
    };
    report.outcome = conforms(report) ? "pass" : "fail";
    if (options.frames) await writeFrames(options.frames, report.frames);
    if (options.raf) await writeRaf(options.raf, report.rafSamples ?? [], settings.spriteOnly);
    return report;
  } finally {
    if (materialized) await materialized.cleanup();
  }
}

function settingsFor(options, definition) {
  return {
    fixture: options.fixture ?? null,
    actors: options.actors ?? definition?.actors ?? 6,
    stage: options.stage ?? definition?.stage ?? DEFAULT_STAGE,
    dpr: options.dpr ?? 1,
    cssW: options.cssW ?? definition?.cssW ?? 1200,
    cssH: options.cssH ?? definition?.cssH ?? 800,
    durationMs: options.durationMs ?? definition?.durationMs ?? 5000,
    startDelayMs: definition?.startDelayMs ?? 0,
    expected: definition?.expected ?? { outcome: "pass" },
    spriteOnly: options.spriteOnly === true,
  };
}

async function runWebkit(verification, settings, options) {
  const [runnerHTML, runnerMJS, hostSource, vocab] = await Promise.all([
    readFile(path.join(KIT_ROOT, "runtime/runner.html"), "utf8"),
    readFile(path.join(KIT_ROOT, "runtime/runner.mjs"), "utf8"),
    readFile(path.join(KIT_ROOT, "runtime/host.mjs"), "utf8"),
    readFile(path.join(KIT_ROOT, "vocab-v1.json"), "utf8").then(JSON.parse),
  ]);
  const mountToken = token();
  const nonce = token();
  const mountUrl = `agendar-plugin://localhost/${mountToken}/runner.html`;
  const files = [...verification.snapshot.files.entries()].map(([name, bytes]) => ({
    url: `agendar-plugin://localhost/${mountToken}/${token()}`,
    base64: bytes.toString("base64"), contentType: contentType(name),
  }));
  const mountFiles = {};
  for (const [index, name] of [...verification.snapshot.files.keys()].entries()) mountFiles[name] = files[index].url;
  const publicConfig = {
    fixture: settings.fixture,
    hostVersion: settings.fixture ? `dev-fixture:${settings.fixture}` : "agendar-plugin-conformance/1.1.0",
    mount: { mountUrl, nonce, files: mountFiles },
    manifest: {
      id: verification.manifest.id, version: verification.manifest.version, api: verification.manifest.api,
      slots: { "studio.actors": 1 }, entry: verification.manifest.entry,
    },
    grants: verification.manifest.capabilities,
    actors: settings.actors, stage: settings.stage, dpr: settings.dpr,
    cssW: settings.cssW, cssH: settings.cssH, durationMs: settings.durationMs, startDelayMs: settings.startDelayMs,
    spriteOnly: settings.spriteOnly,
    debug: process.env.AGENDAR_PLUGIN_KIT_DEBUG === "1",
    vocab: {
      rigKeys: vocab.rigKeys.map((entry) => entry.name), sockets: vocab.sockets.map((entry) => entry.name),
      events: vocab.events.map((entry) => entry.name),
    },
  };
  const mainHTML = `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; frame-src agendar-plugin:; connect-src 'none'"></head><body><script>window.pluginKitConfig=${safeJson(publicConfig)};</script><script>${hostSource}</script></body></html>`;
  const temporary = await mkdtemp(path.join(tmpdir(), "agendar-plugin-run-"));
  const configPath = path.join(temporary, "config.json");
  const pidPath = path.join(temporary, "webkit.pid");
  try {
    await writeFile(configPath, JSON.stringify({
      mainHTML, runnerHTML, runnerMJS, mountURL: mountUrl, files,
      wasm: verification.manifest.capabilities.includes("wasm"), timeoutMs: settings.durationMs + 20_000, pidFile: pidPath,
    }));
    const stdoutPath = path.join(temporary, "stdout.json");
    const stderrPath = path.join(temporary, "stderr.log");
    await execute("open", ["-W", "-n", "--stdout", stdoutPath, "--stderr", stderrPath, options.webkitBundle, "--args", configPath], settings.durationMs + 25_000);
    const output = {
      stdout: await readFile(stdoutPath, "utf8").catch(() => ""),
      stderr: await readFile(stderrPath, "utf8").catch(() => ""),
    };
    if (process.env.AGENDAR_PLUGIN_KIT_DEBUG === "1") process.stderr.write(output.stderr);
    let hostReport;
    try { hostReport = JSON.parse(output.stdout); }
    catch { throw new UsageError(`WKWebView returned invalid output${output.stderr ? `: ${output.stderr.trim()}` : "."}`); }
    if (hostReport.error) throw new UsageError(hostReport.error.message ?? hostReport.error.code ?? "WKWebView failed.");
    hostReport.environment = {
      ...hostReport.environment,
      defaultStage: DEFAULT_STAGE,
      hostBuildId: createHash("sha256").update(hostSource).digest("hex"),
      webkitBinaryBytes: options.webkitBinaryBytes ?? null,
      runtimeImports: "self-contained plugin-kit",
    };
    return hostReport;
  } catch (error) {
    const pid = Number(await readFile(pidPath, "utf8").catch(() => "0"));
    if (Number.isSafeInteger(pid) && pid > 1) {
      try { process.kill(pid, "SIGTERM"); } catch { }
    }
    throw error;
  } finally {
    await rm(temporary, { recursive: true, force: true });
  }
}

function execute(binary, args, timeoutMs) {
  return new Promise((resolve, reject) => {
    const child = spawn(binary, args, { stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    let done = false;
    const timer = setTimeout(() => {
      if (done) return;
      child.kill("SIGTERM");
      finish(new UsageError("WKWebView exceeded the process timeout."));
    }, timeoutMs);
    child.stdout.on("data", (chunk) => {
      stdout += chunk;
      if (stdout.length > 16 * 1024 * 1024) {
        child.kill("SIGTERM");
        finish(new UsageError("WKWebView output exceeded 16 MiB."));
      }
    });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.once("error", (error) => finish(new UsageError(`Cannot start WKWebView: ${error.message}`)));
    child.once("exit", (code, signal) => {
      if (code === 0) finish(null, { stdout, stderr });
      else finish(new UsageError(`WKWebView exited with ${signal ?? code}${stderr || stdout ? `: ${(stderr || stdout).trim().slice(0, 1000)}` : ""}`));
    });
    function finish(error, value) {
      if (done) return;
      done = true;
      clearTimeout(timer);
      if (error) reject(error);
      else resolve(value);
    }
  });
}

function conforms(report) {
  if (!report.verification.ok) return false;
  if (report.environment.spriteOnly) return report.actual.outcome === "pass" && report.rafSamples?.length >= 30;
  const expected = report.expected;
  if (expected.outcome === "off") {
    return report.actual.outcome === "off" && report.actual.code === expected.code &&
      report.violations.some((item) => item.code === expected.code);
  }
  if (report.actual.outcome !== "pass" || report.violations.length || report.measures.acceptedFrames < 1 || !report.measures.budgets?.pass) return false;
  if (expected.level !== undefined && report.measures.ladder?.level !== expected.level) return false;
  if ((report.fixture === "checker" || report.fixture?.startsWith("perf-checker")) && !report.measures.unthrottled60Hz) return false;
  if ((report.fixture === "checker" || report.fixture === "perf-checker") && !report.measures.level0Rate57) return false;
  return true;
}

async function applyStandaloneThemeGrant(verification) {
  const themeRoot = path.join(KIT_ROOT, "fixtures/standalone-theme");
  const theme = JSON.parse(await readFile(path.join(themeRoot, "theme.json"), "utf8"));
  const declaration = theme.attach?.find((item) => item.plugin === verification.manifest.id && item.slot === "studio.actors");
  if (!declaration) throw new UsageError("The standalone fixture has no matching theme attachment.");
  const grants = Object.entries(declaration.assets ?? {}).sort(([a], [b]) => a.localeCompare(b));
  for (const [name, declaredHash] of grants) {
    const bytes = await readFile(path.join(themeRoot, name));
    const actual = createHash("sha256").update(bytes).digest("hex");
    if (actual !== declaredHash) throw new UsageError("The standalone theme grant does not match its SHA-256.");
    verification.snapshot.files.set(`theme:${name}`, bytes);
  }
  verification.snapshot.digest = createHash("sha256").update(JSON.stringify({
    grants, plugin: verification.snapshot.digest, theme: "standalone-theme",
  })).digest("hex");
}

function publicVerification(verification) {
  return {
    ok: verification.ok, source: verification.source, errors: verification.errors, plugins: verification.plugins,
    digest: verification.snapshot?.digest ?? verification.plugins?.[0]?.digest ?? null,
    files: verification.snapshot ? [...verification.snapshot.files.entries()].map(([path, bytes]) => ({
      path, bytes: bytes.length,
      sha256: verification.manifest.files[path] ?? createHash("sha256").update(bytes).digest("hex"),
    })) : [],
  };
}

export async function writeFrames(file, frames) {
  const extension = path.extname(file);
  if (extension !== ".csv" && extension !== ".json") throw new UsageError("--frames requires a .csv or .json file.");
  if (extension === ".json") {
    const rows = frames.map((frame) => ({
      seq: frame.seq, tick_sent_ts: frame.tickSentTs, frame_received_ts: frame.frameReceivedTs,
      cpuMs: frame.cpuMs, draws: frame.draws, fallbacks: frame.fallbacks,
      painted_ts: frame.paintedTs, handler_ms: frame.handlerMs,
    }));
    await writeFile(file, `${JSON.stringify(rows, null, 2)}\n`);
    return;
  }
  const lines = ["seq,tick_sent_ts,frame_received_ts,cpuMs,draws,fallbacks,painted_ts,handler_ms"];
  for (const frame of frames) {
    lines.push([frame.seq, frame.tickSentTs, frame.frameReceivedTs, frame.cpuMs, frame.draws, frame.fallbacks, frame.paintedTs, frame.handlerMs]
      .map((value) => value === null || value === undefined ? "" : String(value)).join(","));
  }
  await writeFile(file, `${lines.join("\n")}\n`);
}

export async function writeRaf(file, samples, spriteOnly = false) {
  if (path.extname(file) !== ".csv") throw new UsageError("--raf requires a .csv file.");
  const lines = ["ts,gap_ms"];
  const selected = samples.filter((sample) => spriteOnly || sample.phase === "running");
  for (const sample of selected.slice(1)) lines.push(`${sample.ts},${sample.gapMs}`);
  await writeFile(file, `${lines.join("\n")}\n`);
}

function contentType(name) {
  const extension = name.split(".").pop()?.toLowerCase();
  return ({ mjs: "text/javascript", js: "text/javascript", wasm: "application/wasm", json: "application/json", png: "image/png", webp: "image/webp", bin: "application/octet-stream" })[extension] ?? "application/octet-stream";
}
const token = () => randomBytes(16).toString("hex");
const safeJson = (value) => JSON.stringify(value).replaceAll("<", "\\u003c");
