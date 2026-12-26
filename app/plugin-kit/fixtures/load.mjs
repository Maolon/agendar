import { createHash } from "node:crypto";
import { cp, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fixtureDefinition } from "./index.mjs";

const HERE = path.dirname(fileURLToPath(import.meta.url));
const FAMILY_FILES = {
  checker: ["plugin/main.mjs"],
  standalone: ["plugin/main.mjs"],
  "gl-atlas": ["plugin/main.mjs"],
  files: ["plugin/main.mjs", "plugin/image.webp", "plugin/image.png", "plugin/data.json", "plugin/alpha.bin", "plugin/add.wasm"],
  "multi-module": ["plugin/main.mjs", "plugin/chunk.mjs"],
  loopback: ["plugin/main.mjs", "plugin/nested.mjs", "plugin/probe-core.mjs"],
  hostile: ["plugin/main.mjs"],
};
const SOURCES = {
  "plugin/main.mjs": { checker: "checker.mjs", standalone: "standalone-checker/plugin/main.mjs", "gl-atlas": "gl-atlas.mjs", files: "files.mjs", "multi-module": "multi-module.mjs", loopback: "loopback.mjs", hostile: "hostile.mjs" },
  "plugin/chunk.mjs": { "multi-module": "chunk.mjs" },
  "plugin/nested.mjs": { loopback: "nested.mjs" },
  "plugin/probe-core.mjs": { loopback: "probe-core.mjs" },
  "plugin/image.webp": { files: "graded-alpha.webp" },
  "plugin/image.png": { files: "graded-alpha.png" },
  "plugin/data.json": { files: "data.json" },
  "plugin/alpha.bin": { files: "graded-alpha.bin" },
  "plugin/add.wasm": { files: "add.wasm" },
};

export async function materializeFixture(name) {
  const definition = fixtureDefinition(name);
  if (!definition) throw new Error(`Unknown fixture: ${name}`);
  const temporary = await mkdtemp(path.join(tmpdir(), "agendar-plugin-fixture-"));
  const root = path.join(temporary, "fixture-pack");
  if (definition.family === "standalone") {
    await cp(path.join(HERE, "standalone-checker"), root, { recursive: true });
    return { root, definition, cleanup: () => rm(temporary, { recursive: true, force: true }) };
  }
  await mkdir(path.join(root, "plugin"), { recursive: true });
  const files = {};
  for (const destination of FAMILY_FILES[definition.family]) {
    const source = SOURCES[destination]?.[definition.family];
    if (!source) throw new Error(`Fixture source mapping is incomplete: ${name}`);
    let bytes = await readFile(path.join(HERE, source));
    if (destination.endsWith(".mjs")) bytes = Buffer.from(conformanceReporting(bytes.toString("utf8")));
    await mkdir(path.dirname(path.join(root, destination)), { recursive: true });
    await writeFile(path.join(root, destination), bytes);
    files[destination] = createHash("sha256").update(bytes).digest("hex");
  }
  const manifest = {
    id: `fixture.${definition.family}`, version: "1.0.0", api: 1,
    slots: { "studio.actors": 1 }, entry: "plugin/main.mjs", files,
    capabilities: definition.grants ?? ["webgl2"],
    name: `First-party ${name} conformance fixture`, built_by: "agendar-plugin-kit 1.0.0",
  };
  await writeFile(path.join(root, "plugin.json"), JSON.stringify({ format: "agendar-plugin-pack/1", plugin: manifest }));
  return {
    root, definition,
    cleanup: () => rm(temporary, { recursive: true, force: true }),
  };
}

function conformanceReporting(source) {
  if (!source.includes("ctx.report(")) return source;
  return `function report(result) {\n  if (!result || result.pass !== true) throw new Error("First-party fixture probe failed: " + String(result?.row ?? "unknown"));\n}\n${source.replaceAll("ctx.report(", "report(")}`;
}
