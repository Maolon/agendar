import { createHash } from "node:crypto";
import { open, readFile, realpath, stat } from "node:fs/promises";
import path from "node:path";

export const LIMITS = Object.freeze({
  manifestBytes: 256 * 1024,
  pluginsPerTheme: 4,
  filesPerPlugin: 64,
  fileBytes: 8 * 1024 * 1024,
  pluginBytes: 32 * 1024 * 1024,
});

const ACTIVE_SLOT = "studio.actors";
const KNOWN_SLOTS = new Set([ACTIVE_SLOT, "studio.room", "studio.fx", "studio.props"]);
const EXTENSIONS = new Set(["mjs", "js", "wasm", "json", "png", "webp", "bin"]);
const GRANTS = new Set(["webgl2", "wasm"]);
const encoder = new TextEncoder();
const decoder = new TextDecoder("utf-8", { fatal: true });

const diagnostic = (code, message, pluginId) => ({
  code, message, ...(pluginId ? { plugin_id: pluginId } : {}),
});
const object = (value) => typeof value === "object" && value !== null && !Array.isArray(value);
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const safeText = (value) => typeof value === "string" && value.trim().length > 0 && !/[\p{Cc}]/u.test(value);
const validId = (value) => typeof value === "string" && value.length >= 3 && value.length <= 64 && /^[a-z0-9.-]+$/.test(value);
const validHash = (value) => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const validSlug = (value) => typeof value === "string" && /^[a-z0-9][a-z0-9_-]{0,47}$/.test(value);

export async function verifyPluginDirectory(directory) {
  let root;
  try {
    root = await realpath(directory);
    if (!(await stat(root)).isDirectory()) return failure("file_unreadable", "The plugin pack folder is missing or unreadable.");
  } catch {
    return failure("file_unreadable", "The plugin pack folder is missing or unreadable.");
  }
  try {
    await stat(path.join(root, "theme.json"));
    return verifyTheme(root);
  } catch {
    return verifyStandalone(root);
  }
}

function failure(code, message) {
  return { ok: false, source: null, manifest: null, snapshot: null, plugins: [], errors: [diagnostic(code, message)] };
}

async function readManifest(root, name) {
  const bytes = await readConfined(root, name, LIMITS.manifestBytes);
  try {
    const value = parseJson(decoder.decode(bytes));
    if (!object(value)) throw new Error("object required");
    return { value };
  } catch {
    return { error: diagnostic("invalid_manifest", `${name} must be a JSON object.`) };
  }
}

async function verifyStandalone(root) {
  const loaded = await readManifest(root, "plugin.json").catch(() => ({
    error: diagnostic("file_unreadable", "The standalone plugin manifest is missing or unreadable."),
  }));
  if (loaded.error) return { ok: false, source: "standalone", manifest: null, snapshot: null, plugins: [], errors: [loaded.error] };
  if (!validSlug(path.basename(root))) {
    return { ok: false, source: "standalone", manifest: null, snapshot: null, plugins: [], errors: [diagnostic("invalid_manifest", "The standalone plugin pack folder slug is invalid.")] };
  }
  if (loaded.value.format !== "agendar-plugin-pack/1" || !object(loaded.value.plugin)) {
    return { ok: false, source: "standalone", manifest: null, snapshot: null, plugins: [], errors: [diagnostic("invalid_manifest", "The standalone pack must contain format agendar-plugin-pack/1 and one plugin manifest.")] };
  }
  const candidate = await verifyCandidate(root, loaded.value.plugin);
  const errors = dedupe(candidate.errors);
  return {
    ok: candidate.runnable && errors.length === 0,
    source: "standalone",
    manifest: candidate.manifest,
    snapshot: candidate.runnable ? candidate.snapshot : null,
    plugins: [publicCandidate(candidate)],
    errors,
  };
}

