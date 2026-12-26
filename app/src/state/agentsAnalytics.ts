import type {
  DeliveryState,
  FeatureState,
  HumanWait,
  ModelTokenUsage,
  PricedUsage,
  ProjectAnalytics,
  ProjectState,
  SessionState,
  SessionModelUsage,
  SessionTokenUsage,
  StepRun,
  TokenSlot,
  TokenUsage,
  WindowPrice,
} from "../api/types";
import { isMoving } from "./moving";

export type AgentsWindow = "24h" | "7d" | "30d";
export const AGENTS_WINDOWS: readonly AgentsWindow[] = ["24h", "7d", "30d"];

export const HOUR_MS = 3_600_000;
export const DAY_MS = 24 * HOUR_MS;
export const WEEK_MS = 7 * DAY_MS;

export function windowDurationMs(win: AgentsWindow): number {
  return win === "30d" ? 30 * DAY_MS : win === "7d" ? WEEK_MS : DAY_MS;
}

export function parseMs(iso: string | undefined): number {
  if (!iso) return 0;
  const parsed = Date.parse(iso);
  return Number.isFinite(parsed) ? parsed : 0;
}

export function median(sorted: readonly number[]): number {
  if (sorted.length === 0) return 0;
  const mid = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 1 ? sorted[mid]! : Math.round((sorted[mid - 1]! + sorted[mid]!) / 2);
}

const CROCKFORD = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

export function ulidMs(id: string | undefined): number {
  if (!id || id.length < 10) return 0;
  let ms = 0;
  for (const ch of id.slice(0, 10).toUpperCase()) {
    const digit = CROCKFORD.indexOf(ch);
    if (digit < 0) return 0;
    ms = ms * 32 + digit;
  }
  return ms;
}

export function formatDurationCompact(ms: number): string {
  if (ms < 60_000) return `${Math.max(1, Math.round(ms / 1_000))} s`;
  const mins = ms / 60_000;
  if (mins < 10) return `${mins.toFixed(1).replace(/\.0$/, "")} min`;
  const whole = Math.round(mins);
  if (whole < 60) return `${whole} min`;
  const h = Math.floor(whole / 60);
  const m = whole % 60;
  return m ? `${h}h ${String(m).padStart(2, "0")}m` : `${h}h`;
}

export function compactCount(value: number): string {
  if (value < 1_000) return String(Math.round(value));
  const units: [number, string][] = [
    [1e9, "B"],
    [1e6, "M"],
    [1e3, "K"],
  ];
  const [size, unit] = units.find(([s]) => value >= s)!;
  const scaled = value / size;
  return `${scaled >= 100 ? Math.round(scaled) : scaled.toFixed(scaled >= 10 ? 1 : 2).replace(/\.?0+$/, "")}${unit}`;
}

export function formatUsd(value: number): string {
  if (value > 0 && value < 0.01) return "<$0.01";
  if (value < 100) return `$${value.toFixed(2)}`;
  return `$${Math.round(value).toLocaleString("en-US")}`;
}

export function formatRatio(ratio: number): string {
  return `${ratio >= 10 ? ratio.toFixed(0) : ratio >= 2 ? ratio.toFixed(1) : ratio.toFixed(2)}×`;
}

export function formatEstimate(minS: number, maxS: number): string {
  const lo = minS / 60;
  const hi = maxS / 60;
  if (hi >= 120 && lo % 60 === 0 && hi % 60 === 0) return `${lo / 60}–${hi / 60} h`;
  return `${Math.round(lo)}–${Math.round(hi)} min`;
}

export function shortId(id: string): string {
  const clean = id.trim();
  return clean.length <= 4 ? clean : clean.slice(-4);
}

export function shortModel(model: string): string {
  const slash = model.lastIndexOf("/");
  return slash >= 0 ? model.slice(slash + 1) : model;
}

export interface Usage {
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
  requests: number;
  price?: number;
  approx?: boolean;
}

export function emptyUsage(): Usage {
  return { input: 0, cache_write: 0, cache_read: 0, output: 0, requests: 0 };
}

type UsageLike = {
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning?: number;
  requests?: number;
  price?: { total: number };
  price_approx?: boolean;
};

export function addUsage(into: Usage, row: UsageLike): Usage {
  into.input += row.input;
  into.cache_write += row.cache_write;
  into.cache_read += row.cache_read;
  into.output += row.output;
  into.requests += row.requests ?? 0;
  if (row.reasoning !== undefined) into.reasoning = (into.reasoning ?? 0) + row.reasoning;
  if (row.price) into.price = (into.price ?? 0) + row.price.total;
  if (row.price_approx) into.approx = true;
  return into;
}

export function newTokens(u: { input: number; cache_write?: number; output: number }): number {
  return (u.input ?? 0) + (u.cache_write ?? 0) + (u.output ?? 0);
}

export function allTokens(u: { input: number; cache_write: number; cache_read: number; output: number }): number {
  return u.input + u.cache_write + u.cache_read + u.output;
}

export function contextPerRequest(u: Usage | undefined): number | undefined {
  if (!u || u.requests <= 0) return undefined;
  return (u.input + u.cache_write + u.cache_read) / u.requests;
}

