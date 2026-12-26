import { ThreadViewport, useThreadsLoading } from "./ThreadViewport";
import { crossfade } from "../motion/crossfade";
import {
  Fragment,
  memo,
  useCallback,
  useContext,
  useDeferredValue,
  useMemo,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";
import { formatAgo } from "../api/format";
import type { MailThreadState, ProjectState, Snapshot } from "../api/types";
import { useClient } from "../api/store";
import { ChannelComposer } from "../components/ChannelComposer";
import { Icon } from "../components/Icon";
import { hasMailDraft, mailDraftKey } from "../state/mailDrafts";
import { composedArtifacts, MailComposer, type ComposedMail } from "../components/MailComposer";
import { IncomingHandoffCard, IncomingHandoffs } from "../components/Handoffs";
import { OriginatorChip } from "../components/OriginatorChip";
import { ProjectAvatar } from "../components/ProjectAvatar";
import { sameMailProps, TagIndexProvider } from "../components/MailMarkdown";
import {
  MailMessage,
  ThreadWriteContext,
  MarkReadButton,
  NewDivider,
  StatusButton,
  ArchiveButtons,
  useMarkRead,
  useMarkReadWhenVisible,
  useNewBookmark,
  useThreadStatus,
  useThreadArchive,
} from "../components/MailMessage";
import { retriedRequests } from "../state/requests";
import { TagFilter, TagPills } from "../components/TagPill";
import { ThreadDrawer } from "../components/ThreadDrawer";
import { WakeAction } from "../components/WakeAction";
import { shortProjectTitle } from "../components/TrayPopover";
import { useNearViewport } from "../hooks/useNearViewport";
import { useInfiniteLimit, useSentinel } from "../hooks/useInfiniteLimit";
import { useResizablePane } from "../hooks/useResizablePane";
import { useStoredFilter } from "../hooks/useStoredFilter";
import { LOCAL_KEYS } from "../state/localStore";
import { useStageEntry } from "../motion/ViewStage";
import { FLIP_ARRIVAL_MS, PresenceSurface, useFlipList, useMotionEnabled, useSlidingIndicator } from "../motion";
import { tx, type MessageKey } from "../i18n";
import {
  byDay,
  channelThreads,
  dayLabel,
  findThread,
  inboxProjects,
  MAIL_FILTERS,
  matchesFilter,
  newLineAt,
  threadRows,
  type MailFilter,
  type ThreadRow,
} from "../state/mailbox";
import { foldTimeline, threadTimeline } from "../state/threadLinks";
import { DeepLinkContext, type OpenDeepLink } from "../state/deepLinks";
import { headWindow, limitToInclude } from "../state/pagination";
import { projectTags, unionTags } from "../state/tags";
import type { InboxSelection } from "../state/ui";

const FILTER_LABEL: Record<MailFilter, MessageKey> = {
  open: "mb.f.open",
  waiting: "mb.f.waiting",
  resolved: "mb.f.resolved",
  all: "mb.f.all",
  archived: "mb.f.archived",
};

interface MailboxViewProps {
  snapshot: Snapshot;
  selection: InboxSelection;
  canMutate: boolean;
  embedded?: boolean;
  header?: ReactNode;
  onNavigate: (selection: InboxSelection) => void;
  onOpenProject: (project: string) => void;
  onOpenStep: (project: string, node: string) => void;
  onRefresh: () => Promise<void> | void;
  onOpenDeepLink?: OpenDeepLink;
}

function useThreadReady(row: React.RefObject<HTMLLIElement | null>, eager: boolean) {
  const [requested, setRequested] = useState(eager);
  const near = useNearViewport(row, { enabled: !requested });
  if (!requested && (eager || near)) setRequested(true);
  return useDeferredValue(requested, false);
}

function ThreadPreview({ id, eager, children }: { id: string; eager: boolean; children: ReactNode }) {
  const row = useRef<HTMLLIElement>(null);
  const ready = useThreadReady(row, eager);
  return (
    <li ref={row} data-thread={id}>
      {ready ? children : (
        <div className="tc" data-thread={id} aria-busy="true">
          <div className="thread-preview" aria-hidden="true" />
        </div>
      )}
    </li>
  );
}

export const ALL_THREADS_PAGE = 10;
export const CHANNEL_THREADS_PAGE = 15;
export const PROMOTED_THREAD_MS = 1000;
export const MOVE_NOTICE_MS = 6000;

export function MailboxView(props: MailboxViewProps) {
  const view = props.embedded && props.selection.project ? <ChannelView {...props} /> : <AllThreadsView {...props} />;
  const indexed = <TagIndexProvider snapshot={props.snapshot}>{view}</TagIndexProvider>;
  return props.onOpenDeepLink ? (
    <DeepLinkContext.Provider value={props.onOpenDeepLink}>{indexed}</DeepLinkContext.Provider>
  ) : (
    indexed
  );
}

function useStableCallback<A extends unknown[], R>(fn: (...args: A) => R): (...args: A) => R {
  const latest = useRef(fn);
  latest.current = fn;
  return useCallback((...args: A) => latest.current(...args), []);
}

type MoveTarget = "open" | "resolved";

function movedOut(before: MailThreadState["status"], now: MailThreadState, filter: MailFilter): MoveTarget | null {
  if (matchesFilter(now, filter)) return null;
  if (filter === "resolved" && before === "resolved" && now.status === "open") return "open";
  if ((filter === "open" || filter === "waiting") && before === "open" && now.status === "resolved") return "resolved";
  return null;
}

function newerFirst(a: MailThreadState, b: MailThreadState): number {
  return Date.parse(b.updated_at) - Date.parse(a.updated_at) || b.id.localeCompare(a.id);
}

function useExpiry<T>(value: T | null, ms: number, set: (next: null) => void): void {
  useEffect(() => {
    if (value === null) return;
    const timer = setTimeout(() => set(null), ms);
    return () => clearTimeout(timer);
  }, [value, ms, set]);
}

interface FilterExitOptions<T> {
  items: readonly T[];
  threadOf: (item: T) => MailThreadState;
  lookup: (threadId: string) => MailThreadState | undefined;
  filter: MailFilter;
  listKey: string;
  keyOf: (filter: MailFilter) => string;
  onFilter: (filter: MailFilter) => void;
}

interface FilterExit<T> {
  items: readonly T[];
  leavingId: string | null;
  arrivedFilter: MoveTarget | null;
  notice: MoveTarget | null;
  landedId: string | null;
  write: (threadId: string, send: () => Promise<unknown>) => Promise<unknown>;
  promotedId: string | null;
  updatedId: string | null;
  left: (threadId: string) => void;
  dismiss: () => void;
  show: () => void;
}

function useFilterExit<T>({ items, threadOf, lookup, filter, listKey, keyOf, onFilter }: FilterExitOptions<T>): FilterExit<T> {
  const enabled = useMotionEnabled();
  const [acted, setActed] = useState<{ id: string; status: MailThreadState["status"]; item: T; pending: boolean } | null>(null);
  const [leaving, setLeaving] = useState<{ id: string; item: T } | null>(null);
  const [arrived, setArrived] = useState<{ to: MoveTarget } | null>(null);
  const [notice, setNotice] = useState<{ id: string; to: MoveTarget } | null>(null);
  const [landed, setLanded] = useState<{ id: string; listKey: string } | null>(null);
  const [shownKey, setShownKey] = useState(listKey);
  const listed = (threadId: string) => items.some((item) => threadOf(item).id === threadId);

  const same = shownKey === listKey;
  const current = same && acted ? lookup(acted.id) : undefined;
  if (!same) {
    setShownKey(listKey);
    setActed(null);
    setLeaving(null);
    setArrived(null);
    setNotice(null);
    if (landed && landed.listKey !== listKey) setLanded(null);
  } else {
    const to = acted && current ? movedOut(acted.status, current, filter) : null;
    if (acted && to) {
      setActed(null);
      setLeaving(enabled ? { id: acted.id, item: acted.item } : null);
      setArrived({ to });
      setNotice({ id: acted.id, to });
    } else {
      if (leaving && (!enabled || listed(leaving.id))) setLeaving(null);
      if (notice && listed(notice.id)) {
        setNotice(null);
        setArrived(null);
      }
    }
  }

  useExpiry(acted?.pending ? null : acted, PROMOTED_THREAD_MS, setActed);
  useExpiry(arrived, FLIP_ARRIVAL_MS, setArrived);
  useExpiry(notice, MOVE_NOTICE_MS, setNotice);
  useExpiry(landed, PROMOTED_THREAD_MS, setLanded);

  const write = useStableCallback(async (threadId: string, send: () => Promise<unknown>) => {
    const item = items.find((entry) => threadOf(entry).id === threadId);
    if (!item) return send();
    const action = { id: threadId, status: threadOf(item).status, item, pending: true };
    setActed(action);
    try {
      const result = await send();
      setActed((current) => current === action ? { ...action, pending: false } : current);
      return result;
    } catch (error) {
      setActed((current) => current === action ? null : current);
      throw error;
    }
  });
  const left = useCallback(
    (threadId: string) => setLeaving((current) => (current?.id === threadId ? null : current)),
    [],
  );
  const dismiss = useCallback(() => setNotice(null), []);
  const show = useStableCallback(() => {
    if (!notice) return;
    setNotice(null);
    setLanded({ id: notice.id, listKey: keyOf(notice.to) });
    onFilter(notice.to);
  });

  const ghost = same && enabled && leaving && !listed(leaving.id) ? leaving : null;
  let shown = items;
  if (ghost) {
    const gone = threadOf(ghost.item);
    const at = items.findIndex((item) => newerFirst(gone, threadOf(item)) < 0);
    shown = at < 0 ? [...items, ghost.item] : [...items.slice(0, at), ghost.item, ...items.slice(at)];
  }
  const changed = acted && current && (current.status !== acted.status ||
    current.messages.length !== threadOf(acted.item).messages.length);
  return {
    items: shown,
    leavingId: ghost?.id ?? null,
    arrivedFilter: same ? (arrived?.to ?? null) : null,
    notice: same ? (notice?.to ?? null) : null,
    landedId: landed && landed.listKey === listKey ? landed.id : null,
    write,
    promotedId: same && acted ? acted.id : null,
    updatedId: changed && acted && listed(acted.id) ? acted.id : null,
    left,
    dismiss,
    show,
  };
}

function MoveNotice({ to, onShow, onDismiss }: { to: MoveTarget; onShow: () => void; onDismiss: () => void }) {
  return (
    <div className="mb-moved" role="status" aria-live="polite" data-to={to}>
      <div className="mb-moved-strip">
        <Icon name={to === "open" ? "undo-2" : "check"} size={13} />
        <span className="mb-moved-t">{tx(to === "open" ? "mb.moved_open" : "mb.moved_resolved")}</span>
        <button type="button" className="link mb-moved-go" onClick={onShow}>
          {tx(to === "open" ? "mb.moved_show_open" : "mb.moved_show_resolved")}
        </button>
        <button
          type="button"
          className="icon-btn mb-moved-x"
          aria-label={tx("dismiss.button")}
          title={tx("dismiss.button")}
          onClick={onDismiss}
        >
          <Icon name="x" size={13} />
        </button>
      </div>
    </div>
  );
}

function FilterPills({
  order,
  value,
  arrivedFilter = null,
  onChange,
}: {
  order: MailFilter[];
  value: MailFilter;
  arrivedFilter?: MailFilter | null;
  onChange: (filter: MailFilter) => void;
}) {
  const bar = useRef<HTMLDivElement | null>(null);
  const thumb = useSlidingIndicator({ containerRef: bar, activeKey: value });
  return (
    <div className="mb-filters m-slider-track" role="group" aria-label={tx("mb.filter")} ref={bar}>
      {order.map((key) => (
        <button
          key={key}
          type="button"
          className="mb-filter"
          aria-pressed={value === key}
          data-filter-arrived={arrivedFilter === key && value !== key ? "true" : undefined}
          onClick={() => onChange(key)}
        >
          {tx(FILTER_LABEL[key])}
        </button>
      ))}
      <span ref={thumb} className="m-slider-thumb" aria-hidden="true" />
    </div>
  );
}

const CHANNEL_FILTERS: MailFilter[] = ["all", "open", "waiting", "resolved", "archived"];

function ChannelView({ snapshot, selection, canMutate, header, onNavigate, onOpenProject, onOpenStep, onRefresh }: MailboxViewProps) {
  const [filter, setFilter] = useStoredFilter<MailFilter>(LOCAL_KEYS.channelFilter, MAIL_FILTERS, "all");
  const slug = selection.project!;
  const project = snapshot.state.projects[slug];
  const tag = selection.tag;
  const keyOf = (of: MailFilter) => `${slug}\u0000${of}\u0000${tag ?? ""}`;
  const listKey = keyOf(filter);
  const exit = useFilterExit<MailThreadState>({
    items: useMemo(() => channelThreads(project, filter, tag), [project, filter, tag]),
    threadOf: (thread) => thread,
    lookup: (threadId) => project?.mail?.[threadId],
    filter,
    listKey,
    keyOf,
    onFilter: setFilter,
  });
  const threads = exit.items;
  const open = findThread(snapshot, selection.threadId, slug);
  const anchor = snapshot.state.evaluated_at;
  const stream = useRef<HTMLDivElement | null>(null);
  const body = useRef<HTMLDivElement | null>(null);
  const sentinel = useRef<HTMLDivElement | null>(null);
  const pane = useResizablePane(body);
  const shownThread = useRef<string | undefined>(open?.thread.id);
  const switched = open !== undefined && shownThread.current !== undefined && shownThread.current !== open.thread.id;
  useEffect(() => {
    shownThread.current = open?.thread.id;
  });
  const go = (next: Omit<InboxSelection, "kind" | "project">) =>
    onNavigate({ kind: "inbox", project: slug, ...(tag ? { tag } : {}), ...next });
  const setTag = (next: string | undefined) =>
    onNavigate({
      kind: "inbox",
      project: slug,
      ...(open ? { threadId: open.thread.id } : {}),
      ...(next ? { tag: next } : {}),
    });
  const total = Object.keys(project?.mail ?? {}).length;
  const linkedAt = selection.threadId ? threads.findIndex((thread) => thread.id === selection.threadId) : -1;
  const landedAt = exit.landedId ? threads.findIndex((thread) => thread.id === exit.landedId) : -1;
  const pager = useInfiniteLimit({
    page: CHANNEL_THREADS_PAGE,
    total: threads.length,
    resetKey: listKey,
    need: limitToInclude(Math.max(linkedAt, landedAt), threads.length, "head"),
  });
  const shown = headWindow(threads, pager.limit);

  useLayoutEffect(() => {
    const node = stream.current;
    if (node) node.scrollTop = 0;
  }, [slug, filter, tag]);

  useStageEntry(stream, listKey, "tab");
  useFlipList(stream, shown.map((thread) => thread.id), listKey, {
    promotedId: exit.promotedId,
    updatedId: exit.updatedId,
    leavingId: exit.leavingId,
    onLeft: exit.left,
    landedId: exit.landedId,
  });
  const openThread = useStableCallback((threadId: string) => go({ threadId }));
  const pickTag = useStableCallback((next: string) => crossfade("channel", () => setTag(next)));
  const openProject = useStableCallback(onOpenProject);
  const openStep = useStableCallback(onOpenStep);
  const refresh = useStableCallback(onRefresh);

  const openId = open?.thread.id;
  useEffect(() => {
    if (!openId) return;
    const row = [...(stream.current?.querySelectorAll<HTMLElement>("li[data-thread]") ?? [])].find(
      (item) => item.dataset.thread === openId,
    );
    row?.scrollIntoView?.({ block: "nearest" });
  }, [openId]);

  useSentinel(sentinel, pager.more > 0, pager.loadMore, pager.limit);

  if (!project) return <p className="mb-empty">{tx("mb.gone")}</p>;
  const title = shortProjectTitle(project.summary.title);

  return (
    <ThreadWriteContext.Provider value={exit.write}>
    <div className="mb chan" data-drawer={open ? "true" : undefined} data-bar={header ? "project" : undefined}>
      <header className="chan-h">
        <div className="chan-lead">
          {header ?? (
            <h3 className="chan-title">
              <span className="chan-hash" aria-hidden="true">
                #
              </span>
              {title}
            </h3>
          )}
        </div>
        <FilterPills order={CHANNEL_FILTERS} value={filter} arrivedFilter={exit.arrivedFilter} onChange={(next) => next !== filter && crossfade("channel", () => setFilter(next))} />
        <TagFilter value={tag} tags={projectTags(project)} onChange={(tag) => crossfade("channel", () => setTag(tag))} />
      </header>
      <div
        ref={body}
        className="chan-body"
        data-resizing={pane.dragging ? "true" : undefined}
        style={pane.width === null ? undefined : ({ "--td-w": `${pane.width}px` } as CSSProperties)}
      >
        <section className="chan-main" aria-label={`# ${title}`}>
          <div className="chan-foot">
            {open ? null : (
              <WakeAction
                className="chan-wake"
                project={project}
                snapshot={snapshot}
                anchor={anchor}
                canMutate={canMutate}
                onRefresh={onRefresh}
              />
            )}
            <ChannelComposer
              key={selection.composeNode ?? ""}
              snapshot={snapshot}
              project={slug}
              initialNode={selection.composeNode}
              canMutate={canMutate}
              autoFocus={!open}
              suggestPlacement="down"
              onSent={async () => {
                await onRefresh();
                if (selection.composeNode || selection.compose) go(open ? { threadId: open.thread.id } : {});
                const node = stream.current;
                if (node) node.scrollTop = 0;
              }}
            />
          </div>
          <ThreadViewport className="chan-stream" pane={stream}>
            {exit.notice ? <MoveNotice to={exit.notice} onShow={exit.show} onDismiss={exit.dismiss} /> : null}
            {shown.length ? (
              byDay(shown).map((day) => (
                <section key={day.day} className="chan-day" aria-label={dayLabel(day.at, anchor)}>
                  <div className="chan-divider" role="separator">
                    <span>{dayLabel(day.at, anchor)}</span>
                  </div>
                  <ol className="chan-msgs">
                    {day.threads.map((thread) => (
                      <ChannelRow
                        key={thread.id}
                        moved={exit.updatedId === thread.id}
                        eager={thread === shown[0] || thread === shown[1] || exit.landedId === thread.id}
                        snapshot={snapshot}
                        project={project}
                        thread={thread}
                        anchor={anchor}
                        canMutate={canMutate}
                        current={openId === thread.id}
                        onOpenThread={openThread}
                        onPickTag={pickTag}
                        onOpenProject={openProject}
                        onOpenStep={openStep}
                        onRefresh={refresh}
                      />
                    ))}
                  </ol>
                </section>
              ))
            ) : (
              <p className="chan-empty">{total ? tx("mb.none") : tx("mb.welcome", { project: title })}</p>
            )}
            {pager.more > 0 ? (
              <div className="mb-more-row">
                <div ref={sentinel} className="mb-sentinel" aria-hidden="true" />
                <button type="button" className="link mb-more" onClick={pager.loadMore}>
                  {tx("mb.more_threads", { n: pager.step, rest: pager.more })}
                </button>
              </div>
            ) : null}
          </ThreadViewport>
        </section>
        <PresenceSurface open={open !== undefined} preset="drawer">
        {open ? (
          <ThreadDrawer
            key={open.thread.id}
            snapshot={snapshot}
            project={open.project}
            thread={open.thread}
            anchor={anchor}
            canMutate={canMutate}
            onClose={() => go({})}
            onOpenProject={onOpenProject}
            onOpenStep={onOpenStep}
            onRefresh={refresh}
            grip={pane.grip}
            onPickTag={setTag}
            switched={switched}
          />
        ) : null}
        </PresenceSurface>
      </div>
    </div>
    </ThreadWriteContext.Provider>
  );
}

const ChannelRow = memo(function ChannelRow({
  moved,
  eager,
  snapshot,
  project,
  thread,
  anchor,
  canMutate,
  current,
  onOpenThread,
  onPickTag,
  onOpenProject,
  onOpenStep,
  onRefresh,
}: {
  moved: boolean;
  eager: boolean;
  snapshot: Snapshot;
  project: ProjectState;
  thread: MailThreadState;
  anchor: string;
  canMutate: boolean;
  current: boolean;
  onOpenThread: (threadId: string) => void;
  onPickTag: (tag: string) => void;
  onOpenProject: (project: string) => void;
  onOpenStep: (project: string, node: string) => void;
  onRefresh: () => Promise<void> | void;
}) {
  const row = useRef<HTMLLIElement | null>(null);
  const ready = useThreadReady(row, eager || current || moved) || moved;
  const openThread = useCallback(() => onOpenThread(thread.id), [onOpenThread, thread.id]);
  const loading = useThreadsLoading();
  const read = useMarkRead(project.summary.slug, thread, onRefresh);
  const latest = thread.messages[thread.messages.length - 1]?.id;
  useMarkReadWhenVisible(
    row,
    !loading && ready && thread.needs_human_read && thread.messages.length === 1 && canMutate,
    latest,
    () => void read.mark(true),
  );
  return (
    <li ref={row} data-thread={thread.id} data-status={thread.status} data-current={current ? "true" : undefined}>
      {ready ? (
        <MailMessage
          snapshot={snapshot}
          project={project}
          thread={thread}
          message={thread.messages[0]!}
          anchor={anchor}
          canMutate={canMutate}
          parent
          originator
          onOpenThread={openThread}
          onPickTag={onPickTag}
          onOpenProject={onOpenProject}
          onOpenStep={onOpenStep}
          onRefresh={onRefresh}
        />
      ) : <div className="thread-preview" aria-hidden="true" />}
    </li>
  );
}, sameMailProps);

function AllThreadsView({ snapshot, selection, canMutate, onNavigate, onOpenProject, onOpenStep, onRefresh }: MailboxViewProps) {
  const [filter, setFilter] = useStoredFilter<MailFilter>(LOCAL_KEYS.allThreadsFilter, MAIL_FILTERS, "open");
  const scope = selection.project;
  const tag = selection.tag;
  const live = useMemo(() => inboxProjects(snapshot), [snapshot]);
  const inScope = useMemo(() => scope ? inboxProjects(snapshot, scope) : live, [snapshot, scope, live]);
  const keyOf = (of: MailFilter) => `${of}\u0000${scope ?? ""}\u0000${tag ?? ""}`;
  const listKey = keyOf(filter);
  const exit = useFilterExit<ThreadRow>({
    items: useMemo(() => threadRows(inScope, filter, tag), [inScope, filter, tag]),
    threadOf: (row) => row.thread,
    lookup: (threadId) => findThread(snapshot, threadId, scope)?.thread,
    filter,
    listKey,
    keyOf,
    onFilter: setFilter,
  });
  const rows = exit.items;
  const anchor = snapshot.state.evaluated_at;
  const go = (next: Omit<InboxSelection, "kind">) => onNavigate({ kind: "inbox", ...(tag ? { tag } : {}), ...next });
  const setTag = (next: string | undefined) =>
    onNavigate({ kind: "inbox", ...(scope ? { project: scope } : {}), ...(next ? { tag: next } : {}) });
  const channels = scope && !live.some((project) => project.summary.slug === scope) && snapshot.state.projects[scope]
    ? [...live, snapshot.state.projects[scope]!]
    : live;
  const target = scope ?? live[0]?.summary.slug ?? "";
  const linked = findThread(snapshot, selection.threadId, scope);
  const missing = selection.threadId && !linked;
  const linkedAt = selection.threadId ? rows.findIndex((row) => row.thread.id === selection.threadId) : -1;
  const landedAt = exit.landedId ? rows.findIndex((row) => row.thread.id === exit.landedId) : -1;
  const pager = useInfiniteLimit({
    page: ALL_THREADS_PAGE,
    total: rows.length,
    resetKey: listKey,
    need: limitToInclude(Math.max(linkedAt, landedAt), rows.length, "head"),
  });
  const visible = headWindow(rows, pager.limit);
  const feed = useRef<HTMLDivElement | null>(null);
  const focusComposer = selection.compose === true || selection.composeNode !== undefined;
  const results = useRef<HTMLDivElement | null>(null);
  useStageEntry(results, JSON.stringify([filter, tag]), "tab");
  useLayoutEffect(() => {
    if (feed.current) feed.current.scrollTop = 0;
  }, [scope]);
  useFlipList(feed, visible.map((row) => row.thread.id), listKey, {
    promotedId: exit.promotedId,
    updatedId: exit.updatedId,
    leavingId: exit.leavingId,
    onLeft: exit.left,
    landedId: exit.landedId,
  });
  const sentinel = useRef<HTMLDivElement | null>(null);
  useSentinel(sentinel, pager.more > 0, pager.loadMore, pager.limit);
  const pickTag = useStableCallback((next: string) => crossfade("feed", () => setTag(next)));
  const openProject = useStableCallback(onOpenProject);
  const openStep = useStableCallback(onOpenStep);
  const refresh = useStableCallback(onRefresh);
  const hiddenLink = linked !== undefined && !matchesFilter(linked.thread, filter);
  const linkShown = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (selection.threadId === linkShown.current) return;
    linkShown.current = selection.threadId;
    if (hiddenLink) setFilter("all");
  }, [hiddenLink, selection.threadId]);

  const chansRef = useRef<HTMLDivElement | null>(null);
  const [chanScroll, setChanScroll] = useState({ left: false, right: false });
  const syncChanScroll = useCallback(() => {
    const el = chansRef.current;
    if (!el) return;
    const left = el.scrollLeft > 1;
    const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
    setChanScroll((prev) => (prev.left === left && prev.right === right ? prev : { left, right }));
  }, []);

  useEffect(() => {
    const el = chansRef.current;
    if (!el) return;
    syncChanScroll();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(syncChanScroll);
    ro.observe(el);
    return () => ro.disconnect();
  }, [channels.length, syncChanScroll]);

  const prevScopeRef = useRef(scope);
  useEffect(() => {
    if (prevScopeRef.current === scope) return;
    prevScopeRef.current = scope;
    const el = chansRef.current;
    const active = el?.querySelector<HTMLElement>('.all-chan[aria-pressed="true"]');
    if (el && active && el.scrollWidth > el.clientWidth + 1) {
      const left = active.offsetLeft;
      const right = left + active.offsetWidth;
      if (left < el.scrollLeft) el.scrollLeft = Math.max(0, left - 16);
      else if (right > el.scrollLeft + el.clientWidth) el.scrollLeft = right - el.clientWidth + 16;
    }
    syncChanScroll();
  }, [scope, syncChanScroll]);

  function scrollChans(delta: number): void {
    const el = chansRef.current;
    if (!el) return;
    if (typeof el.scrollBy === "function") el.scrollBy({ left: delta, behavior: "smooth" });
    else el.scrollLeft += delta;
    syncChanScroll();
  }

  return (
    <ThreadWriteContext.Provider value={exit.write}>
    <div className="mb all">
      <header className="all-h">
        <div className="all-top">
          <h1 className="mb-title">{tx("mb.inbox")}</h1>
          <FilterPills order={MAIL_FILTERS} value={filter} arrivedFilter={exit.arrivedFilter} onChange={(next) => next !== filter && crossfade("feed", () => setFilter(next))} />
          <TagFilter value={tag} tags={scope ? projectTags(inScope[0]) : unionTags(live)} onChange={(tag) => crossfade("feed", () => setTag(tag))} />
        </div>
        <div className="all-chans-wrap">
          {chanScroll.left ? (
            <button
              type="button"
              className="all-chans-arrow"
              aria-label="Scroll channels left"
              onClick={() => scrollChans(-240)}
            >
              <Icon name="chevron-left" size={14} />
            </button>
          ) : null}
          <div
            ref={chansRef}
            className="all-chans"
            role="group"
            aria-label={tx("mb.channels")}
            data-fade-left={chanScroll.left ? "true" : undefined}
            data-fade-right={chanScroll.right ? "true" : undefined}
            onScroll={syncChanScroll}
            onWheel={(event) => {
              const el = chansRef.current;
              if (!el || el.scrollWidth <= el.clientWidth + 1) return;
              if (Math.abs(event.deltaY) > Math.abs(event.deltaX) && event.deltaY !== 0) {
                event.preventDefault();
                el.scrollLeft += event.deltaY;
                syncChanScroll();
              }
            }}
          >
            <button type="button" className="all-chan" aria-pressed={!scope} onClick={() => crossfade("feed", () => go({}))}>
              <span className="all-chan-lbl">{tx("mb.f.all")}</span>
            </button>
            {channels.map((project) => {
              const label = shortProjectTitle(project.summary.title);
              return (
                <button
                  key={project.summary.slug}
                  type="button"
                  className="all-chan"
                  title={project.summary.title}
                  aria-pressed={scope === project.summary.slug}
                  data-unread={project.summary.mail_unread_replies ? "true" : undefined}
                  onClick={() => crossfade("feed", () => go({ project: project.summary.slug }))}
                >
                  <ProjectAvatar glyph={project.summary.glyph} size="sm" project={project.summary} />
                  <span className="all-chan-lbl">{`# ${label}`}</span>
                </button>
              );
            })}
          </div>
          {chanScroll.right ? (
            <button
              type="button"
              className="all-chans-arrow"
              aria-label="Scroll channels right"
              onClick={() => scrollChans(240)}
            >
              <Icon name="chevron-right" size={14} />
            </button>
          ) : null}
        </div>
      </header>
      <ThreadViewport
        className="all-feed"
        pane={feed}
        scope={scope ?? ""}
        hasComposer={!!target}
        hasRows={visible.length > 0}
        focusComposer={focusComposer}
      >
        <div className="all-col">
          {target ? (
            <ChannelComposer
              key={`${scope ?? ""}:${selection.composeNode ?? ""}`}
              snapshot={snapshot}
              project={target}
              channels={scope ? undefined : live}
              initialNode={selection.composeNode}
              canMutate={canMutate}
              autoFocus={focusComposer}
              suggestPlacement="down"
              onSent={async (project, threadId) => {
                await onRefresh();
                go({ ...(scope ? { project } : {}), threadId });
              }}
            />
          ) : null}
          {missing ? <p className="mb-empty">{tx("mb.gone")}</p> : null}
          <div className="all-list" ref={results}>
            {exit.notice ? <MoveNotice to={exit.notice} onShow={exit.show} onDismiss={exit.dismiss} /> : null}
            {rows.length ? (
              <ol className="all-cards">
                {visible.map((row, index) => (
                  <ThreadPreview
                    key={row.thread.id}
                    id={row.thread.id}
                    eager={index < 2 || selection.threadId === row.thread.id || exit.landedId === row.thread.id}
                  >
                    <ThreadCard
                      snapshot={snapshot}
                      project={row.project}
                      thread={row.thread}
                      anchor={anchor}
                      canMutate={canMutate}
                      current={selection.threadId === row.thread.id}
                      onPickTag={pickTag}
                      onOpenProject={openProject}
                      onOpenStep={openStep}
                      onRefresh={refresh}
                    />
                  </ThreadPreview>
                ))}
              </ol>
            ) : (
              <p className="mb-empty all-empty">{tx("mb.none")}</p>
            )}
          </div>
          {pager.more > 0 ? (
            <div className="mb-more-row">
              <div ref={sentinel} className="mb-sentinel" aria-hidden="true" />
              <button type="button" className="link mb-more" onClick={pager.loadMore}>
                {tx("mb.more_threads", { n: pager.step, rest: pager.more })}
              </button>
            </div>
          ) : null}
        </div>
      </ThreadViewport>
    </div>
    </ThreadWriteContext.Provider>
  );
}

