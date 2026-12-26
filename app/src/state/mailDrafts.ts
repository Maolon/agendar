import type { DraftImage } from "../components/MailComposer";
import { clearDraftFiles, putDraftFiles, readDraftFiles, removeDraftFiles } from "./draftFiles";
import type { ThreadChoice } from "./threadLinks";

export interface StoredDraftHandoff {
  target: ThreadChoice;
  hops: number;
}

export interface StoredMailDraft {
  body: string;
  drafts: DraftImage[];
  files?: File[];
  pendingFiles?: string[];
  reportIds: string[];
  threadRefs: ThreadChoice[];
  handoff: StoredDraftHandoff | null;
  updatedAt: number;
}

export interface StoredChannelMetaDraft {
  project?: string;
  node: string;
  tags: string[];
  updatedAt: number;
}

const MAIL_DRAFTS_STORAGE_KEY = "agendar.mail.drafts.v1";
const CHANNEL_META_STORAGE_KEY = "agendar.mail.channel_meta.v1";
const MAX_STORED_DRAFTS = 32;

const memoryDrafts = new Map<string, StoredMailDraft>();
const restoring = new Map<string, Promise<RestoredDraftFiles>>();
const memoryChannelMeta = new Map<string, StoredChannelMetaDraft>();
let hydratedDrafts = false;
let hydratedChannelMeta = false;

export interface RestoredDraftFiles {
  files: File[];
  lost: string[];
}

export function mailDraftKey(vault: string, project: string, threadId?: string): string {
  return threadId ? `${vault}:reply:${project}:${threadId}` : `${vault}:new:${project}`;
}

export function channelMetaDraftKey(vault: string, project: string): string {
  return `${vault}:channel:${project}`;
}

export function isMailDraftEmpty(
  draft: Omit<StoredMailDraft, "updatedAt">,
): boolean {
  return (
    draft.body.length === 0 &&
    !draft.files?.length &&
    !draft.pendingFiles?.length &&
    draft.drafts.length === 0 &&
    draft.reportIds.length === 0 &&
    draft.threadRefs.length === 0 &&
    draft.handoff === null
  );
}

export function maxDraftImageSeq(drafts: readonly DraftImage[]): number {
  let max = 0;
  for (const d of drafts) {
    const m = /^d(\d+)$/.exec(d.id);
    if (m) {
      const n = Number(m[1]);
      if (Number.isFinite(n) && n > max) max = n;
    }
  }
  return max;
}

function getStorage(): Storage | null {
  try {
    return typeof window !== "undefined" && window.localStorage ? window.localStorage : null;
  } catch {
    return null;
  }
}

function isValidDraftImage(value: unknown): value is DraftImage {
  if (!value || typeof value !== "object") return false;
  const d = value as Record<string, unknown>;
  return (
    typeof d.id === "string" &&
    typeof d.original === "string" &&
    typeof d.dataUrl === "string" &&
    (d.ext === "png" || d.ext === "jpg" || d.ext === "webp") &&
    Array.isArray(d.shapes)
  );
}

function isValidThreadChoice(value: unknown): value is ThreadChoice {
  if (!value || typeof value !== "object") return false;
  const t = value as Record<string, unknown>;
  return (
    typeof t.project === "string" &&
    typeof t.projectTitle === "string" &&
    typeof t.threadId === "string" &&
    typeof t.title === "string"
  );
}

function hydrateMailDrafts(): void {
  if (hydratedDrafts) return;
  hydratedDrafts = true;
  const storage = getStorage();
  if (!storage) return;
  try {
    const raw = storage.getItem(MAIL_DRAFTS_STORAGE_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return;
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!value || typeof value !== "object") continue;
      const v = value as Record<string, unknown>;
      const body = typeof v.body === "string" ? v.body : "";
      const drafts = Array.isArray(v.drafts) ? v.drafts.filter(isValidDraftImage) : [];
      const reportIds = Array.isArray(v.reportIds)
        ? v.reportIds.filter((id): id is string => typeof id === "string")
        : [];
      const threadRefs = Array.isArray(v.threadRefs) ? v.threadRefs.filter(isValidThreadChoice) : [];
      let handoff: StoredDraftHandoff | null = null;
      if (v.handoff && typeof v.handoff === "object") {
        const h = v.handoff as Record<string, unknown>;
        if (isValidThreadChoice(h.target) && typeof h.hops === "number" && Number.isFinite(h.hops)) {
          handoff = { target: h.target, hops: h.hops };
        }
      }
      const updatedAt = typeof v.updatedAt === "number" && Number.isFinite(v.updatedAt) ? v.updatedAt : 0;
      const pendingFiles = Array.isArray(v.fileNames)
        ? v.fileNames.filter((name): name is string => typeof name === "string")
        : [];
      const entry: StoredMailDraft = {
        body, drafts, reportIds, threadRefs, handoff, updatedAt,
        ...(pendingFiles.length ? { pendingFiles } : {}),
      };
      if (!isMailDraftEmpty(entry)) memoryDrafts.set(key, entry);
    }
  } catch {
  }
}