async function verifyTheme(root) {
  const loaded = await readManifest(root, "theme.json").catch(() => ({
    error: diagnostic("file_unreadable", "The theme manifest is missing or unreadable."),
  }));
  if (loaded.error) return { ok: false, source: "theme", manifest: null, snapshot: null, plugins: [], errors: [loaded.error] };
  const raw = loaded.value.plugins;
  if (raw !== undefined && !Array.isArray(raw)) {
    return { ok: false, source: "theme", manifest: null, snapshot: null, plugins: [], errors: [diagnostic("invalid_manifest", "The theme plugins field must be an array.")] };
  }
  const entries = raw ?? [];
  const errors = [];
  if (entries.length > LIMITS.pluginsPerTheme) {
    errors.push(diagnostic("too_many_plugins", "The theme declares more than four plugins; extra entries were ignored."));
  }
  const candidates = [];
  for (const entry of entries.slice(0, LIMITS.pluginsPerTheme)) candidates.push(await verifyCandidate(root, entry));

  const ids = new Map();
  const slots = new Map();
  const blocked = new Set();
  const duplicateIds = new Set();
  candidates.forEach((candidate, index) => {
    const id = candidate.manifest?.id;
    if (id) {
      if (ids.has(id)) {
        duplicateIds.add(ids.get(id));
        duplicateIds.add(index);
        blocked.add(ids.get(id));
        blocked.add(index);
      } else ids.set(id, index);
    }
    for (const slot of Object.keys(candidate.manifest?.slots ?? {})) {
      if (slots.has(slot)) {
        blocked.add(slots.get(slot));
        blocked.add(index);
      } else slots.set(slot, index);
    }
  });
  for (const index of duplicateIds) {
    candidates[index].errors.push(diagnostic("duplicate_plugin_id", "Plugin ids must be unique within a theme.", candidates[index].manifest?.id));
  }
  const attachments = parseAttachments(loaded.value.attach);
  errors.push(...attachments.errors);
  for (const attachment of attachments.values) {
    candidates.forEach((candidate, index) => {
      if (candidate.manifest?.slots?.[attachment.slot] !== undefined) blocked.add(index);
    });
  }
  candidates.forEach((candidate, index) => {
    if (blocked.has(index)) {
      candidate.runnable = false;
      candidate.errors.push(diagnostic("slot_conflict", "Theme plugins and attachments must have unique ids and disjoint slots.", candidate.manifest?.id));
    }
    candidate.errors = dedupe(candidate.errors);
    errors.push(...candidate.errors);
  });
  const selected = candidates.find((candidate) => candidate.runnable && candidate.errors.length === 0);
  return {
    ok: Boolean(selected), source: "theme",
    manifest: selected?.manifest ?? null,
    snapshot: selected?.snapshot ?? null,
    plugins: candidates.map(publicCandidate),
    errors: dedupe(errors),
  };
}

async function verifyCandidate(root, raw) {
  const parsed = parseManifest(raw);
  if (!parsed.manifest) {
    return { runnable: false, manifest: null, snapshot: null, errors: dedupe(parsed.errors), digest: null };
  }
  const manifest = parsed.manifest;
  const digest = snapshotDigest(manifest);
  const errors = parsed.errors.map((item) => ({ ...item, plugin_id: item.plugin_id ?? manifest.id }));
  const files = new Map();
  let total = 0;
  if (Object.keys(manifest.files).length > LIMITS.filesPerPlugin) {
    errors.push(diagnostic("too_many_files", "The plugin declares more than 64 files.", manifest.id));
  } else {
    for (const [name, declaredHash] of Object.entries(manifest.files)) {
      const pathError = pathProblem(name);
      if (pathError) {
        errors.push(diagnostic(pathError, "A plugin file path is invalid.", manifest.id));
        continue;
      }
      if (!validHash(declaredHash)) {
        errors.push(diagnostic("invalid_hash", "A plugin file hash must be 64 lowercase hexadecimal characters.", manifest.id));
        continue;
      }
      let bytes;
      try {
        bytes = await readPluginFile(root, name);
      } catch (code) {
        errors.push(diagnostic(typeof code === "string" ? code : "file_unreadable", "A declared plugin file is missing, unreadable, outside the pack or too large.", manifest.id));
        continue;
      }
      total += bytes.length;
      if (total > LIMITS.pluginBytes) {
        errors.push(diagnostic("plugin_too_large", "The plugin's declared files exceed 32 MiB in total.", manifest.id));
        files.clear();
        break;
      }
      if (!validImageMagic(name, bytes)) {
        errors.push(diagnostic("invalid_image", "A declared PNG or WebP plugin file has invalid magic bytes.", manifest.id));
      }
      if (sha256(bytes) !== declaredHash) {
        errors.push(diagnostic("hash_mismatch", "A declared plugin file does not match its SHA-256.", manifest.id));
      }
      files.set(name, bytes);
    }
  }
  const uniqueErrors = dedupe(errors);
  const runnable = uniqueErrors.length === 0 && manifest.api === 1 && manifest.slots[ACTIVE_SLOT] === 1;
  return {
    runnable, manifest, digest, errors: uniqueErrors,
    snapshot: runnable ? { digest, files } : null,
  };
}

