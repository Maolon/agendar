import { createContext, startTransition, useCallback, useContext, useReducer, useSyncExternalStore } from "react";
import type { AgendarClient } from "./client";
import { ApiError } from "./client";
import type {
  ChangedEvent,
  HealthEvent,
  NotificationFocus,
  Preferences,
  Snapshot,
  UnblockEvent,
  UpdateEvent,
  UploadEvent,
  NavigateEvent,
} from "./types";

export type StorePhase = "loading" | "ready" | "stale" | "error";

export interface StoreState {
  phase: StorePhase;
  snapshot: Snapshot | null;
  error: ApiError | null;
  observedGeneration: number;
  focus: NotificationFocus | null;
  unblock: UnblockEvent | null;
  change: { event: ChangedEvent; seq: number } | null;
  navigate: { tab: "about"; seq: number } | { view: "inbox"; seq: number } | null;
}

const INITIAL: StoreState = {
  phase: "loading",
  snapshot: null,
  error: null,
  observedGeneration: 0,
  focus: null,
  unblock: null,
  change: null,
  navigate: null,
};

const FOCUS_BUFFER_LIMIT = 32;

export class SnapshotStore {
  private state: StoreState = INITIAL;
  private readonly listeners = new Set<() => void>();
  private readonly client: AgendarClient;
  private cleanups: (() => void)[] = [];
  private started = false;
  private inflight: Promise<void> | null = null;
  private dirty = false;
  private observedEpoch: string | null = null;
  private observedGeneration = 0;
  private navigationEpoch: string | null = null;
  private lastAppliedSequence = 0;
  private pendingFocus: NotificationFocus[] = [];
  private changeSeq = 0;
  private navigateSeq = 0;