export function cacheReadShare(u: { input: number; cache_write: number; cache_read: number }): number | undefined {
  const side = u.input + u.cache_write + u.cache_read;
  return side > 0 ? u.cache_read / side : undefined;
}

export interface WindowData {
  win: AgentsWindow;
  startMs: number;
  endMs: number;
  models: ModelTokenUsage[];
  tokens?: TokenUsage;
  price?: WindowPrice;
  unattributed?: PricedUsage;
  sessionRows?: SessionModelUsage[];
  slots: TokenSlot[];
  finished: StepRun[];
  live: StepRun[];
  waits: HumanWait[];
  localHost?: string;
}

export function windowData(
  analytics: ProjectAnalytics | undefined,
  tokens24h: TokenUsage | undefined,
  win: AgentsWindow,
  anchor: string,
): WindowData {
  const endMs = parseMs(anchor);
  const startMs = endMs - windowDurationMs(win);
  const a = analytics;
  const pick = <T>(day: T, week: T, month: T): T => (win === "30d" ? month : win === "7d" ? week : day);
  const steps = a?.steps ?? [];
  const finished = steps.filter((run) => {
    if (!run.finished_at) return false;
    const at = parseMs(run.finished_at);
    return at >= startMs && at <= endMs;
  });
  const live = steps.filter((run) => !run.finished_at);
  const waits = (a?.waits ?? []).filter((w) => {
    const at = parseMs(w.answered_at);
    return at >= startMs && at <= endMs;
  });
  const slots = (a?.token_slots ?? []).filter((slot) => {
    const at = parseMs(slot.start);
    return at + HOUR_MS > startMs && at <= endMs;
  });
  const data: WindowData = {
    win,
    startMs,
    endMs,
    models: pick(a?.token_models_24h, a?.token_models_7d, a?.token_models_30d) ?? [],
    slots,
    finished,
    live,
    waits,
  };
  const tokens = pick(tokens24h, a?.tokens_7d, a?.tokens_30d);
  if (tokens) data.tokens = tokens;
  const price = pick(a?.price_24h, a?.price_7d, a?.price_30d);
  if (price) data.price = price;
  const unattributed = pick(a?.unattributed_24h, a?.unattributed_7d, a?.unattributed_30d);
  if (unattributed) data.unattributed = unattributed;
  const sessionRows = pick(a?.token_sessions_24h, a?.token_sessions_7d, a?.token_sessions_30d);
  if (sessionRows) data.sessionRows = flattenSessionUsage(sessionRows);
  const local = a?.token_hosts?.find((h) => h.is_local)?.host;
  if (local) data.localHost = local;
  return data;
}

export function projectUsage(wd: WindowData): Usage | undefined {
  if (!wd.tokens && wd.models.length === 0) return undefined;
  const u = emptyUsage();
  if (wd.tokens) {
    addUsage(u, wd.tokens);
    u.requests = (wd.tokens.by_harness ?? []).reduce((sum, h) => sum + h.requests, 0);
  } else {
    for (const m of wd.models) addUsage(u, { ...m, price: undefined });
  }
  if (u.requests === 0) u.requests = wd.models.reduce((sum, m) => sum + m.requests, 0);
  if (wd.price) {
    u.price = wd.price.mix.total;
    if (wd.price.models_by_alias > 0) u.approx = true;
  }
  return u;
}

export type AgentRowKind = "agent" | "session" | "rest";
export type AgentState = "working" | "live" | "ended";
export type AgentRole = "orchestrator" | "worker" | "solo";

export type AgentNow =
  | { kind: "step"; node: string; title: string; sinceMs: number }
  | { kind: "idle" }
  | { kind: "ended"; atMs: number }
  | { kind: "none" };

export interface AgentRow {
  id: string;
  kind: AgentRowKind;
  depth: number;
  harness: string;
  session?: string;
  sessions: string[];
  sessionCount: number;
  role?: AgentRole;
  state: AgentState;
  models: string[];
  hosts: string[];
  now: AgentNow;
  noStep: boolean;
  unsessioned?: boolean;
  steps: number;
  activeMs: number;
  usage?: Usage;
  vsEst?: number;
  children: AgentRow[];
}

export interface AgentsTable {
  rows: AgentRow[];
  links: boolean;
  perSession: boolean;
  total: AgentRow & { perStep?: number };
  unattributed?: { usage: Usage; models: string[]; host?: string };
  noPrice?: { usage: Usage; models: string[]; harnesses: string[] };
}

function estimateSeconds(feature: FeatureState | undefined): { min_s: number; max_s: number } | undefined {
  const range = feature?.eta?.agent_range;
  return range && range.max_s > 0 ? range : undefined;
}

function vsEstimate(runs: readonly StepRun[], features: ProjectState["features"]): number | undefined {
  const ratios: number[] = [];
  for (const run of runs) {
    if (!run.finished_at) continue;
    const est = estimateSeconds(features[run.node]);
    if (!est) continue;
    const mid = ((est.min_s + est.max_s) / 2) * 1000;
    if (mid > 0) ratios.push(run.duration_ms / mid);
  }
  if (ratios.length === 0) return undefined;
  ratios.sort((a, b) => a - b);
  const mid = Math.floor(ratios.length / 2);
  return ratios.length % 2 ? ratios[mid]! : (ratios[mid - 1]! + ratios[mid]!) / 2;
}

