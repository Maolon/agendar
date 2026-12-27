import { tx } from "../i18n";
import { useCallback, useEffect, useState } from "react";
import type { AgendarClient } from "../api/client";
import { useClient } from "../api/store";
import type { BlobRef } from "../api/types";

export interface BlobView {
  phase: "loading" | "ready" | "error";
  mime?: string;
  text?: string;
  token?: string;
  issuedAt?: number;
  message?: string;
}

const LOADING: BlobView = { phase: "loading" };

export const BLOB_CACHE_TTL_MS = 45_000;
export const BLOB_CACHE_LIMIT = 256;

interface CachedBlob {
  mime: string;
  token: string;
  at: number;
}

const caches = new WeakMap<AgendarClient, Map<string, CachedBlob>>();

function identity(blob: BlobRef | undefined): string {
  return blob ? `${blob.sha256}:${blob.ext}` : "";
}

function cacheFor(client: AgendarClient): Map<string, CachedBlob> {
  let cache = caches.get(client);
  if (!cache) {
    cache = new Map();
    caches.set(client, cache);
  }
  return cache;
}

function lookup(client: AgendarClient, project: string, key: string): CachedBlob | null {
  const cache = caches.get(client);
  const id = `${project}:${key}`;
  const entry = cache?.get(id);
  if (!cache || !entry) return null;
  cache.delete(id);
  if (Date.now() - entry.at >= BLOB_CACHE_TTL_MS) return null;
  cache.set(id, entry);
  return entry;
}

function remember(client: AgendarClient, project: string, key: string, mime: string, token: string): void {
  const cache = cacheFor(client);
  const id = `${project}:${key}`;
  cache.delete(id);
  cache.set(id, { mime, token, at: Date.now() });
  while (cache.size > BLOB_CACHE_LIMIT) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
}

function forget(client: AgendarClient, project: string, key: string): void {
  caches.get(client)?.delete(`${project}:${key}`);
}

export function cachedBlobCount(client: AgendarClient): number {
  return caches.get(client)?.size ?? 0;
}

function initialView(
  client: AgendarClient,
  project: string,
  blob: BlobRef | undefined,
  attempt: number,
  enabled: boolean,
): BlobView {
  if (!enabled) return LOADING;
  if (!blob) return { phase: "error", message: tx("blob.none") };
  if (attempt > 0) return LOADING;
  const hit = lookup(client, project, identity(blob));
  return hit ? { phase: "ready", mime: hit.mime, token: hit.token, issuedAt: hit.at } : LOADING;
}

interface Shown {
  client: AgendarClient;
  request: string;
  view: BlobView;
}

export function useBlob(project: string, blob: BlobRef | undefined, attempt = 0, enabled = true): BlobView {
  const client = useClient();
  const key = identity(blob);
  const request = `${project}\n${key}\n${attempt}\n${enabled ? 1 : 0}`;
  const [shown, setShown] = useState<Shown>(() => ({
    client,
    request,
    view: initialView(client, project, blob, attempt, enabled),
  }));
  let current = shown;
  if (shown.client !== client || shown.request !== request) {
    current = { client, request, view: initialView(client, project, blob, attempt, enabled) };
    setShown(current);
  }

  useEffect(() => {
    if (!enabled || !blob) return;
    if (attempt > 0) {
      forget(client, project, key);
    } else {
      const hit = lookup(client, project, key);
      if (hit) {
        setShown((last) =>
          last.client === client && last.request === request && last.view.token === hit.token
            ? last
            : { client, request, view: { phase: "ready", mime: hit.mime, token: hit.token, issuedAt: hit.at } },
        );
        return;
      }
    }
    let cancelled = false;
    const show = (view: BlobView) => {
      if (!cancelled) setShown({ client, request, view });
    };
    void client
      .readReport({ project, blob })
      .then((data) => {
        if (cancelled) return;
        const issuedAt = Date.now();
        if (data.media_token !== undefined && data.text === undefined) {
          remember(client, project, key, data.mime, data.media_token);
        }
        show({
          phase: "ready",
          mime: data.mime,
          ...(data.text !== undefined ? { text: data.text } : {}),
          ...(data.media_token !== undefined ? { token: data.media_token, issuedAt } : {}),
        });
      })
      .catch((cause: unknown) => {
        show({
          phase: "error",
          message: cause instanceof Error ? cause.message : tx("rp.failed"),
        });
      });
    return () => {
      cancelled = true;
    };
  }, [client, project, key, attempt, enabled]);

  return current.view;
}

export const STALE_MEDIA_TOKEN_MS = 30_000;
export const MAX_FRESH_MEDIA_ERRORS = 2;

export interface MediaBlobOptions {
  syncRetries?: number;
  retryMs?: number;
}

export interface MediaBlobState {
  view: BlobView;
  broken: boolean;
  syncAttempt: number;
  onLoad: () => void;
  onError: () => void;
}

interface MediaRecovery {
  key: string;
  syncAttempt: number;
  mediaAttempt: number;
  freshErrors: number;
  broken: boolean;
}

function emptyRecovery(key: string): MediaRecovery {
  return { key, syncAttempt: 0, mediaAttempt: 0, freshErrors: 0, broken: false };
}

export function useMediaBlob(
  project: string,
  blob: BlobRef | undefined,
  enabled = true,
  options: MediaBlobOptions = {},
): MediaBlobState {
  const { syncRetries = 0, retryMs = 5_000 } = options;
  const blobKey = `${project}\n${identity(blob)}`;
  const [state, setState] = useState<MediaRecovery>(() => emptyRecovery(blobKey));
  let current = state;
  if (state.key !== blobKey) {
    current = emptyRecovery(blobKey);
    setState(current);
  }

  const attempt = current.syncAttempt + current.mediaAttempt;
  const view = useBlob(project, blob, attempt, enabled && !current.broken);
  const readFailed = view.phase === "error" || (view.phase === "ready" && !view.token);

  useEffect(() => {
    if (!enabled || current.broken || !readFailed || current.syncAttempt >= syncRetries) return;
    const timer = window.setTimeout(() => {
      setState((prev) => {
        const base = prev.key === blobKey ? prev : emptyRecovery(blobKey);
        if (base.broken || base.syncAttempt >= syncRetries) return base;
        return { ...base, syncAttempt: base.syncAttempt + 1 };
      });
    }, retryMs);
    return () => window.clearTimeout(timer);
  }, [enabled, current.broken, readFailed, current.syncAttempt, syncRetries, retryMs, blobKey]);

  const onLoad = useCallback(() => {
    setState((prev) => {
      const base = prev.key === blobKey ? prev : emptyRecovery(blobKey);
      return base.freshErrors === 0 ? base : { ...base, freshErrors: 0 };
    });
  }, [blobKey]);

  const issuedAt = view.issuedAt;
  const onError = useCallback(() => {
    const stale = issuedAt === undefined || Date.now() - issuedAt >= STALE_MEDIA_TOKEN_MS;
    setState((prev) => {
      const base = prev.key === blobKey ? prev : emptyRecovery(blobKey);
      if (base.broken) return base;
      if (stale) {
        return { ...base, mediaAttempt: base.mediaAttempt + 1 };
      }
      if (base.freshErrors < MAX_FRESH_MEDIA_ERRORS) {
        return {
          ...base,
          mediaAttempt: base.mediaAttempt + 1,
          freshErrors: base.freshErrors + 1,
        };
      }
      return { ...base, broken: true };
    });
  }, [blobKey, issuedAt]);

  return { view, broken: current.broken, syncAttempt: current.syncAttempt, onLoad, onError };
}