  constructor(client: AgendarClient) {
    this.client = client;
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getState = (): StoreState => this.state;

  start = (): void => {
    if (this.started) return;
    this.started = true;
    void this.attach();
  };

  stop = (): void => {
    this.started = false;
    for (const cleanup of this.cleanups) cleanup();
    this.cleanups = [];
  };

  refresh = async (): Promise<void> => {
    this.dirty = true;
    await this.pump();
  };

  private async attach(): Promise<void> {
    const subscriptions: Promise<() => void>[] = [
      this.client.onChanged((event) => this.onChanged(event)),
      this.client.onHealth((event) => this.onHealth(event)),
      this.client.onUnblock((event) => this.onUnblock(event)),
      this.client.onNotificationFocus((event) => this.onFocusEvent(event)),
      this.client.onUpdate((event) => this.onUpdate(event)),
      this.client.onUpload((event) => this.onUpload(event)),
      this.client.onNavigate((event) => this.onNavigate(event)),
    ];
    const results = await Promise.allSettled(subscriptions);
    const cleanups: (() => void)[] = [];
    for (const result of results) {
      if (result.status === "fulfilled") cleanups.push(result.value);
    }
    if (typeof window !== "undefined" && typeof document !== "undefined") {
      const onReturn = () => {
        if (document.visibilityState === "visible") void this.refresh();
      };
      window.addEventListener("focus", onReturn);
      document.addEventListener("visibilitychange", onReturn);
      cleanups.push(() => {
        window.removeEventListener("focus", onReturn);
        document.removeEventListener("visibilitychange", onReturn);
      });
    }
    if (this.started) this.cleanups.push(...cleanups);
    else for (const cleanup of cleanups) cleanup();
    if (!this.started) return;
    await this.refresh();
  }

  private set(patch: Partial<StoreState>): void {
    this.state = { ...this.state, ...patch };
    for (const listener of this.listeners) listener();
  }

  private onChanged(event: ChangedEvent): void {
    if (this.observedEpoch !== null && event.epoch !== this.observedEpoch) {
      this.observedGeneration = event.generation;
    } else {
      this.observedGeneration = Math.max(this.observedGeneration, event.generation);
    }
    this.observedEpoch = event.epoch;
    this.changeSeq += 1;
    this.set({ change: { event, seq: this.changeSeq } });
    this.dirty = true;
    void this.pump();
  }

  private onHealth(event: HealthEvent): void {
    const snapshot = this.state.snapshot;
    if (!snapshot) return;
    this.set({
      snapshot: {
        ...snapshot,
        local: { ...snapshot.local, health: event.health, diagnostics: event.diagnostics },
      },
    });
  }

  private onUpdate(event: UpdateEvent): void {
    const snapshot = this.state.snapshot;
    if (!snapshot) return;
    this.set({ snapshot: { ...snapshot, update: event.update } });
  }

  private onUpload(event: UploadEvent): void {
    const snapshot = this.state.snapshot;
    if (!snapshot) return;
    const { upload: _previous, ...local } = snapshot.local;
    this.set({ snapshot: { ...snapshot, local: event.upload ? { ...local, upload: event.upload } : local } });
  }

  private onNavigate(event: NavigateEvent): void {
    if (event.view === "inbox") {
      this.navigateSeq += 1;
      this.set({ navigate: { view: "inbox", seq: this.navigateSeq } });
      return;
    }
    if (event.view !== "settings" || event.tab !== "about") return;
    this.navigateSeq += 1;
    this.set({ navigate: { tab: event.tab, seq: this.navigateSeq } });
  }

  clearNavigate = (): void => {
    if (this.state.navigate) this.set({ navigate: null });
  };

  private onUnblock(event: UnblockEvent): void {
    this.set({ unblock: event });
  }

  clearUnblock = (): void => {
    if (this.state.unblock) this.set({ unblock: null });
  };

  private onFocusEvent(event: NotificationFocus): void {
    if (this.navigationEpoch && event.navigation_epoch === this.navigationEpoch) {
      if (event.sequence > this.lastAppliedSequence) {
        this.set({ focus: newestFocus(this.state.focus, event) });
      }
      return;
    }
    if (event.navigation_epoch !== this.navigationEpoch) {
      this.pendingFocus.push(event);
      if (this.pendingFocus.length > FOCUS_BUFFER_LIMIT) this.pendingFocus.shift();
    }
  }

  acknowledgeFocus = (sequence: number): void => {
    this.lastAppliedSequence = Math.max(this.lastAppliedSequence, sequence);
    if (this.state.focus && this.state.focus.sequence <= this.lastAppliedSequence) {
      this.set({ focus: null });
    }
  };

  applyPreferences = (preferences: Preferences): void => {
    const snapshot = this.state.snapshot;
    if (!snapshot) return;
    this.set({ snapshot: { ...snapshot, preferences } });
  };

  private async pump(): Promise<void> {
    if (this.inflight) return this.inflight;
    this.inflight = (async () => {
      try {
        for (let fetches = 0; fetches < 2; fetches += 1) {
          this.dirty = false;
          const ok = await this.fetchOnce();
          if (!ok) return;
          const applied = this.state.snapshot;
          const behind =
            applied === null ||
            applied.epoch !== this.observedEpoch ||
            this.observedGeneration > applied.generation;
          if (!this.dirty && !behind) return;
        }
      } finally {
        this.inflight = null;
      }
      if (this.dirty) void this.pump();
    })();
    return this.inflight;
  }

  private async fetchOnce(): Promise<boolean> {
    try {
      const response = await this.client.getSnapshot();
      if (this.observedEpoch !== null && response.epoch !== this.observedEpoch) {
        return true;
      }
      if (response.generation < this.observedGeneration) {
        return true;
      }
      this.applySnapshot(response);
      return true;
    } catch (error) {
      const apiError =
        error instanceof ApiError
          ? error
          : new ApiError({
              code: "E_IO",
              message: error instanceof Error ? error.message : "Cannot reach the app.",
              hint: "Check that Agendar is running, then refresh.",
              retryable: true,
            });
      if (this.state.snapshot) {
        this.set({ phase: "stale", error: apiError });
      } else {
        this.set({ phase: "error", error: apiError });
      }
      return false;
    }
  }

  private applySnapshot(snapshot: Snapshot): void {
    this.observedEpoch = snapshot.epoch;
    this.observedGeneration = snapshot.generation;
    const epochChanged =
      this.navigationEpoch !== null && this.navigationEpoch !== snapshot.navigation_epoch;
    if (epochChanged) {
      this.pendingFocus = [];
      this.lastAppliedSequence = 0;
    }
    this.navigationEpoch = snapshot.navigation_epoch;

    const candidates = [...this.pendingFocus, ...(snapshot.notification_focus ? [snapshot.notification_focus] : [])];
    this.pendingFocus = [];
    let focus = this.state.focus;
    for (const candidate of candidates) {
      if (candidate.navigation_epoch !== this.navigationEpoch) continue;
      if (candidate.sequence <= this.lastAppliedSequence) continue;
      focus = newestFocus(focus, candidate);
    }
    this.set({
      snapshot,
      phase: "ready",
      focus,
      error: null,
    });
  }
}

function newestFocus(
  current: NotificationFocus | null,
  candidate: NotificationFocus,
): NotificationFocus | null {
  if (!current) return candidate;
  if (current.navigation_epoch !== candidate.navigation_epoch) return candidate;
  return candidate.sequence > current.sequence ? candidate : current;
}

export const ClientContext = createContext<AgendarClient | null>(null);
export const StoreContext = createContext<SnapshotStore | null>(null);

export function useClient(): AgendarClient {
  const client = useContext(ClientContext);
  if (!client) throw new Error("AgendarClient is not available in this tree");
  return client;
}

export function useGuardedStoreState(store: SnapshotStore, isTransitioning: () => boolean): StoreState {
  const [, rerender] = useReducer((count: number) => count + 1, 0);
  const subscribe = useCallback(
    (listener: () => void) =>
      store.subscribe(() => {
        if (isTransitioning()) startTransition(rerender);
        else listener();
      }),
    [store, isTransitioning],
  );
  return useSyncExternalStore(subscribe, store.getState, store.getState);
}