function hydrateChannelMeta(): void {
  if (hydratedChannelMeta) return;
  hydratedChannelMeta = true;
  const storage = getStorage();
  if (!storage) return;
  try {
    const raw = storage.getItem(CHANNEL_META_STORAGE_KEY);
    if (!raw) return;
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return;
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!value || typeof value !== "object") continue;
      const v = value as Record<string, unknown>;
      const node = typeof v.node === "string" ? v.node : "";
      const tags = Array.isArray(v.tags) ? v.tags.filter((t): t is string => typeof t === "string") : [];
      const updatedAt = typeof v.updatedAt === "number" && Number.isFinite(v.updatedAt) ? v.updatedAt : 0;
      const project = typeof v.project === "string" ? v.project : "";
      if (node || tags.length > 0 || project) {
        memoryChannelMeta.set(key, { node, tags, updatedAt, ...(project ? { project } : {}) });
      }
    }
  } catch {
  }
}

function pruneOldest<T extends { updatedAt: number }>(map: Map<string, T>, dropped?: (key: string) => void): void {
  while (map.size > MAX_STORED_DRAFTS) {
    let oldestKey: string | null = null;
    let oldestAt = Infinity;
    for (const [k, v] of map.entries()) {
      if (v.updatedAt < oldestAt) {
        oldestAt = v.updatedAt;
        oldestKey = k;
      }
    }
    if (oldestKey === null) break;
    map.delete(oldestKey);
    dropped?.(oldestKey);
  }
}

function storedForm({ files, pendingFiles, ...draft }: StoredMailDraft): object {
  const fileNames = [...(pendingFiles ?? []), ...(files ?? []).map((file) => file.name)];
  return fileNames.length ? { ...draft, fileNames } : draft;
}

function persistMailDrafts(): void {
  const storage = getStorage();
  if (!storage) return;
  if (memoryDrafts.size === 0) {
    try {
      storage.removeItem(MAIL_DRAFTS_STORAGE_KEY);
    } catch {
    }
    return;
  }

  const entries = Array.from(memoryDrafts.entries()).sort((a, b) => b[1].updatedAt - a[1].updatedAt);
  for (let limit = entries.length; limit >= 1; limit -= 1) {
    const obj: Record<string, object> = {};
    for (const [k, v] of entries.slice(0, limit)) obj[k] = storedForm(v);
    try {
      storage.setItem(MAIL_DRAFTS_STORAGE_KEY, JSON.stringify(obj));
      return;
    } catch {
    }
  }

  const lite: Record<string, object> = {};
  for (const [k, v] of entries) {
    const stripped: StoredMailDraft = { ...v, drafts: [] };
    if (!isMailDraftEmpty(stripped)) lite[k] = storedForm(stripped);
  }
  try {
    if (Object.keys(lite).length === 0) storage.removeItem(MAIL_DRAFTS_STORAGE_KEY);
    else storage.setItem(MAIL_DRAFTS_STORAGE_KEY, JSON.stringify(lite));
  } catch {
  }
}

function persistChannelMeta(): void {
  const storage = getStorage();
  if (!storage) return;
  try {
    if (memoryChannelMeta.size === 0) {
      storage.removeItem(CHANNEL_META_STORAGE_KEY);
      return;
    }
    const obj: Record<string, StoredChannelMetaDraft> = {};
    for (const [k, v] of memoryChannelMeta.entries()) obj[k] = v;
    storage.setItem(CHANNEL_META_STORAGE_KEY, JSON.stringify(obj));
  } catch {
  }
}

export function hasMailDraft(key: string): boolean {
  hydrateMailDrafts();
  return memoryDrafts.has(key);
}

export function loadMailDraft(key: string): StoredMailDraft | null {
  hydrateMailDrafts();
  const hit = memoryDrafts.get(key);
  if (!hit) return null;
  return {
    body: hit.body,
    ...(hit.files?.length ? { files: [...hit.files] } : {}),
    ...(hit.pendingFiles?.length ? { pendingFiles: [...hit.pendingFiles] } : {}),
    drafts: hit.drafts.map((d) => ({ ...d, shapes: [...d.shapes] })),
    reportIds: [...hit.reportIds],
    threadRefs: hit.threadRefs.map((r) => ({ ...r })),
    handoff: hit.handoff ? { target: { ...hit.handoff.target }, hops: hit.handoff.hops } : null,
    updatedAt: hit.updatedAt,
  };
}