function parseAttachments(raw) {
  if (raw === undefined) return { values: [], errors: [] };
  if (!Array.isArray(raw)) return { values: [], errors: [diagnostic("invalid_attachment", "The theme attach field must be an array.")] };
  const values = [];
  const errors = [];
  const used = new Set();
  if (raw.length > 4) errors.push(diagnostic("too_many_attachments", "The theme declares more than four attachments; extra entries were ignored."));
  for (const attachment of raw.slice(0, 4)) {
    if (!object(attachment) || !validId(attachment.plugin) || !KNOWN_SLOTS.has(attachment.slot) || used.has(attachment.slot)) {
      errors.push(diagnostic("invalid_attachment", "Theme attachments need a valid plugin id and disjoint known slots."));
      continue;
    }
    used.add(attachment.slot);
    let valid = true;
    if (attachment.assets !== undefined) {
      if (!object(attachment.assets) || Object.keys(attachment.assets).length > LIMITS.filesPerPlugin) valid = false;
      else for (const [name, hash] of Object.entries(attachment.assets)) {
        if (pathProblem(name) || !validHash(hash)) valid = false;
      }
    }
    if (!valid) {
      errors.push(diagnostic("invalid_attachment", "A theme attachment asset path, hash or count is invalid."));
      continue;
    }
    values.push({ plugin: attachment.plugin, slot: attachment.slot });
  }
  return { values, errors };
}

function publicCandidate(candidate) {
  return {
    id: candidate.manifest?.id ?? null,
    digest: candidate.digest,
    runnable: candidate.runnable && candidate.errors.length === 0,
    errors: candidate.errors,
  };
}