function workingFeature(project: ProjectState, session: string): FeatureState | undefined {
  return Object.values(project.features).find(
    (f) => f.session === session && !f.paused && isMoving(f),
  );
}

function rankModels(rows: readonly { model: string; price?: number; tokens: number }[]): string[] {
  return [...rows]
    .sort((a, b) => (b.price ?? -1) - (a.price ?? -1) || b.tokens - a.tokens || a.model.localeCompare(b.model))
    .map((r) => r.model);
}

interface SessionInfo {
  id: string;
  harness: string;
  host: string;
  state: AgentState;
  now: AgentNow;
  role?: AgentRole;
  parent?: string;
  declaredModel?: string;
  finished: StepRun[];
  live: StepRun[];
  usage?: Usage;
  usageModels: string[];
}

function sumRows(rows: readonly AgentRow[], pick: (row: AgentRow) => Usage | undefined): Usage | undefined {
  let out: Usage | undefined;
  for (const row of rows) {
    const u = pick(row);
    if (!u) continue;
    out ??= emptyUsage();
    addUsage(out, { ...u, price: u.price === undefined ? undefined : { total: u.price }, price_approx: u.approx });
  }
  return out;
}

export function buildAgentsTable(project: ProjectState, wd: WindowData): AgentsTable {
  const features = project.features;
  const perSession = wd.sessionRows !== undefined;
  const links = Object.values(project.sessions).some(
    (s) => s.parent !== undefined || s.children !== undefined || s.role !== undefined,
  );

  const sessionUsage = new Map<string, { usage: Usage; models: { model: string; price?: number; tokens: number }[] }>();
  for (const row of wd.sessionRows ?? []) {
    const key = row.session ?? `none:${row.harness}`;
    const entry = sessionUsage.get(key) ?? { usage: emptyUsage(), models: [] };
    addUsage(entry.usage, row);
    entry.models.push({ model: row.model, ...(row.price ? { price: row.price.total } : {}), tokens: allTokens(row) });
    sessionUsage.set(key, entry);
  }

  const runsBySession = new Map<string, { finished: StepRun[]; live: StepRun[] }>();
  for (const run of wd.finished) {
    const entry = runsBySession.get(run.session) ?? { finished: [], live: [] };
    entry.finished.push(run);
    runsBySession.set(run.session, entry);
  }
  for (const run of wd.live) {
    const entry = runsBySession.get(run.session) ?? { finished: [], live: [] };
    entry.live.push(run);
    runsBySession.set(run.session, entry);
  }
  const ids = new Set<string>();
  for (const s of Object.values(project.sessions)) {
    if (parseMs(s.last_event_ts) >= wd.startMs || s.liveness === "live" || runsBySession.has(s.id)) ids.add(s.id);
  }
  for (const id of runsBySession.keys()) ids.add(id);
  for (const key of sessionUsage.keys()) if (!key.startsWith("none:")) ids.add(key);

  const infos = new Map<string, SessionInfo>();
  for (const id of ids) {
    const s: SessionState | undefined = project.sessions[id];
    const runs = runsBySession.get(id) ?? { finished: [], live: [] };
    const anyRun = runs.live[0] ?? runs.finished[0];
    const harness = s?.harness ?? anyRun?.harness ?? sessionUsageHarness(wd, id) ?? "generic";
    const host = s?.host ?? anyRun?.host ?? "";
    const feature = workingFeature(project, id);
    const state: AgentState = feature ? "working" : s?.liveness === "live" ? "live" : "ended";
    let now: AgentNow;
    if (feature) {
      const run = runs.live.find((r) => r.node === feature.node);
      now = {
        kind: "step",
        node: feature.node,
        title: feature.title,
        sinceMs: run ? parseMs(run.started_at) : parseMs(feature.claim?.since),
      };
    } else if (state === "live") {
      now = { kind: "idle" };
    } else {
      const last = Math.max(parseMs(s?.last_event_ts), ...runs.finished.map((r) => parseMs(r.finished_at)));
      now = last > 0 ? { kind: "ended", atMs: last } : { kind: "none" };
    }
    const used = sessionUsage.get(id);
    const info: SessionInfo = {
      id,
      harness,
      host,
      state,
      now,
      finished: runs.finished,
      live: runs.live,
      usageModels: used ? rankModels(used.models) : [],
    };
    if (s?.role) info.role = s.role;
    if (s?.parent) info.parent = s.parent;
    if (s?.model) info.declaredModel = s.model;
    if (used) info.usage = used.usage;
    infos.set(id, info);
  }

  const sessionRow = (info: SessionInfo, depth: number, label: "agent" | "session"): AgentRow => {
    const activeMs =
      info.finished.reduce((sum, r) => sum + r.duration_ms, 0) + info.live.reduce((sum, r) => sum + r.duration_ms, 0);
    const models = info.declaredModel
      ? [info.declaredModel, ...info.usageModels.filter((m) => m !== info.declaredModel)]
      : info.usageModels;
    const row: AgentRow = {
      id: `s:${info.id}`,
      kind: label,
      depth,
      harness: info.harness,
      session: info.id,
      sessions: [info.id],
      sessionCount: 1,
      state: info.state,
      models,
      hosts: info.host ? [info.host] : [],
      now: info.now,
      noStep: info.finished.length === 0 && info.live.length === 0 && Boolean(info.usage && allTokens(info.usage) > 0),
      steps: info.finished.length,
      activeMs,
      children: [],
    };
    if (info.role) row.role = info.role;
    if (info.usage) row.usage = info.usage;
    const vs = vsEstimate(info.finished, features);
    if (vs !== undefined) row.vsEst = vs;
    return row;
  };

  const placed = new Set<string>();
  const rows: AgentRow[] = [];
  if (links) {
    const childrenOf = new Map<string, string[]>();
    for (const info of infos.values()) {
      if (info.parent && infos.has(info.parent)) {
        const list = childrenOf.get(info.parent) ?? [];
        list.push(info.id);
        childrenOf.set(info.parent, list);
      }
    }
    const build = (id: string, depth: number, seen: Set<string>): AgentRow => {
      const info = infos.get(id)!;
      placed.add(id);
      const row = sessionRow(info, depth, "agent");
      const kids = (childrenOf.get(id) ?? []).filter((kid) => !seen.has(kid));
      row.role ??= kids.length > 0 ? "orchestrator" : info.parent ? "worker" : "solo";
      for (const kid of kids) {
        const child = build(kid, depth + 1, new Set([...seen, kid]));
        row.children.push(child);
        row.sessions.push(...child.sessions);
      }
      return row;
    };
    const roots = [...infos.values()]
      .filter((info) => (childrenOf.get(info.id)?.length ?? 0) > 0 && !(info.parent && infos.has(info.parent)))
      .sort((a, b) => stateRank(a.state) - stateRank(b.state) || a.id.localeCompare(b.id));
    for (const root of roots) rows.push(build(root.id, 0, new Set([root.id])));
  }

  const byHarness = new Map<string, SessionInfo[]>();
  for (const info of infos.values()) {
    if (placed.has(info.id)) continue;
    const list = byHarness.get(info.harness) ?? [];
    list.push(info);
    byHarness.set(info.harness, list);
  }
  const harnessUsage = new Map<string, { usage: Usage; models: { model: string; price?: number; tokens: number }[] }>();
  for (const m of wd.models) {
    const entry = harnessUsage.get(m.harness) ?? { usage: emptyUsage(), models: [] };
    addUsage(entry.usage, m);
    entry.models.push({ model: m.model, ...(m.price ? { price: m.price.total } : {}), tokens: allTokens(m) });
    harnessUsage.set(m.harness, entry);
  }
  const harnesses = new Set<string>([...byHarness.keys()]);
  if (perSession) {
    for (const key of sessionUsage.keys()) if (key.startsWith("none:")) harnesses.add(key.slice(5));
  } else {
    for (const h of harnessUsage.keys()) if (!rows.some((r) => r.harness === h && r.kind === "agent" && !r.session)) harnesses.add(h);
  }

  for (const harness of harnesses) {
    const members = (byHarness.get(harness) ?? []).sort(
      (a, b) =>
        stateRank(a.state) - stateRank(b.state) ||
        (b.usage?.price ?? -1) - (a.usage?.price ?? -1) ||
        b.finished.length - a.finished.length ||
        a.id.localeCompare(b.id),
    );
    const unsessioned = perSession ? sessionUsage.get(`none:${harness}`) : undefined;
    const harnessTotals = perSession ? undefined : harnessUsage.get(harness);

    if (members.length === 0 && unsessioned) {
      rows.push({
        id: `none:${harness}`,
        kind: "agent",
        depth: 0,
        harness,
        sessions: [],
        sessionCount: 0,
        state: "ended",
        models: rankModels(unsessioned.models),
        hosts: [],
        now: { kind: "none" },
        noStep: true,
        unsessioned: true,
        steps: 0,
        activeMs: 0,
        usage: unsessioned.usage,
        children: [],
      });
      continue;
    }

    if (members.length === 1 && !unsessioned) {
      const row = sessionRow(members[0]!, 0, "agent");
      if (links) row.role ??= "solo";
      if (!perSession && harnessTotals) {
        row.usage = harnessTotals.usage;
        if (row.models.length === 0) row.models = rankModels(harnessTotals.models);
      }
      rows.push(row);
      continue;
    }

    const children: AgentRow[] = [];
    const quiet: SessionInfo[] = [];
    for (const info of members) {
      const busy = info.finished.length > 0 || info.live.length > 0 || info.state !== "ended";
      if (busy) children.push(sessionRow(info, 1, "session"));
      else quiet.push(info);
    }
    if (quiet.length === 1) {
      children.push(sessionRow(quiet[0]!, 1, "session"));
    } else if (quiet.length > 1) {
      const rest = quiet.map((info) => sessionRow(info, 1, "session"));
      const usage = perSession ? sumRows(rest, (r) => r.usage) : undefined;
      const lastAt = Math.max(...quiet.map((q) => (q.now.kind === "ended" ? q.now.atMs : 0)));
      const row: AgentRow = {
        id: `rest:${harness}`,
        kind: "rest",
        depth: 1,
        harness,
        sessions: quiet.map((q) => q.id),
        sessionCount: quiet.length,
        state: "ended",
        models: rankModels(
          rest.flatMap((r) => r.models.map((model) => ({ model, tokens: 0 }))).filter(
            (m, i, all) => all.findIndex((x) => x.model === m.model) === i,
          ),
        ),
        hosts: [...new Set(quiet.map((q) => q.host).filter(Boolean))],
        now: lastAt > 0 ? { kind: "ended", atMs: lastAt } : { kind: "none" },
        noStep: Boolean(usage && allTokens(usage) > 0),
        steps: 0,
        activeMs: 0,
        children: [],
      };
      if (usage) row.usage = usage;
      children.push(row);
    }
    if (unsessioned) {
      children.push({
        id: `none:${harness}`,
        kind: "rest",
        depth: 1,
        harness,
        sessions: [],
        sessionCount: 0,
        state: "ended",
        models: rankModels(unsessioned.models),
        hosts: [],
        now: { kind: "none" },
        noStep: true,
        unsessioned: true,
        steps: 0,
        activeMs: 0,
        usage: unsessioned.usage,
        children: [],
      });
    }

    const best = members.find((m) => m.state === "working") ?? members.find((m) => m.state === "live") ?? members[0];
    const lastEnded = Math.max(0, ...members.map((m) => (m.now.kind === "ended" ? m.now.atMs : 0)));
    const usage = perSession ? sumRows(children, (r) => r.usage) : harnessTotals?.usage;
    const declared = members.map((m) => m.declaredModel).filter((m): m is string => Boolean(m));
    const models = perSession
      ? rankModels(
          [...sessionUsage.entries()]
            .filter(([key]) => members.some((m) => m.id === key) || key === `none:${harness}`)
            .flatMap(([, v]) => v.models),
        )
      : harnessTotals
        ? rankModels(harnessTotals.models)
        : [...new Set(declared)];
    const row: AgentRow = {
      id: `h:${harness}`,
      kind: "agent",
      depth: 0,
      harness,
      sessions: members.map((m) => m.id),
      sessionCount: members.length,
      state: best?.state ?? "ended",
      models: [...new Set(models)],
      hosts: [...new Set(members.map((m) => m.host).filter(Boolean))],
      now:
        best?.state === "working" || best?.state === "live"
          ? best.now
          : lastEnded > 0
            ? { kind: "ended", atMs: lastEnded }
            : { kind: "none" },
      noStep: false,
      steps: members.reduce((sum, m) => sum + m.finished.length, 0),
      activeMs: children.reduce((sum, c) => sum + c.activeMs, 0),
      children,
    };
    if (links) row.role = "solo";
    if (usage) row.usage = usage;
    row.noStep = row.steps === 0 && members.every((m) => m.live.length === 0) && Boolean(usage && allTokens(usage) > 0);
    const vs = vsEstimate(
      members.flatMap((m) => m.finished),
      features,
    );
    const cal = project.summary.calibration.find((c) => c.harness === harness);
    if (vs !== undefined) row.vsEst = vs;
    else if (cal && cal.samples > 0) row.vsEst = cal.ratio_milli / 1000;
    rows.push(row);
  }

  rows.sort(
    (a, b) =>
      stateRank(a.state) - stateRank(b.state) ||
      (b.usage?.price ?? -1) - (a.usage?.price ?? -1) ||
      b.steps - a.steps ||
      a.id.localeCompare(b.id),
  );

  const projUsage = projectUsage(wd);
  const finishedCount = wd.finished.length;
  const total: AgentsTable["total"] = {
    id: "total",
    kind: "agent",
    depth: 0,
    harness: "",
    sessions: [...infos.keys()],
    sessionCount: infos.size,
    state: "ended",
    models: [],
    hosts: [],
    now: { kind: "none" },
    noStep: false,
    steps: finishedCount,
    activeMs: wd.finished.reduce((sum, r) => sum + r.duration_ms, 0) + wd.live.reduce((sum, r) => sum + r.duration_ms, 0),
    children: [],
  };
  if (projUsage) total.usage = projUsage;
  if (projUsage?.price !== undefined && finishedCount > 0) total.perStep = projUsage.price / finishedCount;

  const table: AgentsTable = { rows, links, perSession, total };
  if (wd.unattributed) {
    const u = wd.unattributed;
    const usage = addUsage(emptyUsage(), { ...u, price: undefined });
    if (u.price) usage.price = u.price.mix.total;
    if (u.price && u.price.models_by_alias > 0) usage.approx = true;
    table.unattributed = {
      usage,
      models: rankModels(u.models.map((m) => ({ model: m.model, ...(m.price ? { price: m.price.total } : {}), tokens: allTokens(m) }))),
      ...(wd.localHost ? { host: wd.localHost } : {}),
    };
  }
  if (wd.price) {
    const unpriced = wd.models.filter((m) => !m.price);
    if (unpriced.length > 0) {
      const usage = emptyUsage();
      for (const m of unpriced) addUsage(usage, m);
      table.noPrice = {
        usage,
        models: rankModels(unpriced.map((m) => ({ model: m.model, tokens: allTokens(m) }))),
        harnesses: [...new Set(unpriced.map((m) => m.harness))],
      };
    }
  }
  return table;
}