export function restoreDraftFiles(key: string): Promise<RestoredDraftFiles> {
  const running = restoring.get(key);
  if (running) return running;
  const restore = readDraftFiles(key)
    .then((files) => {
      const hit = memoryDrafts.get(key);
      if (!hit?.pendingFiles?.length) return { files: [], lost: [] };
      const { pendingFiles, ...draft } = hit;
      const lost = pendingFiles.filter((name) => !files.some((file) => file.name === name));
      const all = [...files, ...(hit.files ?? [])];
      const next: StoredMailDraft = { ...draft, ...(all.length ? { files: all } : {}) };
      if (isMailDraftEmpty(next)) memoryDrafts.delete(key);
      else memoryDrafts.set(key, next);
      if (hit.files?.length) void putDraftFiles(key, all);
      persistMailDrafts();
      return { files, lost };
    })
    .finally(() => restoring.delete(key));
  restoring.set(key, restore);
  return restore;
}

function keepFiles(key: string, before: readonly File[], after: readonly File[]): void {
  if (before.length === after.length && before.every((file, index) => file === after[index])) return;
  if (after.length) void putDraftFiles(key, after);
  else void removeDraftFiles(key);
}

export function saveMailDraft(
  key: string,
  input: Omit<StoredMailDraft, "updatedAt" | "pendingFiles">,
): void {
  hydrateMailDrafts();
  const before = memoryDrafts.get(key);
  const pendingFiles = before?.pendingFiles ?? [];
  const draft = { ...input, pendingFiles };
  if (!pendingFiles.length) keepFiles(key, before?.files ?? [], draft.files ?? []);
  if (isMailDraftEmpty(draft)) {
    if (memoryDrafts.delete(key)) persistMailDrafts();
    return;
  }
  memoryDrafts.set(key, {
    body: draft.body,
    ...(draft.files?.length ? { files: [...draft.files] } : {}),
    ...(pendingFiles.length ? { pendingFiles } : {}),
    drafts: draft.drafts.map((d) => ({ ...d, shapes: [...d.shapes] })),
    reportIds: [...draft.reportIds],
    threadRefs: draft.threadRefs.map((r) => ({ ...r })),
    handoff: draft.handoff ? { target: { ...draft.handoff.target }, hops: draft.handoff.hops } : null,
    updatedAt: Date.now(),
  });
  pruneOldest(memoryDrafts, (dropped) => void removeDraftFiles(dropped));
  persistMailDrafts();
}

export function clearMailDraft(key: string): void {
  hydrateMailDrafts();
  const hit = memoryDrafts.get(key);
  if (hit?.files?.length || hit?.pendingFiles?.length) void removeDraftFiles(key);
  if (memoryDrafts.delete(key)) persistMailDrafts();
}

export function loadChannelMetaDraft(key: string): StoredChannelMetaDraft | null {
  hydrateChannelMeta();
  const hit = memoryChannelMeta.get(key);
  return hit ? { ...hit, tags: [...hit.tags] } : null;
}

export function saveChannelMetaDraft(key: string, node: string, tags: readonly string[], project?: string): void {
  hydrateChannelMeta();
  if (!node && tags.length === 0 && !project) {
    if (memoryChannelMeta.delete(key)) persistChannelMeta();
    return;
  }
  memoryChannelMeta.set(key, { node, tags: [...tags], updatedAt: Date.now(), ...(project ? { project } : {}) });
  pruneOldest(memoryChannelMeta);
  persistChannelMeta();
}

export function clearChannelMetaDraft(key: string): void {
  hydrateChannelMeta();
  if (memoryChannelMeta.delete(key)) persistChannelMeta();
}

export function clearAllMailDrafts(): void {
  void clearDraftFiles();
  restoring.clear();
  memoryDrafts.clear();
  memoryChannelMeta.clear();
  hydratedDrafts = false;
  hydratedChannelMeta = false;
  const storage = getStorage();
  if (!storage) return;
  try {
    storage.removeItem(MAIL_DRAFTS_STORAGE_KEY);
    storage.removeItem(CHANNEL_META_STORAGE_KEY);
  } catch {
  }
}

export function resetMailDraftMemoryForTest(): void {
  restoring.clear();
  memoryDrafts.clear();
  memoryChannelMeta.clear();
  hydratedDrafts = false;
  hydratedChannelMeta = false;
}
