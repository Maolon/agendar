import { Skeleton } from "./components/Skeleton";
import { crossfade } from "./motion/crossfade";
import { needQuestion } from "./i18n/msg";
import { I18nProvider, tx } from "./i18n";
import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import type { AgendarClient, Surface } from "./api/client";
import { decisionGuard, formatDayClock, newRequestId, optionById } from "./api/format";
import { ClientContext, StoreContext, type SnapshotStore, useGuardedStoreState } from "./api/store";
import type {
  AnswerDecisionData,
  DecisionState,
  LayoutMode,
  NeedsYouItem,
  ProjectState,
  ReportState,
  ThemePack,
} from "./api/types";
import { ErrorState } from "./components/ErrorState";
import { graphNodeElementId } from "./components/Graph";
import { ReportPanel } from "./components/Report";
import { Setup } from "./components/Setup";
import { Shell } from "./components/Shell";
import { sidebarRows } from "./components/Sidebar";
import { Toast, type ToastAction, type ToastMessage } from "./components/Toast";
import { TrayPopover } from "./components/TrayPopover";
import { useKeyboard } from "./hooks/useKeyboard";
import { useWindowChrome } from "./hooks/useWindowChrome";
import { useAnswerAction } from "./state/answer";
import { useMotionAllowed, usePulseFeed } from "./state/motion";
import { MotionProvider, PresenceSurface, useTransitionGuard, useViewTransition, viewTransitionKey, ViewStage } from "./motion";
import { openedMessage } from "./state/setup";
import { applySkinToDocument, isPackSkin } from "./state/themes";
import { resolveStudioPack } from "./studio/packs";
import {
  SnoozeContext,
  activeNeeds,
  isDismissed,
  snoozeOffers,
  snoozedUntil,
  type SnoozeApi,
  type SnoozeChoice,
} from "./state/snooze";
import type { SearchTarget } from "./state/search";
import { initialUiState, uiReducer, type InboxSelection, type Selection, type UiState } from "./state/ui";
import { loadLastPage, saveLastPage, saveProjectPage, withRememberedTab } from "./state/lastPage";
import { DeepLinkContext, type OpenDeepLink } from "./state/deepLinks";
import { safeHref } from "./state/markdown";
import { InboxNavContext, type OpenInbox } from "./state/mailbox";
import type { MessageKey } from "./i18n/messages";
import { Brief } from "./views/Brief";
import { Decision } from "./views/Decision";
import { Delivery } from "./views/Delivery";
import { Project } from "./views/Project";
import { Resources } from "./views/Resources";
import { MailboxView } from "./views/MailboxView";
import { Settings } from "./views/Settings";
import { Rescue } from "./views/Rescue";
import { StudioShell } from "./views/StudioShell";

const SNOOZED_TOAST: Record<SnoozeChoice, MessageKey> = {
  hour: "snooze.done.hour",
  tomorrow: "snooze.done.tomorrow",
  week: "snooze.done.week",
};

interface AppProps {
  client: AgendarClient;
  store: SnapshotStore;
  surface: Surface;
}

const SETUP_CODES = new Set(["E_CONTEXT", "E_NOT_CONFIGURED", "E_SETUP_REQUIRED"]);

export function decisionForNeed(
  project: ProjectState | undefined,
  need: NeedsYouItem,
): DecisionState | undefined {
  if (!project) return undefined;
  const direct = project.decisions[need.source];
  if (direct) return direct;
  const assumed = project.receipts[need.source];
  if (assumed) return project.decisions[assumed.ask];
  if (need.node) {
    const candidates = Object.values(project.decisions).filter(
      (decision) =>
        decision.node === need.node &&
        (decision.lifecycle === "open" || decision.lifecycle === "defaulted"),
    );
    if (candidates.length === 1) return candidates[0];
  }
  return undefined;
}

