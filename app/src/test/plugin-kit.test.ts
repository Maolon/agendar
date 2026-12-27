import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { pathToFileURL } from "node:url";
import { describe, expect, it } from "vitest";
import runnerTemplate from "../../src-tauri/src/plugins/runner.template.mjs?raw";
import bootSource from "../plugins/boot.ts?raw";
import gateSource from "../plugins/gate.ts?raw";

const root = path.resolve(__dirname, "../..");
const kit = path.join(root, "plugin-kit");
const read = (file: string) => readFileSync(path.join(kit, file));

const verifyModule = pathToFileURL(path.join(kit, "verify.mjs")).href;

function validPack() {
  const temporary = mkdtempSync(path.join(tmpdir(), "agendar-kit-verify-"));
  const root = path.join(temporary, "example-pack");
  mkdirSync(root);
  const bytes = readFileSync(path.join(kit, "fixtures/checker.mjs"));
  const manifest = {
    id: "example.checker", version: "1.0.0", api: 1, slots: { "studio.actors": 1 },
    entry: "plugin/main.mjs", files: { "plugin/main.mjs": createHash("sha256").update(bytes).digest("hex") } as Record<string, string>,
    capabilities: ["webgl2"],
  };
  writeFileSync(path.join(root, "plugin.json"), JSON.stringify({ format: "agendar-plugin-pack/1", plugin: manifest }));
  mkdirSync(path.join(root, "plugin"));
  writeFileSync(path.join(root, "plugin/main.mjs"), bytes);
  return { root, bytes, manifest };
}

describe("standalone plugin conformance kit contracts", () => {
  it("ships byte-identical interface declarations and vocabulary", () => {
    expect(read("v1.d.ts")).toEqual(readFileSync(path.join(root, "src/plugins/v1.d.ts")));
    expect(read("vocab-v1.json")).toEqual(readFileSync(path.join(root, "src/plugins/vocab-v1.json")));
  });

  it("ships the exact production runner, gate and boot bytes", () => {
    const gate = gateSource.replace("__AGENDAR_BOOT_SOURCE__", JSON.stringify(Buffer.from(bootSource).toString("base64")));
    const runner = runnerTemplate.replace("__AGENDAR_GATE_SOURCE__", JSON.stringify(Buffer.from(gate).toString("base64")));
    expect(read("runtime/boot.mjs").toString("utf8")).toBe(bootSource);
    expect(read("runtime/gate.mjs").toString("utf8")).toBe(gate);
    expect(read("runtime/runner.mjs").toString("utf8")).toBe(runner);
    expect(read("runtime/runner.html")).toEqual(readFileSync(path.join(root, "src-tauri/src/plugins/runner.html")));
  });
});

const onMac = it.runIf(process.platform === "darwin");
const hasRealDisplay = !process.env.CI;

describe("plugin-kit command line and copied release", () => {
  it("uses exit 2 for usage errors", () => {
    const usage = spawnSync(process.execPath, [path.join(kit, "run.mjs"), "--actors", "many"], { encoding: "utf8" });
    expect(usage.status).toBe(2);
  });

  onMac("uses exit 1 for verification failures", () => {
    const { root } = validPack();
    writeFileSync(path.join(root, "plugin/main.mjs"), "changed");
    const invalid = spawnSync(process.execPath, [path.join(kit, "run.mjs"), root], { encoding: "utf8", timeout: 120_000 });
    expect(invalid.status).toBe(1);
    expect(JSON.parse(invalid.stdout).verification.errors[0].code).toBe("hash_mismatch");
  }, 120_000);

  onMac("runs from a copied folder and writes timestamped per-frame CSV rows", () => {
    const temporary = mkdtempSync(path.join(tmpdir(), "agendar-kit-copy-"));
    const copied = path.join(temporary, "plugin-kit");
    cpSync(kit, copied, { recursive: true });
    const frames = path.join(temporary, "frames.csv");
    const raf = path.join(temporary, "raf.csv");
    const run = spawnSync(process.execPath, [path.join(copied, "run.mjs"), "--fixture", "checker", "--duration", "2000", "--frames", frames, "--raf", raf], { encoding: "utf8", timeout: 120_000 });
    expect(run.stderr).toBe("");
    expect(run.status).toBeLessThanOrEqual(1);
    const result = JSON.parse(run.stdout);
    if (hasRealDisplay) {
      expect(result.outcome).toBe("pass");
      expect(result.measures.rafFramesPerSecond).toBeGreaterThanOrEqual(50);
    }
    expect(result.environment).toMatchObject({ crossOriginIsolated: false });
    expect(result.environment.clockResolutionMs).toBeGreaterThanOrEqual(0);
    expect(readFileSync(raf, "utf8").split("\n")[0]).toBe("ts,gap_ms");
    const lines = readFileSync(frames, "utf8").trim().split("\n");
    expect(lines[0]).toBe("seq,tick_sent_ts,frame_received_ts,cpuMs,draws,fallbacks,painted_ts,handler_ms");
    expect(lines.length).toBeGreaterThan(hasRealDisplay ? 20 : 1);
    const row = lines[1]!.split(",");
    expect(row).toHaveLength(8);
    expect(Number(row[0])).toBe(1);
    expect(Number(row[1])).toBeGreaterThan(0);
    expect(Number(row[2])).toBeGreaterThanOrEqual(Number(row[1]));
    expect(row[3]).toBe("");
    expect(Number(row[4])).toBe(6);
    expect(row[5]).toBe("");
  }, 120_000);

  onMac("expects a real off transition with the hostile fixture's gate code", () => {
    const run = spawnSync(process.execPath, [path.join(kit, "run.mjs"), "--fixture", "hostile-i-zero"], { encoding: "utf8", timeout: 120_000 });
    expect(run.status).toBe(0);
    const result = JSON.parse(run.stdout);
    expect(result.expected).toEqual({ outcome: "off", code: 8 });
    expect(result.actual).toMatchObject({ outcome: "off", code: 8 });
  }, 120_000);
});