interface ThreadCardProps {
  snapshot: Snapshot;
  project: ProjectState;
  thread: MailThreadState;
  anchor: string;
  canMutate: boolean;
  current: boolean;
  onPickTag: (tag: string) => void;
  onOpenProject: (project: string) => void;
  onOpenStep: (project: string, node: string) => void;
  onRefresh: () => Promise<void> | void;
}

const ThreadCard = memo(function ThreadCard({
  snapshot,
  project,
  thread,
  anchor,
  canMutate,
  current,
  onPickTag,
  onOpenProject,
  onOpenStep,
  onRefresh,
}: ThreadCardProps) {
  const client = useClient();
  const slug = project.summary.slug;
  const [expanded, setExpanded] = useState(false);
  const hasDraft = hasMailDraft(mailDraftKey(snapshot.local.vault_id, slug, thread.id));
  const [replying, setReplying] = useState(hasDraft);
  const [focusReply, setFocusReply] = useState(false);
  const write = useContext(ThreadWriteContext);
  const status = useThreadStatus(slug, thread, onRefresh);
  const archive = useThreadArchive(slug, thread, onRefresh);
  const loading = useThreadsLoading();
  const read = useMarkRead(slug, thread, onRefresh);
  const bookmark = useNewBookmark(thread);
  const reply = useRef(retriedRequests());
  const card = useRef<HTMLElement | null>(null);
  const latestReply = useRef<HTMLLIElement | null>(null);
  const latest = thread.messages[thread.messages.length - 1]?.id;
  const { beforeRoot, entries } = useMemo(() => threadTimeline(thread), [thread]);
  const { hidden, shown } = foldTimeline(entries, expanded);
  const shownMessageIndexes = shown
    .filter((entry): entry is Extract<typeof entry, { kind: "message" }> => entry.kind === "message")
    .map((entry) => entry.index);
  const latestReplyIndex = shownMessageIndexes[shownMessageIndexes.length - 1];
  const newAt = newLineAt(thread, [0, ...shownMessageIndexes], bookmark.from);
  const markRead = () => {
    bookmark.clear();
    void read.mark();
  };
  useMarkReadWhenVisible(
    thread.messages.length > 1 ? latestReply : card,
    !loading && thread.needs_human_read && canMutate,
    latest,
    () => void read.mark(true),
  );

  useEffect(() => {
    if (current) card.current?.scrollIntoView?.({ block: "nearest" });
  }, [current]);

  const replyPlaceholder = status.resolved ? tx("mb.reply_reopens") : tx("mb.reply_ph");

  async function sendReply(mail: ComposedMail): Promise<boolean> {
    await write(thread.id, () => reply.current({
        project: slug,
        thread_id: thread.id,
        body: mail.body,
        ...(mail.images.length ? { images: mail.images } : {}),
        ...composedArtifacts(mail),
      }, (request) => client.mailPost(request)));
    await onRefresh();
    return true;
  }

  return (
    <article
      ref={card}
      className="tc"
      data-thread={thread.id}
      data-status={thread.status}
      data-unread={thread.needs_human_read ? "true" : undefined}
      data-current={current ? "true" : undefined}
      aria-label={`# ${shortProjectTitle(project.summary.title)}`}
    >
      <header className="tc-h">
        <button
          type="button"
          className="tc-chan"
          title={project.summary.title}
          onClick={() => onOpenProject(slug)}
        >
          <ProjectAvatar glyph={project.summary.glyph} size="sm" project={project.summary} />
          <span className="tc-chan-t">{`# ${shortProjectTitle(project.summary.title)}`}</span>
        </button>
        <TagPills tags={thread.tags} onPick={onPickTag} />
        <OriginatorChip thread={thread} />
        {thread.needs_human_read ? (
          <span
            className="tc-dot"
            role="img"
            aria-label={tx("mb.unread")}
            title={tx("mb.unread")}
            onClick={canMutate ? markRead : undefined}
          />
        ) : null}
        <time className="tc-time" dateTime={thread.updated_at}>
          {formatAgo(thread.updated_at, anchor)}
        </time>
        {thread.needs_human_read ? <MarkReadButton canMutate={canMutate} onMark={markRead} /> : null}
        {thread.archived ? null : <StatusButton status={status} canMutate={canMutate} small />}
        <ArchiveButtons archive={archive} canMutate={canMutate} />
      </header>
      {status.failure || read.failure || archive.failure ? (
        <p className="mb-err" role="alert">
          {status.failure ?? read.failure ?? archive.failure}
        </p>
      ) : null}
      {beforeRoot.length ? (
        <IncomingHandoffs project={slug} handoffs={beforeRoot} canMutate={canMutate} onRefresh={onRefresh} />
      ) : null}
      {newAt === 0 ? <NewDivider /> : null}
      <MailMessage
        snapshot={snapshot}
        project={project}
        thread={thread}
        message={thread.messages[0]!}
        anchor={anchor}
        canMutate={canMutate}
        parent
        resolveTool={false}
        onOpenProject={onOpenProject}
        onOpenStep={onOpenStep}
        onRefresh={onRefresh}
      />
      {entries.length > 0 ? (
        <div className="tc-replies">
          {hidden ? (
            <button
              type="button"
              className="link tc-more"
              onClick={() => {
                setExpanded(true);
                if (canMutate) void read.mark(true);
              }}
            >
              {tx("mb.show_earlier", { n: hidden })}
            </button>
          ) : null}
          <ol>
            {shown.map((entry) =>
              entry.kind === "message" ? (
                <Fragment key={entry.message.id}>
                  {newAt === entry.index ? <NewDivider as="li" /> : null}
                  <li ref={entry.index === latestReplyIndex ? latestReply : undefined}>
                    <MailMessage
                      snapshot={snapshot}
                      project={project}
                      thread={thread}
                      message={entry.message}
                      anchor={anchor}
                      canMutate={canMutate}
                      onOpenProject={onOpenProject}
                      onOpenStep={onOpenStep}
                      onRefresh={onRefresh}
                    />
                  </li>
                </Fragment>
              ) : (
                <li key={`ho:${entry.handoff.id}`} className="xt-in-item">
                  <IncomingHandoffCard
                    project={slug}
                    handoff={entry.handoff}
                    canMutate={canMutate}
                    onRefresh={onRefresh}
                  />
                </li>
              ),
            )}
          </ol>
        </div>
      ) : null}
      <div className="tc-reply">
        {replying ? (
          <MailComposer
            project={slug}
            snapshot={snapshot}
            projectState={project}
            placeholder={replyPlaceholder}
            submitLabel={tx("mb.reply")}
            canMutate={canMutate}
            threadId={thread.id}
            rows={1}
            compact
            autoFocus={focusReply}
            onSubmit={sendReply}
          />
        ) : (
          <input
            type="text"
            readOnly
            className="tc-reply-stub"
            placeholder={replyPlaceholder}
            aria-label={replyPlaceholder}
            onFocus={() => {
              setFocusReply(true);
              setReplying(true);
            }}
            onClick={() => {
              setFocusReply(true);
              setReplying(true);
            }}
          />
        )}
      </div>
    </article>
  );
}, sameMailProps);