export function parseManifest(raw) {
  const errors = [];
  if (!object(raw)) return { manifest: null, errors: [diagnostic("invalid_manifest", "The plugin manifest must be an object.")] };
  const id = validId(raw.id) ? raw.id : null;
  if (!id) errors.push(diagnostic("invalid_id", "The plugin id must be 3-64 lowercase letters, digits, dots or hyphens."));
  const version = typeof raw.version === "string" && encoder.encode(raw.version).length <= 64 ? raw.version : null;
  if (version === null) errors.push(diagnostic("invalid_version", "The plugin version must be text of at most 64 bytes."));
  const api = Number.isSafeInteger(raw.api) && raw.api >= 0 ? raw.api : null;
  if (api === null || api !== 1) errors.push(diagnostic("unsupported_api", "The plugin API must be the supported JSON integer 1."));
  let slots = null;
  if (object(raw.slots)) {
    slots = {};
    for (const [slot, major] of Object.entries(raw.slots)) {
      if (!KNOWN_SLOTS.has(slot)) continue;
      if (!Number.isSafeInteger(major) || major < 0) {
        errors.push(diagnostic("invalid_slots", "A known plugin slot major must be a JSON integer."));
      } else slots[slot] = major;
    }
    slots = Object.fromEntries(Object.entries(slots).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0));
    if (slots[ACTIVE_SLOT] !== 1) errors.push(diagnostic("no_usable_slot", "The plugin has no usable v1 slot."));
  } else errors.push(diagnostic("invalid_slots", "The plugin slots field must be an object."));
  const entry = typeof raw.entry === "string" ? raw.entry : null;
  if (!entry) errors.push(diagnostic("invalid_entry", "The plugin entry must be a relative module path."));
  else if (pathProblem(entry)) errors.push(diagnostic(pathProblem(entry), "The plugin entry path is invalid."));
  let files = null;
  if (object(raw.files)) {
    const entries = Object.entries(raw.files).sort(([a], [b]) => a < b ? -1 : a > b ? 1 : 0);
    if (entries.length > LIMITS.filesPerPlugin) errors.push(diagnostic("too_many_files", "The plugin declares more than 64 files."));
    files = {};
    for (const [name, hash] of entries) {
      if (pathProblem(name)) errors.push(diagnostic(pathProblem(name), "A plugin file path is invalid."));
      if (!validHash(hash)) errors.push(diagnostic("invalid_hash", "A plugin file hash must be 64 lowercase hexadecimal characters."));
      files[name] = hash;
    }
  } else errors.push(diagnostic("invalid_files", "The plugin files field must be an object."));
  if (entry && files && !Object.hasOwn(files, entry)) errors.push(diagnostic("invalid_entry", "The plugin entry is not listed in its files."));
  let capabilities = null;
  if (raw.capabilities === undefined || Array.isArray(raw.capabilities)) {
    capabilities = [];
    for (const grant of raw.capabilities ?? []) {
      if (typeof grant !== "string") {
        capabilities = null;
        errors.push(diagnostic("unknown_capability", "Every requested capability must be text."));
        break;
      }
      capabilities.push(grant);
      if (!GRANTS.has(grant)) errors.push(diagnostic("unknown_capability", "The plugin requests an unknown or ungrantable capability."));
    }
  } else errors.push(diagnostic("unknown_capability", "The plugin capabilities field must be an array."));
  for (const field of ["name", "built_by"]) {
    if (raw[field] !== undefined && !safeText(raw[field])) {
      errors.push(diagnostic("invalid_metadata", "Plugin display metadata must be non-empty text without control characters."));
    }
  }
  if (!id || version === null || api === null || !slots || !entry || !files || !capabilities ||
      raw.name !== undefined && !safeText(raw.name) || raw.built_by !== undefined && !safeText(raw.built_by)) {
    return { manifest: null, errors };
  }
  return {
    manifest: {
      id, version, api, slots, entry, files, capabilities,
      ...(raw.name !== undefined ? { name: raw.name } : {}),
      ...(raw.built_by !== undefined ? { built_by: raw.built_by } : {}),
    },
    errors,
  };
}

function pathProblem(name) {
  const extension = name.split(".").pop()?.toLowerCase();
  if (!name || name.includes("\\") || name.startsWith("/") || /^[A-Za-z]:/.test(name) || /[\p{Cc}]/u.test(name) ||
      name.split("/").some((part) => !part || part === "." || part === "..")) return "invalid_path";
  if (!EXTENSIONS.has(extension)) return "unsupported_file_type";
  return null;
}

async function readPluginFile(root, name) {
  const resolved = await realpath(path.join(root, name)).catch(() => { throw "file_unreadable"; });
  const relative = path.relative(root, resolved);
  if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) throw "invalid_path";
  const info = await stat(resolved).catch(() => { throw "file_unreadable"; });
  if (!info.isFile()) throw "file_unreadable";
  if (info.size > LIMITS.fileBytes) throw "file_too_large";
  const handle = await open(resolved, "r").catch(() => { throw "file_unreadable"; });
  try {
    const bytes = Buffer.alloc(LIMITS.fileBytes + 1);
    const { bytesRead } = await handle.read(bytes, 0, bytes.length, 0);
    if (bytesRead > LIMITS.fileBytes) throw "file_too_large";
    return bytes.subarray(0, bytesRead);
  } finally {
    await handle.close();
  }
}