export function App({ client, store, surface }: AppProps) {
  const transitions = useTransitionGuard();
  const state = useGuardedStoreState(store, transitions.isTransitioning);
  const [ui, dispatch] = useReducer(uiReducer, surface, (of): UiState =>
    of === "popover" ? initialUiState : { ...initialUiState, selection: loadLastPage() },
  );
  useEffect(() => {
    if (surface === "popover") return;
    saveLastPage(ui.selection);
    if (ui.selection?.kind === "project") saveProjectPage(ui.selection.id, { tab: ui.selection.tab ?? "radar" });
  }, [surface, ui.selection]);
  const stage = useViewTransition(ui.selection);
  const [toast, setToast] = useState<ToastMessage | null>(null);
  const [configuredVault, setConfiguredVault] = useState<string | null>(null);
  const toastTimer = useRef<number | null>(null);
  const toastSeq = useRef(0);
  const searchRef = useRef<HTMLInputElement | null>(null);
  const chrome = useWindowChrome(client, true);
  const markedRef = useRef<Set<string>>(new Set());
  const previousNeeds = useRef<string[]>([]);
  const reviewPrimary = useRef<(() => void) | null>(null);
  const [searchReport, setSearchReport] = useState<{ project: string; report: ReportState } | null>(null);
  const revealFrame = useRef<number | null>(null);

  const snapshot = state.snapshot;
  const restoreChecked = useRef(surface === "popover");
  useEffect(() => {
    if (restoreChecked.current || !snapshot) return;
    restoreChecked.current = true;
    const slug = ui.selection?.kind === "project" ? ui.selection.id : ui.selection?.kind === "inbox" ? ui.selection.project : undefined;
    if (slug && !snapshot.state.projects[slug]) dispatch({ type: "select", selection: null });
  }, [snapshot, ui.selection]);
  const canMutate = state.phase === "ready" && snapshot !== null;
  const setupRequired =
    state.phase === "error" && state.error !== null && SETUP_CODES.has(state.error.code);
  const setupShown =
    surface !== "popover" &&
    (setupRequired || (configuredVault !== null && snapshot !== null));
  const restoreMainFocus = useRef(false);
  const motion = useMotionAllowed(
    snapshot?.preferences.motion ?? false,
    state.phase === "ready",
  );
  const pulseFeed = usePulseFeed(state.change, snapshot, motion);
  const skin = snapshot?.preferences.skin;
  const snapshotReady = snapshot !== null;
  const [themePacks, setThemePacks] = useState<ThemePack[] | null>(null);
  const studioPack = resolveStudioPack(snapshot?.preferences.studio_pack, themePacks);
  const studioLayout = surface === "main" && snapshot?.preferences.layout === "studio" && studioPack !== null;
  const awaitingStudio = surface === "main" && snapshot?.preferences.layout === "studio" && themePacks === null;
  const needPacks = isPackSkin(skin) || snapshot?.preferences.layout === "studio" || (snapshot?.preferences.studio_mode ?? "off") !== "off";
  const [studioOverview, setStudioOverview] = useState(false);
  const studioDrawerOpen = studioOverview || ui.selection !== null;

  const answer = useAnswerAction(client, {
    onAnswered: (data) => handleAnswered(data),
    onRefresh: () => void store.refresh(),
  });
  const action = answer.action;

  const showToast = useCallback(
    (
      message: string,
      options?: { tone?: "status" | "alert" | "warn"; action?: ToastAction; duration?: number },
    ) => {
      toastSeq.current += 1;
      setToast({
        id: toastSeq.current,
        message,
        tone: options?.tone ?? "status",
        ...(options?.action ? { action: options.action } : {}),
      });
      if (toastTimer.current) window.clearTimeout(toastTimer.current);
      const duration = options?.duration ?? (options?.action ? 5000 : 2200);
      toastTimer.current = window.setTimeout(() => setToast(null), duration);
    },
    [],
  );

  const confirmLabel = answer.state.confirm?.label;
  useEffect(() => {
    if (confirmLabel) {
      showToast(tx("dc.confirm_toast", { label: confirmLabel }), { tone: "warn", duration: 10 * 60 * 1000 });
      return;
    }
    setToast((current) => (current?.tone === "warn" ? null : current));
  }, [confirmLabel, showToast]);

  useEffect(() => {
    if (surface === "popover") return;
    function onLinkClick(event: MouseEvent): void {
      if (event.defaultPrevented || event.button !== 0) return;
      const target = event.target instanceof Element ? event.target : null;
      const anchor = target?.closest<HTMLAnchorElement>('a[href][target="_blank"]');
      if (!anchor) return;
      const href = anchor.getAttribute("href");
      const url = href ? safeHref(href) : null;
      if (!url) return;
      event.preventDefault();
      void client.openUrl({ url }).catch((cause: unknown) => {
        showToast(cause instanceof Error ? cause.message : tx("mb.send_failed"), { tone: "alert" });
      });
    }
    document.addEventListener("click", onLinkClick);
    return () => document.removeEventListener("click", onLinkClick);
  }, [client, surface, showToast]);

  const writeSnooze = useCallback(
    async (itemId: string, until: string): Promise<string> => {
      const data = await client.snoozeNeed({ request_id: newRequestId(), item_id: itemId, until });
      await store.refresh();
      return data.snoozed_until;
    },
    [client, store],
  );

  const snoozeApi: SnoozeApi | null = snapshot
    ? {
        until: (id) => snoozedUntil(snapshot, id),
        open: ui.snooze_dialog,
        setOpen: (id) => dispatch({ type: "set_snooze_dialog", item: id }),
        offers: (id) => snoozeOffers(snapshot.needs.find((item) => item.id === id)?.snooze_limit),
        snooze: async (id, offer) => {
          try {
            const until = await writeSnooze(id, offer.until);
            dispatch({ type: "set_snooze_dialog", item: null });
            const cut = offer.cut || Date.parse(until) < Date.parse(offer.until);
            showToast(cut ? tx("snooze.done.until", { t: formatDayClock(until) }) : tx(SNOOZED_TOAST[offer.choice]));
          } catch (cause) {
            showToast(cause instanceof Error ? cause.message : tx("tray.failed"), { tone: "alert" });
          }
        },
        dismissed: (id) => isDismissed(snapshot, id),
        dismiss: async (id) => {
          try {
            const data = await client.dismissNeed({ request_id: newRequestId(), item_id: id });
            store.applyPreferences(data.preferences);
            showToast(tx("dismiss.done"));
          } catch (cause) {
            showToast(cause instanceof Error ? cause.message : tx("tray.failed"), { tone: "alert" });
          }
        },
        restore: async (id) => {
          try {
            await writeSnooze(id, snapshot.state.evaluated_at);
            showToast(tx("snooze.restored"));
          } catch (cause) {
            showToast(cause instanceof Error ? cause.message : tx("tray.failed"), { tone: "alert" });
          }
        },
      }
    : null;

  useEffect(() => {
    return () => {
      if (toastTimer.current) window.clearTimeout(toastTimer.current);
    };
  }, []);

  useEffect(() => {
    store.start();
    return () => store.stop();
  }, [store]);

  useEffect(() => {
    const theme = snapshot?.preferences.theme ?? "system";
    if (theme === "system") delete document.documentElement.dataset.theme;
    else document.documentElement.dataset.theme = theme;
  }, [snapshot?.preferences.theme]);

  useEffect(() => {
    if (!snapshotReady) return;
    const onReload = (event: Event) => {
      const detail = (event as CustomEvent<ThemePack[]>).detail;
      if (Array.isArray(detail)) setThemePacks(detail);
    };
    window.addEventListener("agendar:themes-reloaded", onReload);
    return () => window.removeEventListener("agendar:themes-reloaded", onReload);
  }, [snapshotReady]);

  useEffect(() => {
    if (!snapshotReady || !needPacks) return;
    let live = true;
    const keep = (packs: ThemePack[]) => {
      if (live) setThemePacks(packs);
    };
    try {
      client.listThemePacks().then(keep, () => keep([]));
    } catch {
      keep([]);
    }
    return () => {
      live = false;
    };
  }, [client, snapshotReady, skin, needPacks]);

  const reloadPacks = useCallback(async (): Promise<void> => {
    try {
      const packs = await client.listThemePacks();
      setThemePacks(packs);
      window.dispatchEvent(new CustomEvent("agendar:themes-reloaded", { detail: packs }));
    } catch {
    }
  }, [client]);

  useEffect(() => {
    applySkinToDocument(document.documentElement, skin, themePacks ?? []);
  }, [skin, themePacks]);

  useEffect(() => {
    document.documentElement.classList.toggle("still", !motion);
  }, [motion]);

  useEffect(() => {
    if (setupShown) return;
    if (!snapshot || !ui.selection || ui.selection.kind !== "need") return;
    if (markedRef.current.has(ui.selection.id)) return;
    if (typeof document !== "undefined") {
      if (document.visibilityState !== "visible" || !document.hasFocus()) return;
    }
    markedRef.current.add(ui.selection.id);
    void client
      .setPreferences({
        request_id: newRequestId(),
        expected_revision: snapshot.preferences.revision,
        mark_looked: true,
      })
      .then((data) => store.applyPreferences(data.preferences))
      .catch(() => {
      });
  }, [client, setupShown, store, snapshot, ui.selection]);

  useEffect(() => {
    if (setupShown) return;
    const focus = state.focus;
    if (!focus || !snapshot) return;
    if (focus.navigation_epoch !== snapshot.navigation_epoch) {
      store.acknowledgeFocus(focus.sequence);
      return;
    }
    const need = snapshot.needs.find((item) => item.id === focus.item_id);
    if (focus.item_id.startsWith("point:") && snapshot.state.projects[focus.project]?.points?.[focus.item_id.slice(6)]) {
      dispatch({ type: "select", selection: { kind: "project", id: focus.project, point: focus.item_id.slice(6) } });
    } else if (focus.item_id === `project:${focus.project}` && snapshot.state.projects[focus.project]) {
      dispatch({ type: "select", selection: { kind: "project", id: focus.project } });
    } else if (need) {
      dispatch({ type: "select", selection: { kind: "need", id: need.id } });
      scrollRowIntoView({ kind: "need", id: need.id });
    } else if (snapshot.state.projects[focus.project]) {
      dispatch({ type: "select", selection: { kind: "project", id: focus.project } });
      showToast(tx("app.stale_item"));
    } else {
      showToast(tx("app.gone_item"), { tone: "alert" });
    }
    store.acknowledgeFocus(focus.sequence);
  }, [setupShown, showToast, snapshot, state.focus, store]);

  useEffect(() => {
    if (setupShown || !state.navigate) return;
    dispatch({
      type: "select",
      selection: "view" in state.navigate ? { kind: "inbox" } : { kind: "settings", id: state.navigate.tab },
    });
    store.clearNavigate();
  }, [setupShown, state.navigate, store]);

  useEffect(() => {
    if (!restoreMainFocus.current || setupShown || surface === "popover") return;
    restoreMainFocus.current = false;
    if (searchRef.current) {
      searchRef.current.focus();
      return;
    }
    const frame = document.querySelector<HTMLElement>(".win");
    if (!frame) return;
    if (!frame.hasAttribute("tabindex")) frame.tabIndex = -1;
    frame.focus();
  }, [setupShown, surface]);

  useEffect(() => {
    const unblock = state.unblock;
    if (!unblock) return;
    if (unblock.phase === "answered") {
      dispatch({
        type: "unblock_answered",
        play: {
          project: unblock.project,
          from: unblock.from,
          released: unblock.released,
          answer_id: unblock.answer_id,
        },
      });
      showToast(tx("app.receipt_unblock"), {
        action: {
          label: tx("app.see_unblock"),
          onClick: () =>
            dispatch({ type: "select", selection: { kind: "project", id: unblock.project } }),
        },
        duration: 5000,
      });
    } else {
      dispatch({ type: "unblock_acked", answer_id: unblock.answer_id });
      showToast(tx("app.acked"));
    }
    store.clearUnblock();
  }, [showToast, state.unblock, store]);

  useEffect(() => {
    if (!snapshot) return;
    const active = activeNeeds(snapshot);
    const ids = active.map((item) => item.id);
    if (!ui.selection || ui.selection.kind !== "need") {
      previousNeeds.current = ids;
      return;
    }
    const selected = ui.selection.id;
    const openedSnoozed =
      !previousNeeds.current.includes(selected) && snapshot.needs.some((item) => item.id === selected);
    if (ids.includes(selected) || openedSnoozed) {
      previousNeeds.current = ids;
      return;
    }
    const index = previousNeeds.current.indexOf(selected);
    const fallback =
      active[Math.min(Math.max(index, 0), active.length - 1)] ?? active[0] ?? null;
    previousNeeds.current = ids;
    dispatch({
      type: "select",
      selection: fallback ? { kind: "need", id: fallback.id } : null,
    });
  }, [snapshot, ui.selection]);

  const need: NeedsYouItem | undefined =
    ui.selection?.kind === "need" && snapshot
      ? snapshot.needs.find((item) => item.id === ui.selection?.id)
      : undefined;
  const projectState =
    ui.selection?.kind === "project" && snapshot
      ? snapshot.state.projects[ui.selection.id]
      : undefined;
  const decision: DecisionState | undefined =
    need && snapshot ? decisionForNeed(snapshot.state.projects[need.project], need) : undefined;
  const chosenOptionId = decision
    ? (ui.option_by_ask[decision.id] ??
      (decisionGuard(decision) === "confirm"
        ? undefined
        : decision.card.recommended.option))
    : undefined;
  const chosen = decision ? optionById(decision.card, chosenOptionId) : undefined;
  const explicit = decision ? (ui.explicit_selection_by_ask[decision.id] ?? false) : false;
  const plainEnter = canMutate && action.canPlainEnter(decision, chosen);

  const rows = snapshot ? sidebarRows(snapshot, ui.quiet_open) : [];
  const optionCount = decision?.card.options.length ?? 0;

  function scrollRowIntoView(selection: Selection | null): void {
    if (!selection) return;
    const target = `${selection.kind}:${selection.id}`;
    for (const element of document.querySelectorAll<HTMLElement>("[data-row]")) {
      if (element.dataset.row === target) {
        element.scrollIntoView?.({ block: "nearest" });
        return;
      }
    }
  }

  function select(selection: Selection | null): void {
    dispatch({ type: "select", selection });
    scrollRowIntoView(selection);
  }

  function navigate(next: Selection | null, afterSelect?: () => void): void {
    const change = () => {
      select(next);
      afterSelect?.();
    };
    if (viewTransitionKey(next) === stage.key) change();
    else crossfade("page", change);
  }

  const openPage = (next: Selection | null): void => navigate(withRememberedTab(next, ui.selection));

  const openInbox: OpenInbox = (target) => navigate({ kind: "inbox", ...target });

  function reveal(finders: (() => Element | null | undefined)[]): void {
    if (revealFrame.current !== null) window.cancelAnimationFrame(revealFrame.current);
    let frames = 0;
    const tick = () => {
      revealFrame.current = null;
      for (const find of finders) {
        const element = find();
        if (element) {
          element.scrollIntoView?.({ block: "center", behavior: motion ? "smooth" : "auto" });
          return;
        }
      }
      frames += 1;
      if (frames < 120) revealFrame.current = window.requestAnimationFrame(tick);
    };
    revealFrame.current = window.requestAnimationFrame(tick);
  }

  function byData(name: string, value: string): () => Element | null {
    return () =>
      [...document.querySelectorAll<HTMLElement>(`[data-${name}]`)].find(
        (element) => element.getAttribute(`data-${name}`) === value,
      ) ?? null;
  }

  function revealInPlan(project: string, node: string, first?: () => Element | null): void {
    navigate({ kind: "project", id: project }, () => {
      dispatch({ type: "select_graph_node", project, node });
      reveal([...(first ? [first] : []), () => document.getElementById(graphNodeElementId(node))]);
    });
  }

  function openSearchResult(target: SearchTarget): void {
    if (!snapshot) return;
    switch (target.kind) {
      case "need":
        select({ kind: "need", id: target.id });
        return;
      case "project":
        select({ kind: "project", id: target.project });
        return;
      case "step":
        revealInPlan(target.project, `feature:${target.node}`, byData("step-node", target.node));
        return;
      case "thread":
        select({ kind: "inbox", project: target.project, threadId: target.threadId });
        return;
      case "decision": {
        const project = snapshot.state.projects[target.project];
        const need = snapshot.needs.find(
          (item) => item.project === target.project && decisionForNeed(project, item)?.id === target.id,
        );
        if (need) {
          select({ kind: "need", id: need.id });
          return;
        }
        const decision = project?.decisions[target.id];
        if (!decision) select({ kind: "project", id: target.project });
        else if (decision.mode === "assume") revealInPlan(target.project, `decision:${decision.id}`);
        else revealInPlan(target.project, `feature:${decision.node}`, byData("step-node", decision.node));
        return;
      }
      case "report":
        select({ kind: "project", id: target.project });
        setSearchReport({ project: target.project, report: target.report });
        return;
      case "delivery": {
        const need = snapshot.needs.find(
          (item) => item.project === target.project && item.kind === "review" && item.source === target.id,
        );
        if (need) {
          select({ kind: "need", id: need.id });
          return;
        }
        const delivery = snapshot.state.projects[target.project]?.deliveries[target.id];
        if (!delivery) select({ kind: "project", id: target.project });
        else revealInPlan(target.project, `feature:${delivery.node}`, byData("delivery", delivery.id));
        return;
      }
    }
  }

  const openDeepLink: OpenDeepLink = (target) => {
    if (!snapshot) return;
    switch (target.kind) {
      case "decision":
      case "delivery":
      case "step":
        openSearchResult(target);
        return;
      case "report": {
        const report = snapshot.state.projects[target.project]?.reports?.find((item) => item.id === target.id);
        if (report) setSearchReport({ project: target.project, report });
        else select({ kind: "project", id: target.project });
        return;
      }
      case "thread":
        openInbox({ project: target.project, threadId: target.id });
        return;
    }
  };

  useEffect(
    () => () => {
      if (revealFrame.current !== null) window.cancelAnimationFrame(revealFrame.current);
    },
    [],
  );

  function selectOption(optionId: string): void {
    if (!decision) return;
    if (optionId !== chosenOptionId) action.invalidate(decision.id);
    dispatch({ type: "choose_option", ask: decision.id, option: optionId, explicit: true });
  }

  useKeyboard(surface === "popover" || setupShown ? null : {
    openSettings: () => select({ kind: "settings", id: "local" }),
    rows,
    selection: ui.selection,
    select,
    optionCount,
    selectOption: (index) => {
      const option = decision?.card.options[index];
      if (option) selectOption(option.id);
    },
    plainEnterEnabled: plainEnter,
    submit: (source) => {
      if (source === "mod-enter" && need?.kind === "review") {
        reviewPrimary.current?.();
        return;
      }
      if (decision && chosen) {
        void action.submit({ decision, option: chosen, explicit, source, enabled: canMutate });
        return;
      }
      if (source === "mod-enter" && snapshot?.needs[0]) {
        select({ kind: "need", id: snapshot.needs[0].id });
      }
    },
    escape: () => {
      if (ui.report_open) {
        dispatch({ type: "set_report_open", open: false });
        return;
      }
      if (ui.snooze_dialog) {
        dispatch({ type: "set_snooze_dialog", item: null });
        return;
      }
      if (ui.send_back) {
        dispatch({ type: "set_send_back", open: false });
        return;
      }
      if (ui.selection?.kind === "project") {
        const node = ui.selected_graph_node_by_project[ui.selection.id];
        if (node) {
          dispatch({ type: "select_graph_node", project: ui.selection.id, node: null });
          return;
        }
      }
      if (studioLayout) setStudioOverview(false);
      dispatch({ type: "select", selection: null });
    },
    focusSearch: () => {
      searchRef.current?.focus();
      searchRef.current?.select();
    },
    canOpenReport: false,
    openReport: () => undefined,
    scrollRowIntoView,
  });

  function handleAnswered(data: AnswerDecisionData): void {
    if (ui.unblock_play?.answer_id !== data.receipt.id) {
      const listening = Object.values(snapshot?.state.projects ?? {})
        .map((project) => project.listening?.[data.receipt.ask])
        .find(Boolean);
      showToast(
        listening === "waiting"
          ? tx("app.r.waiting")
          : listening === "away"
            ? tx("app.r.away")
            : listening === "connected"
              ? tx("app.r.connected")
              : tx("app.r.pending"),
      );
    }
    if (data.released.length) previousNeeds.current = snapshot?.needs.map((item) => item.id) ?? [];
    void store.refresh();
  }

  function handleResolved(message: string): void {
    showToast(message);
    void store.refresh();
  }

  function openFromTray(need?: NeedsYouItem | null): void {
    void client
      .showMain(need ? { project: need.project, item_id: need.id } : undefined)
      .catch(() => undefined)
      .finally(() => {
        void client.hidePopover().catch(() => undefined);
      });
  }

  function renderView() {
    if (!snapshot) {
      return (
        <div className="view">
          <Skeleton shape="page" label={tx("app.loading")} />
        </div>
      );
    }
    if (ui.selection?.kind === "settings") {
      return (
        <Settings
          key={ui.selection.id}
          snapshot={snapshot}
          themePacks={themePacks}
          initialTab={ui.selection.id === "about" ? "about" : ui.selection.id === "agents" ? "agents" : "general"}
          onPreferences={(preferences) => store.applyPreferences(preferences)}
          onRefresh={() => void store.refresh()}
        />
      );
    }
    if (ui.selection?.kind === "resources") {
      return <div className="view"><Resources now={snapshot.state.evaluated_at} projects={Object.values(snapshot.state.projects)} canMutate={canMutate}
        refresh={()=>void store.refresh()} openProject={id=>navigate({kind:"project",id,tab:"resources"})}/></div>;
    }
    if (ui.selection?.kind === "inbox") {
      return (
        <MailboxView
          snapshot={snapshot}
          selection={ui.selection}
          canMutate={canMutate}
          onNavigate={(next: InboxSelection) => select(next)}
          onOpenProject={(slug) => navigate({ kind: "project", id: slug, tab: "threads" })}
          onOpenStep={(slug, node) => revealInPlan(slug, `feature:${node}`, byData("feat", node))}
          onRefresh={() => store.refresh()}
        />
      );
    }
    const project = need ? snapshot.state.projects[need.project] : undefined;
    if (need && need.kind === "review") {
      const delivery = project?.deliveries[need.source];
      if (!project || !delivery) {
        return (
          <div className="view">
            <h1 className="h">{needQuestion(need)}</h1>
            <p className="muted">
              {tx("app.no_delivery")}
            </p>
            <div className="acts" style={{ justifyContent: "flex-start" }}>
              <button
                type="button"
                className="btn"
                onClick={() => dispatch({ type: "select", selection: null })}
              >
                {tx("app.back_brief")}
              </button>
            </div>
          </div>
        );
      }
      return (
        <Delivery
          key={delivery.id}
          project={project}
          delivery={delivery}
          need={need}
          anchor={snapshot.state.evaluated_at}
          canMutate={canMutate}
          sendBackOpen={ui.send_back}
          onSendBackOpen={(open) => dispatch({ type: "set_send_back", open })}
          onResolved={handleResolved}
          onRefresh={() => void store.refresh()}
          primaryRef={reviewPrimary}
        />
      );
    }
    if (need && need.kind === "rescue") {
      if (!project) {
        return (
          <div className="view">
            <p className="muted-note">{tx("app.project_unavailable", { project: need.project })}</p>
          </div>
        );
      }
      return (
        <Rescue
          project={project}
          need={need}
          anchor={snapshot.state.evaluated_at}
          canMutate={canMutate}
          onResolved={handleResolved}
          onRefresh={() => void store.refresh()}
        />
      );
    }
    if (need && decision && project) {
      return (
        <Decision
          key={decision.id}
          project={project}
          decision={decision}
          need={need}
          anchor={snapshot.state.evaluated_at}
          canMutate={canMutate}
          ui={ui}
          onSelectOption={selectOption}
          action={action}
          onSeeGraph={() => {
            dispatch({ type: "select", selection: { kind: "project", id: need.project } });
            dispatch({
              type: "select_graph_node",
              project: need.project,
              node: `decision:${decision.id}`,
            });
          }}
        />
      );
    }
    if (need && !decision) {
      return (
        <div className="view">
          <h1 className="h">{needQuestion(need)}</h1>
          <p className="muted">
            {tx("app.no_decision")}
          </p>
          <div className="acts" style={{ justifyContent: "flex-start" }}>
            <button
              type="button"
              className="btn"
              onClick={() => dispatch({ type: "select", selection: null })}
            >
              {tx("app.back_brief")}
            </button>
          </div>
        </div>
      );
    }
    if (ui.selection?.kind === "project") {
      if (!projectState) {
        return (
          <div className="view">
            <p className="muted-note">{tx("app.project_not_found", { project: ui.selection.id })}</p>
          </div>
        );
      }
      return (
        <Project
          key={projectState.summary.slug}
          snapshot={snapshot}
          pointFocus={ui.selection.point}
          tab={ui.selection.tab ?? "radar"}
          onTabChange={(next) =>
            dispatch({ type: "select", selection: { kind: "project", id: projectState.summary.slug, tab: next } })
          }
          project={projectState}
          presence={(snapshot.presence ?? []).filter((row) => row.project === projectState.summary.slug)}
          anchor={snapshot.state.evaluated_at}
          canMutate={canMutate}
          agentsOpen={ui.agents_open.has(projectState.summary.slug)}
          onToggleAgents={() =>
            dispatch({ type: "toggle_agents", project: projectState.summary.slug })
          }
          onOpenNeed={(needId) => navigate({ kind: "need", id: needId })}
          onRefresh={() => void store.refresh()}
          selectedNode={ui.selected_graph_node_by_project[projectState.summary.slug]}
          onSelectNode={(node) =>
            dispatch({
              type: "select_graph_node",
              project: projectState.summary.slug,
              node,
            })
          }
          onOpenCard={(needId) => navigate({ kind: "need", id: needId })}
          action={action}
          motion={motion}
          pulses={pulseFeed.pulses}
          pulseToken={pulseFeed.token}
          pulseAges={pulseFeed.ages}
          unblock={ui.unblock_play}
          onUnblockPlayed={(answerId) =>
            dispatch({ type: "unblock_played", answer_id: answerId })
          }
        />
      );
    }
    return (
      <Brief
        snapshot={snapshot}
        onSelect={openPage}
        motion={motion}
        canMutate={canMutate}
        onRefresh={() => void store.refresh()}
        activePack={studioPack ?? undefined}
        onPreferences={(preferences) => store.applyPreferences(preferences)}
        hideStudio={studioLayout || studioPack === null}
      />
    );
  }

  async function setLayout(layout: LayoutMode): Promise<void> {
    if (!snapshot || !canMutate) return;
    try {
      const data = await client.setPreferences({
        request_id: newRequestId(),
        expected_revision: snapshot.preferences.revision,
        layout,
      });
      store.applyPreferences(data.preferences);
    } catch (cause) {
      showToast(cause instanceof Error ? cause.message : tx("sshell.layout_failed"), { tone: "alert" });
      void store.refresh();
    }
  }

  function closeStudioDrawer(): void {
    setStudioOverview(false);
    select(null);
  }

  const setupDetail = (field: string): string | undefined =>
    state.error?.details?.find((detail) => detail.field === field)?.message;

  if (surface === "popover") {
    return (
      <I18nProvider preference={snapshot?.preferences.language}>
      <ClientContext.Provider value={client}>
        <StoreContext.Provider value={store}>
        <SnoozeContext.Provider value={snoozeApi}>
          <MotionProvider enabled={motion} guard={transitions}>
          <div className="app" data-motion={motion ? "on" : "off"}>
            {snapshot ? (
              <TrayPopover
                snapshot={snapshot}
                chrome={chrome}
                canMutate={canMutate}
                onOpen={openFromTray}
                onOpenPoint={(project, id) =>
                  void client.showMain({ project, item_id: `point:${id}` })
                    .catch(() => undefined)
                    .finally(() => void client.hidePopover().catch(() => undefined))
                }
                onOpenProject={(slug) =>
                  void client
                    .showMain({ project: slug, item_id: `project:${slug}` })
                    .catch(() => undefined)
                    .finally(() => void client.hidePopover().catch(() => undefined))
                }
                onAnswered={handleAnswered}
                onNeedsMain={(need, label, guard) =>
                  showToast(
                    guard === "confirm"
                      ? tx("tray.confirm_in_main", { label })
                      : tx("tray.choose_in_main"),
                    {
                      tone: "warn",
                      duration: 10 * 60 * 1000,
                      action: {
                        label: guard === "confirm" ? tx("tray.open_to_confirm") : tx("tray.open_to_choose"),
                        onClick: () => openFromTray(need),
                      },
                    },
                  )
                }
                onRefresh={() => void store.refresh()}
              />
            ) : state.phase === "error" && state.error ? (
              <ErrorState
                title={tx("app.unavailable")}
                message={state.error.message}
                hint={state.error.hint}
                retryable={state.error.retryable}
                onRetry={() => void store.refresh()}
              />
            ) : (
              <Skeleton shape="list" label={tx("shell.loading")} />
            )}
            <Toast toast={toast} />
          </div>
          </MotionProvider>
        </SnoozeContext.Provider>
        </StoreContext.Provider>
      </ClientContext.Provider>
      </I18nProvider>
    );
  }

  if (setupShown) {
    return (
      <I18nProvider preference={snapshot?.preferences.language}>
      <ClientContext.Provider value={client}>
        <StoreContext.Provider value={store}>
          <MotionProvider enabled={motion} guard={transitions}>
          <div className="app" data-motion={motion ? "on" : "off"}>
            <Setup
              configRevision={setupDetail("expected_config_revision")}
              preferencesRevision={
                snapshot?.preferences.revision ?? setupDetail("expected_preferences_revision")
              }
              notificationsConsent={
                snapshot ? snapshot.preferences.notifications === true : undefined
              }
              notificationPermission={snapshot?.local.notifications}
              ready={snapshot !== null}
              resumeVaultPath={configuredVault ?? undefined}
              onConfigured={(_data, folder) => {
                setConfiguredVault(folder);
                void store.refresh();
              }}
              onPreferences={(preferences) => store.applyPreferences(preferences)}
              onRefresh={() => void store.refresh()}
              onOpen={(summary) => {
                restoreMainFocus.current = true;
                setConfiguredVault(null);
                showToast(openedMessage(summary), { duration: 6000 });
              }}
            />
            <Toast toast={toast} />
          </div>
          </MotionProvider>
        </StoreContext.Provider>
      </ClientContext.Provider>
      </I18nProvider>
    );
  }

  if (!snapshot && state.phase === "error" && state.error) {
    return (
      <I18nProvider preference={undefined}>
      <ClientContext.Provider value={client}>
        <StoreContext.Provider value={store}>
          <MotionProvider enabled={motion} guard={transitions}>
          <div className="app" data-motion={motion ? "on" : "off"}>
            <ErrorState
              title={tx("app.unreachable")}
              message={state.error.message}
              hint={state.error.hint}
              retryable={state.error.retryable}
              onRetry={() => void store.refresh()}
            />
            <Toast toast={toast} />
          </div>
          </MotionProvider>
        </StoreContext.Provider>
      </ClientContext.Provider>
      </I18nProvider>
    );
  }

  return (
    <I18nProvider preference={snapshot?.preferences.language}>
      <ClientContext.Provider value={client}>
      <StoreContext.Provider value={store}>
      <SnoozeContext.Provider value={snoozeApi}>
      <InboxNavContext.Provider value={openInbox}>
      <DeepLinkContext.Provider value={openDeepLink}>
        <MotionProvider enabled={motion} guard={transitions}>
          <div className="app" data-motion={motion ? "on" : "off"}>
          {awaitingStudio ? (
            <Skeleton shape="page" label={tx("app.loading")} />
          ) : studioLayout && snapshot ? (
            <StudioShell
              snapshot={snapshot}
              phase={state.phase}
              motion={motion}
              studioPack={studioPack}
              selection={ui.selection}
              drawerOpen={studioDrawerOpen}
              onOpenOverview={() => {
                setStudioOverview(true);
                select(null);
              }}
              onCloseDrawer={closeStudioDrawer}
              onSelect={openPage}
              onOpenInbox={openInbox}
              searchRef={searchRef}
              filter={ui.filter}
              onFilter={(text) => dispatch({ type: "filter", text })}
              onSearchOpen={openSearchResult}
              onSetLayout={(layout) => void setLayout(layout)}
              onReloadPacks={reloadPacks}
              overlayTitlebar={chrome?.overlay_titlebar === true}
              onRefresh={() => void store.refresh()}
            >
              <ViewStage transitionKey={stage.key} kind={stage.kind} className="view-stage">
                {renderView()}
              </ViewStage>
            </StudioShell>
          ) : (
            <Shell
              snapshot={snapshot}
              phase={state.phase}
              error={state.error}
              filter={ui.filter}
              selection={ui.selection}
              quietOpen={ui.quiet_open}
              devFixture={client.mode === "fixture"}
              motion={motion}
              pulses={pulseFeed.flashes}
              searchRef={searchRef}
              onFilter={(text) => dispatch({ type: "filter", text })}
              onSearchOpen={openSearchResult}
              onSelect={openPage}
              onSelectStep={(project, node) => revealInPlan(project, `feature:${node}`, byData("feat", node))}
              onToggleQuiet={() => dispatch({ type: "toggle_quiet" })}
              onOpenSettings={() => navigate({ kind: "settings", id: "local" })}
              settingsOpen={ui.selection?.kind === "settings"}
              onRefresh={() => void store.refresh()}
              chrome={chrome}
            >
              <ViewStage transitionKey={stage.key} kind={stage.kind} className="view-stage">
                {renderView()}
              </ViewStage>
            </Shell>
          )}
          <PresenceSurface open={searchReport !== null} preset="panel" panelSelector=".report" portal>
            {searchReport ? (
              <ReportPanel
                project={searchReport.project}
                blob={searchReport.report.report}
                title={searchReport.report.title}
                onClose={() => setSearchReport(null)}
                annotate={{ reportId: searchReport.report.id, session: searchReport.report.session }}
              />
            ) : null}
          </PresenceSurface>
          <Toast toast={toast} />
        </div>
        </MotionProvider>
      </DeepLinkContext.Provider>
      </InboxNavContext.Provider>
      </SnoozeContext.Provider>
      </StoreContext.Provider>
    </ClientContext.Provider>
      </I18nProvider>
  );
}