function sessionUsageHarness(wd: WindowData, id: string): string | undefined {
  return wd.sessionRows?.find((r) => r.session === id)?.harness;
}

function stateRank(state: AgentState): number {
  return state === "working" ? 0 : state === "live" ? 1 : 2;
}

export function visibleRows(rows: readonly AgentRow[], expanded: ReadonlySet<string>): AgentRow[] {
  const out: AgentRow[] = [];
  const walk = (list: readonly AgentRow[]) => {
    for (const row of list) {
      out.push(row);
      if (row.children.length > 0 && expanded.has(row.id)) walk(row.children);
    }
  };
  walk(rows);
  return out;
}

export function defaultExpanded(rows: readonly AgentRow[]): Set<string> {
  const open = new Set<string>();
  const walk = (list: readonly AgentRow[]) => {
    for (const row of list) {
      if (row.children.length === 0) continue;
      if (row.session || row.state !== "ended") open.add(row.id);
      walk(row.children);
    }
  };
  walk(rows);
  const costliest = [...rows]
    .filter((r) => r.children.length > 0)
    .sort((a, b) => (b.usage?.price ?? -1) - (a.usage?.price ?? -1))[0];
  if (costliest) open.add(costliest.id);
  return open;
}

export function findRow(rows: readonly AgentRow[], id: string): AgentRow | undefined {
  for (const row of rows) {
    if (row.id === id) return row;
    const hit = findRow(row.children, id);
    if (hit) return hit;
  }
  return undefined;
}