async function readConfined(root, name, cap) {
  const resolved = await realpath(path.join(root, name));
  const relative = path.relative(root, resolved);
  if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) throw new Error("unconfined");
  const info = await stat(resolved);
  if (!info.isFile() || info.size > cap) throw new Error("manifest cap");
  const bytes = await readFile(resolved);
  if (bytes.length > cap) throw new Error("manifest cap");
  return bytes;
}

function validImageMagic(name, bytes) {
  const extension = name.split(".").pop()?.toLowerCase();
  if (extension === "png") return bytes.length >= 8 && bytes.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]));
  if (extension === "webp") return bytes.length >= 12 && bytes.subarray(0, 4).toString() === "RIFF" && bytes.subarray(8, 12).toString() === "WEBP";
  return true;
}

export function snapshotDigest(manifest) {
  return sha256(canonical({
    api: manifest.api,
    id: manifest.id,
    version: manifest.version,
    entry: manifest.entry,
    slots: manifest.slots,
    capabilities: manifest.capabilities,
    files: Object.entries(manifest.files),
  }));
}

function canonical(value) {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value instanceof Map) return canonical(Object.fromEntries(value));
  if (object(value)) return `{${Object.keys(value).sort().map((key) => `${JSON.stringify(key)}:${canonical(value[key])}`).join(",")}}`;
  return JSON.stringify(value);
}

function parseJson(text) {
  let index = 0;
  const whitespace = () => { while (/\s/.test(text[index] ?? "")) index += 1; };
  function value() {
    whitespace();
    const char = text[index];
    if (char === "{") return objectValue();
    if (char === "[") return arrayValue();
    if (char === '"') return stringValue();
    if (text.startsWith("true", index)) { index += 4; return true; }
    if (text.startsWith("false", index)) { index += 5; return false; }
    if (text.startsWith("null", index)) { index += 4; return null; }
    const match = text.slice(index).match(/^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/);
    if (!match) throw new Error("invalid JSON value");
    index += match[0].length;
    const number = Number(match[0]);
    if (!Number.isFinite(number)) throw new Error("invalid JSON number");
    return /[.eE]/.test(match[0]) ? new Number(number) : number;
  }
  function stringValue() {
    const start = index;
    index += 1;
    let escaped = false;
    while (index < text.length) {
      const char = text[index];
      index += 1;
      if (escaped) { escaped = false; continue; }
      if (char === "\\") { escaped = true; continue; }
      if (char === '"') return JSON.parse(text.slice(start, index));
      if (char.charCodeAt(0) < 0x20) throw new Error("invalid JSON string");
    }
    throw new Error("unterminated JSON string");
  }
  function objectValue() {
    const result = Object.create(null);
    index += 1;
    whitespace();
    if (text[index] === "}") { index += 1; return result; }
    while (index < text.length) {
      whitespace();
      if (text[index] !== '"') throw new Error("invalid JSON object key");
      const key = stringValue();
      whitespace();
      if (text[index] !== ":") throw new Error("invalid JSON object separator");
      index += 1;
      result[key] = value();
      whitespace();
      if (text[index] === "}") { index += 1; return result; }
      if (text[index] !== ",") throw new Error("invalid JSON object delimiter");
      index += 1;
    }
    throw new Error("unterminated JSON object");
  }
  function arrayValue() {
    const result = [];
    index += 1;
    whitespace();
    if (text[index] === "]") { index += 1; return result; }
    while (index < text.length) {
      result.push(value());
      whitespace();
      if (text[index] === "]") { index += 1; return result; }
      if (text[index] !== ",") throw new Error("invalid JSON array delimiter");
      index += 1;
    }
    throw new Error("unterminated JSON array");
  }
  const result = value();
  whitespace();
  if (index !== text.length) throw new Error("trailing JSON input");
  return result;
}

function dedupe(errors) {
  const seen = new Set();
  return errors.filter((item) => {
    const key = `${item.code}:${item.message}:${item.plugin_id ?? ""}`;
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}