describe("plugin-kit manifest verification", () => {
  it("matches the reviewed Rust canonical digest vector", async () => {
    const { parseManifest, snapshotDigest } = await import(verifyModule);
    const parsed = parseManifest({
      id: "example.engine", version: "1.0.0", api: 1, slots: { "studio.actors": 1 },
      entry: "plugin/main.mjs",
      files: { "plugin/main.mjs": "e4329db679655f9238a43b326dbbd45de81ad1c7760ecdc528a387f0e336b045" },
      capabilities: ["webgl2", "wasm"], name: "Example engine", built_by: "example-packer 1.0",
    });
    expect(parsed.errors).toEqual([]);
    expect(snapshotDigest(parsed.manifest)).toBe("fc78bd45fc3cc7a71e101e93ade350a8e01677d18557347251f176265e3a9121");
  });

  it("rejects a floating JSON spelling for the integer API major", async () => {
    const { root } = validPack();
    const file = path.join(root, "plugin.json");
    writeFileSync(file, readFileSync(file, "utf8").replace('"api":1', '"api":1.0'));
    const { verifyPluginDirectory } = await import(verifyModule);
    const result = await verifyPluginDirectory(root);
    expect(result.ok).toBe(false);
    expect(result.errors.some((error: { code: string }) => error.code === "unsupported_api")).toBe(true);
  });

  it("verifies a standalone snapshot with the same digest inputs as v1", async () => {
    const { root, bytes, manifest } = validPack();
    const { verifyPluginDirectory } = await import(verifyModule);
    const result = await verifyPluginDirectory(root);
    expect(result.ok).toBe(true);
    expect(result.errors).toEqual([]);
    expect(result.manifest).toMatchObject(manifest);
    expect(result.snapshot.files.get("plugin/main.mjs")).toEqual(bytes);
    expect(result.snapshot.digest).toMatch(/^[0-9a-f]{64}$/);
  });

  it("rejects changed bytes and unsafe paths without leaking local paths", async () => {
    const { root, manifest } = validPack();
    writeFileSync(path.join(root, "plugin/main.mjs"), "changed");
    manifest.files["../outside.mjs"] = "0".repeat(64);
    writeFileSync(path.join(root, "plugin.json"), JSON.stringify({ format: "agendar-plugin-pack/1", plugin: manifest }));
    const { verifyPluginDirectory } = await import(verifyModule);
    const result = await verifyPluginDirectory(root);
    expect(result.ok).toBe(false);
    expect(result.errors.map((error: { code: string }) => error.code)).toEqual(expect.arrayContaining(["hash_mismatch", "invalid_path"]));
    expect(JSON.stringify(result.errors)).not.toContain(root);
  });

  it("accepts a theme-embedded plugins array", async () => {
    const { root, manifest } = validPack();
    writeFileSync(path.join(root, "theme.json"), JSON.stringify({ name: "Kit test", plugins: [manifest] }));
    const { verifyPluginDirectory } = await import(verifyModule);
    const result = await verifyPluginDirectory(root);
    expect(result.ok).toBe(true);
    expect(result.source).toBe("theme");
  });
});