export interface WindowReviews {
  accepted: number;
  sentBack: number;
  pending: number;
}

export function windowReviews(project: ProjectState, wd: WindowData): WindowReviews {
  const out: WindowReviews = { accepted: 0, sentBack: 0, pending: 0 };
  for (const d of Object.values(project.deliveries)) {
    if (d.superseded_by) {
      if (d.review === "sent_back" && inWindow(ulidMs(d.review_event), wd)) out.sentBack += 1;
      continue;
    }
    if (d.review === "pending") {
      out.pending += 1;
      continue;
    }
    if (!inWindow(ulidMs(d.review_event), wd)) continue;
    if (d.review === "accepted") out.accepted += 1;
    else if (d.review === "sent_back") out.sentBack += 1;
  }
  return out;
}

function inWindow(ms: number, wd: WindowData): boolean {
  return ms >= wd.startMs && ms <= wd.endMs;
}

export interface HeaderNumbers {
  working: number;
  onStep: number;
  sessions: number;
  price?: number;
  priceApprox: boolean;
  tokens?: number;
  requests?: number;
  perStep?: number;
  finished: number;
  reviews: WindowReviews;
  waitMedianMs?: number;
  waitLongestMs?: number;
  answers: number;
}

export function headerNumbers(project: ProjectState, wd: WindowData, table: AgentsTable, working: number): HeaderNumbers {
  const usage = table.total.usage;
  const sortedWaits = wd.waits.map((w) => w.wait_ms).sort((a, b) => a - b);
  const onStep = new Set(wd.live.map((r) => r.session)).size;
  const out: HeaderNumbers = {
    working,
    onStep,
    sessions: table.total.sessionCount,
    priceApprox: Boolean(usage?.approx),
    finished: wd.finished.length,
    reviews: windowReviews(project, wd),
    answers: wd.waits.length,
  };
  if (usage) {
    out.tokens = allTokens(usage);
    out.requests = usage.requests;
  }
  if (usage?.price !== undefined) out.price = usage.price;
  if (table.total.perStep !== undefined) out.perStep = table.total.perStep;
  if (sortedWaits.length > 0) {
    out.waitMedianMs = median(sortedWaits);
    out.waitLongestMs = sortedWaits[sortedWaits.length - 1]!;
  }
  return out;
}

export interface PriceBucket {
  startMs: number;
  endMs: number;
  parts: number[];
  total: number;
  finished: number;
}

export interface PriceChart {
  series: string[];
  buckets: PriceBucket[];
  total: number;
  hasPrice: boolean;
}

function localDayStart(ms: number): number {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

export function priceChart(wd: WindowData): PriceChart {
  const starts: number[] = [];
  if (wd.win === "24h") {
    const lastHour = wd.endMs - (wd.endMs % HOUR_MS);
    for (let i = 23; i >= 0; i -= 1) starts.push(lastHour - i * HOUR_MS);
  } else {
    const days = wd.win === "30d" ? 30 : 7;
    let day = localDayStart(wd.endMs);
    const list: number[] = [];
    for (let i = 0; i < days; i += 1) {
      list.unshift(day);
      day = localDayStart(day - 1);
    }
    starts.push(...list);
  }
  const ends = starts.map((s, i) => starts[i + 1] ?? (wd.win === "24h" ? s + HOUR_MS : localDayStart(s + DAY_MS + 2 * HOUR_MS)));
  const indexOf = (ms: number): number => {
    for (let i = starts.length - 1; i >= 0; i -= 1) if (ms >= starts[i]! && ms < ends[i]!) return i;
    return ms >= wd.startMs - HOUR_MS && ms < starts[0]! ? 0 : -1;
  };

  const byHarness = new Map<string, number>();
  for (const slot of wd.slots) byHarness.set(slot.harness, (byHarness.get(slot.harness) ?? 0) + (slot.price ?? 0));
  const series = [...byHarness.entries()]
    .filter(([, price]) => price > 0)
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
    .map(([h]) => h);

  const buckets: PriceBucket[] = starts.map((s, i) => ({
    startMs: s,
    endMs: ends[i]!,
    parts: series.map(() => 0),
    total: 0,
    finished: 0,
  }));
  let hasPrice = false;
  for (const slot of wd.slots) {
    const i = indexOf(parseMs(slot.start));
    if (i < 0 || !slot.price) continue;
    hasPrice = true;
    const b = buckets[i]!;
    b.parts[series.indexOf(slot.harness)]! += slot.price;
    b.total += slot.price;
  }
  for (const run of wd.finished) {
    const i = indexOf(parseMs(run.finished_at));
    if (i >= 0) buckets[i]!.finished += 1;
  }
  return { series, buckets, total: buckets.reduce((sum, b) => sum + b.total, 0), hasPrice };
}

export type MixKind = "cache_read" | "output" | "input" | "cache_write";

export interface MixLine {
  kind: MixKind;
  tokens: number;
  price?: number;
  reasoning?: number;
}

export function priceMix(wd: WindowData): MixLine[] {
  const t = wd.tokens;
  const mix = wd.price?.mix;
  if (!t && !mix) return [];
  const lines: MixLine[] = (["cache_read", "output", "input", "cache_write"] as MixKind[]).map((kind) => {
    const line: MixLine = { kind, tokens: t ? (kind === "cache_read" ? t.cache_read : t[kind] ?? 0) : 0 };
    if (mix) line.price = mix[kind];
    if (kind === "output" && t?.reasoning) line.reasoning = t.reasoning;
    return line;
  });
  return lines.sort((a, b) => (b.price ?? 0) - (a.price ?? 0) || b.tokens - a.tokens);
}

export interface ModelLine {
  harness: string;
  model: string;
  requests: number;
  tokens: number;
  price?: number;
  approx: boolean;
}

export function modelLines(wd: WindowData): ModelLine[] {
  return wd.models
    .map((m) => ({
      harness: m.harness,
      model: m.model,
      requests: m.requests,
      tokens: allTokens(m),
      ...(m.price ? { price: m.price.total } : {}),
      approx: Boolean(m.price_approx),
    }))
    .sort((a, b) => (b.price ?? -1) - (a.price ?? -1) || b.tokens - a.tokens);
}

export type StepReview = "accepted" | "sent_back" | "pending" | "none";

export interface StepLine {
  key: string;
  run: StepRun;
  tookMs: number;
  estimate?: { min_s: number; max_s: number };
  over: boolean;
  waitedMs?: number;
  review: StepReview;
  price?: number;
}

function latestDelivery(project: ProjectState, node: string): DeliveryState | undefined {
  let best: DeliveryState | undefined;
  for (const d of Object.values(project.deliveries)) {
    if (d.node !== node || d.superseded_by) continue;
    if (!best || d.id > best.id) best = d;
  }
  return best;
}

export function stepWaits(run: StepRun, waits: readonly HumanWait[]): HumanWait[] {
  const start = parseMs(run.started_at);
  const end = run.finished_at ? parseMs(run.finished_at) : Number.POSITIVE_INFINITY;
  return waits.filter((w) => w.node === run.node && parseMs(w.asked_at) >= start && parseMs(w.asked_at) <= end);
}

export function stepLines(project: ProjectState, wd: WindowData, allWaits: readonly HumanWait[]): StepLine[] {
  const lines = wd.finished.map((run): StepLine => {
    const estimate = estimateSeconds(project.features[run.node]);
    const waits = stepWaits(run, allWaits);
    const delivery = latestDelivery(project, run.node);
    const line: StepLine = {
      key: `${run.node}@${run.started_at}`,
      run,
      tookMs: run.duration_ms,
      over: Boolean(estimate && run.duration_ms > estimate.max_s * 1000),
      review: delivery ? (delivery.review === "accepted" ? "accepted" : delivery.review === "sent_back" ? "sent_back" : "pending") : "none",
    };
    if (estimate) line.estimate = { min_s: estimate.min_s, max_s: estimate.max_s };
    if (waits.length > 0) line.waitedMs = waits.reduce((sum, w) => sum + w.wait_ms, 0);
    if (run.usage?.price) line.price = run.usage.price.total;
    return line;
  });
  const priced = lines.some((l) => l.price !== undefined);
  return lines.sort((a, b) =>
    priced ? (b.price ?? -1) - (a.price ?? -1) || b.tookMs - a.tookMs : b.tookMs - a.tookMs,
  );
}

export interface Ratios {
  perAccepted?: { price: number; accepted: number };
  sentBack: { sentBack: number; reviewed: number; pending: number };
  outsideSteps?: { share: number; price: number; sessions: number };
  cacheRead?: { share: number; contextPerRequest?: number };
  parallel?: { ratio: number; peak: number };
}

export function ratios(project: ProjectState, wd: WindowData, table: AgentsTable): Ratios {
  const reviews = windowReviews(project, wd);
  const out: Ratios = {
    sentBack: { sentBack: reviews.sentBack, reviewed: reviews.accepted + reviews.sentBack, pending: reviews.pending },
  };
  const usage = table.total.usage;
  if (usage?.price !== undefined && reviews.accepted > 0) {
    out.perAccepted = { price: usage.price / reviews.accepted, accepted: reviews.accepted };
  }
  if (table.perSession && usage?.price) {
    let price = 0;
    let sessions = 0;
    const walk = (rows: readonly AgentRow[]) => {
      for (const row of rows) {
        if (row.children.length > 0 && !row.session) {
          walk(row.children);
          continue;
        }
        if (row.noStep && row.usage?.price) {
          price += row.usage.price;
          sessions += row.kind === "rest" ? row.sessionCount : 1;
        }
        walk(row.children);
      }
    };
    walk(table.rows);
    out.outsideSteps = { share: price / usage.price, price, sessions };
  }
  if (usage) {
    const share = cacheReadShare(usage);
    if (share !== undefined) {
      const ctx = contextPerRequest(usage);
      out.cacheRead = { share, ...(ctx !== undefined ? { contextPerRequest: ctx } : {}) };
    }
  }
  const p = parallelism([...wd.finished, ...wd.live], wd);
  if (p) out.parallel = p;
  return out;
}

export function parallelism(runs: readonly StepRun[], wd: Pick<WindowData, "startMs" | "endMs">): { ratio: number; peak: number } | undefined {
  const spans = runs
    .map((run) => {
      const s = Math.max(wd.startMs, parseMs(run.started_at));
      const e = Math.min(wd.endMs, run.finished_at ? parseMs(run.finished_at) : wd.endMs);
      return [s, Math.max(s, e)] as const;
    })
    .filter(([s, e]) => e > s)
    .sort((a, b) => a[0] - b[0]);
  if (spans.length === 0) return undefined;
  let wall = 0;
  let curS = spans[0]![0];
  let curE = spans[0]![1];
  for (const [s, e] of spans.slice(1)) {
    if (s <= curE) curE = Math.max(curE, e);
    else {
      wall += curE - curS;
      curS = s;
      curE = e;
    }
  }
  wall += curE - curS;
  const sum = spans.reduce((acc, [s, e]) => acc + (e - s), 0);
  const events = spans.flatMap(([s, e]) => [
    [s, 1],
    [e, -1],
  ]) as [number, number][];
  events.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  let cur = 0;
  let peak = 0;
  for (const [, d] of events) {
    cur += d;
    peak = Math.max(peak, cur);
  }
  return { ratio: wall > 0 ? Math.max(1, sum / wall) : 1, peak };
}

export interface SourceHost {
  host: string;
  isLocal: boolean;
  through?: string;
  hasLogs: boolean;
}

export function sourceHosts(project: ProjectState, analytics: ProjectAnalytics | undefined): SourceHost[] {
  const out: SourceHost[] = (analytics?.token_hosts ?? []).map((h) => ({
    host: h.host,
    isLocal: h.is_local,
    hasLogs: h.has_logs,
    ...(h.through ? { through: h.through } : {}),
  }));
  const seen = new Set(out.map((h) => h.host));
  for (const s of Object.values(project.sessions)) {
    if (seen.has(s.host)) continue;
    seen.add(s.host);
    out.push({ host: s.host, isLocal: false, hasLogs: false });
  }
  return out;
}

export function flattenSessionUsage(rows: readonly SessionTokenUsage[]): SessionModelUsage[] {
  const out: SessionModelUsage[] = [];
  for (const row of rows) {
    if (row.models.length === 0) {
      const flat: SessionModelUsage = {
        harness: row.harnesses[0] ?? "other",
        model: "other",
        input: row.input,
        cache_write: row.cache_write,
        cache_read: row.cache_read,
        output: row.output,
        requests: row.requests,
      };
      if (row.session && !row.folded_sessions) flat.session = row.session;
      if (row.reasoning !== undefined) flat.reasoning = row.reasoning;
      if (row.price) flat.price = row.price.mix;
      out.push(flat);
      continue;
    }
    for (const m of row.models) {
      const flat: SessionModelUsage = {
        harness: m.harness,
        model: m.model,
        input: m.input,
        cache_write: m.cache_write,
        cache_read: m.cache_read,
        output: m.output,
        requests: m.requests,
      };
      if (row.session && !row.folded_sessions) flat.session = row.session;
      if (m.reasoning !== undefined) flat.reasoning = m.reasoning;
      if (m.price) flat.price = m.price;
      if (m.price_approx) flat.price_approx = true;
      out.push(flat);
    }
  }
  return out;
}
