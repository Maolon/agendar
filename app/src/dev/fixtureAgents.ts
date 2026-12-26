import type {
  DeliveryState,
  FeatureState,
  HumanWait,
  ModelTokenUsage,
  PriceMix,
  PricedUsage,
  ProjectAnalytics,
  ProjectState,
  SessionState,
  SessionModelUsage,
  SessionTokenUsage,
  StepRun,
  StepUsage,
  TokenSlot,
  TokenUsage,
  WindowPrice,
} from "../api/types";

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const LOCAL = "h-01h0000000000000000004desk";
const REMOTE = "h-01h0000000000000000004b00k";
const ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

function ulidOf(ms: number, tail: string): string {
  let time = Math.max(0, Math.floor(ms));
  let head = "";
  for (let i = 0; i < 10; i += 1) {
    head = ALPHABET[time % 32]! + head;
    time = Math.floor(time / 32);
  }
  return `${head}${tail.padStart(16, "0")}`;
}

const RATES: Record<string, [number, number, number, number] | undefined> = {
  "claude-opus-5-5": [5, 6.25, 0.5, 25],
  "claude-fable-5-2": [3, 3.75, 0.3, 15],
  "gemini-4-neon": [2, 2, 0.15, 12],
  "gemini-4-hydrogen-tiered-high": [1, 1, 0.1, 6],
};
const APPROX = new Set(["gemini-4-hydrogen-tiered-high"]);

interface Lane {
  session?: string;
  harness: string;
  model: string;
  spans: [number, number][];
  rate: number;
}

interface Row {
  hour: number;
  session?: string;
  harness: string;
  model: string;
  requests: number;
  input: number;
  cache_write: number;
  cache_read: number;
  output: number;
  reasoning: number;
}

function rng(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (s * 1664525 + 1013904223) >>> 0;
    return s / 4294967296;
  };
}

function mixOf(r: { input: number; cache_write: number; cache_read: number; output: number }, model: string): PriceMix | undefined {
  const rate = RATES[model];
  if (!rate) return undefined;
  const input = (r.input * rate[0]) / 1e6;
  const cache_write = (r.cache_write * rate[1]) / 1e6;
  const cache_read = (r.cache_read * rate[2]) / 1e6;
  const output = (r.output * rate[3]) / 1e6;
  return { input, cache_write, cache_read, output, total: input + cache_write + cache_read + output };
}

function addMix(into: PriceMix, mix: PriceMix): void {
  into.input += mix.input;
  into.cache_write += mix.cache_write;
  into.cache_read += mix.cache_read;
  into.output += mix.output;
  into.total += mix.total;
}

function sumRows(rows: readonly Row[]) {
  const out = { input: 0, cache_write: 0, cache_read: 0, output: 0, reasoning: 0, requests: 0 };
  for (const r of rows) {
    out.input += r.input;
    out.cache_write += r.cache_write;
    out.cache_read += r.cache_read;
    out.output += r.output;
    out.reasoning += r.reasoning;
    out.requests += r.requests;
  }
  return out;
}

function priced(rows: readonly Row[]): PriceMix | undefined {
  let mix: PriceMix | undefined;
  for (const r of rows) {
    const m = mixOf(r, r.model);
    if (!m) continue;
    mix ??= { input: 0, cache_write: 0, cache_read: 0, output: 0, total: 0 };
    addMix(mix, m);
  }
  return mix;
}

function modelRows(rows: readonly Row[]): ModelTokenUsage[] {
  const by = new Map<string, Row[]>();
  for (const r of rows) {
    const key = `${r.harness}\u0000${r.model}`;
    by.set(key, [...(by.get(key) ?? []), r]);
  }
  return [...by.values()]
    .map((list) => {
      const s = sumRows(list);
      const first = list[0]!;
      const price = priced(list);
      const row: ModelTokenUsage = {
        harness: first.harness,
        model: first.model,
        input: s.input,
        cache_write: s.cache_write,
        cache_read: s.cache_read,
        output: s.output,
        requests: s.requests,
      };
      if (s.reasoning) row.reasoning = s.reasoning;
      if (price) {
        row.price = price;
        row.priced_as = first.model.startsWith("gemini") ? `gemini/${first.model.replace("-tiered-high", "")}` : first.model;
        if (APPROX.has(first.model)) row.price_approx = true;
      }
      return row;
    })
    .sort((a, b) => b.input + b.output - (a.input + a.output));
}

function windowPrice(rows: readonly Row[]): WindowPrice {
  const models = modelRows(rows);
  const mix: PriceMix = { input: 0, cache_write: 0, cache_read: 0, output: 0, total: 0 };
  let alias = 0;
  let none = 0;
  let tokensNoPrice = 0;
  for (const m of models) {
    if (m.price) {
      addMix(mix, m.price);
      if (m.price_approx) alias += 1;
    } else {
      none += 1;
      tokensNoPrice += m.input + m.cache_write + m.cache_read + m.output;
    }
  }
  return { mix, models_by_alias: alias, models_no_price: none, tokens_no_price: tokensNoPrice };
}

function tokenUsage(rows: readonly Row[], through: string): TokenUsage {
  const s = sumRows(rows);
  const byHarness = new Map<string, Row[]>();
  for (const r of rows) byHarness.set(r.harness, [...(byHarness.get(r.harness) ?? []), r]);
  return {
    input: s.input,
    cache_write: s.cache_write,
    cache_read: s.cache_read,
    output: s.output,
    reasoning: s.reasoning,
    coverage: "complete",
    through,
    by_harness: [...byHarness.entries()].map(([harness, list]) => {
      const h = sumRows(list);
      return { harness, input: h.input, cache_write: h.cache_write, cache_read: h.cache_read, output: h.output, reasoning: h.reasoning, requests: h.requests };
    }),
  };
}

function sessionModelRows(rows: readonly Row[]): SessionModelUsage[] {
  const by = new Map<string, Row[]>();
  for (const r of rows) {
    const key = `${r.session ?? ""}\u0000${r.harness}\u0000${r.model}`;
    by.set(key, [...(by.get(key) ?? []), r]);
  }
  return [...by.values()].map((list) => {
    const s = sumRows(list);
    const first = list[0]!;
    const price = priced(list);
    const row: SessionModelUsage = {
      harness: first.harness,
      model: first.model,
      input: s.input,
      cache_write: s.cache_write,
      cache_read: s.cache_read,
      output: s.output,
      requests: s.requests,
    };
    if (first.session) row.session = first.session;
    if (s.reasoning) row.reasoning = s.reasoning;
    if (price) row.price = price;
    if (APPROX.has(first.model)) row.price_approx = true;
    return row;
  });
}

function sessionRows(rows: readonly Row[]): SessionTokenUsage[] {
  const by = new Map<string, SessionModelUsage[]>();
  for (const m of sessionModelRows(rows)) {
    const key = m.session ?? "";
    by.set(key, [...(by.get(key) ?? []), m]);
  }
  return [...by.values()].map((models) => {
    const sum = (k: "input" | "cache_write" | "cache_read" | "output" | "requests") =>
      models.reduce((n, m) => n + m[k], 0);
    const reasoning = models.reduce((n, m) => n + (m.reasoning ?? 0), 0);
    const priced = models.filter((m) => m.price);
    const row: SessionTokenUsage = {
      harnesses: [...new Set(models.map((m) => m.harness))].sort(),
      requests: sum("requests"),
      input: sum("input"),
      cache_write: sum("cache_write"),
      cache_read: sum("cache_read"),
      output: sum("output"),
      models: models.map((m) => {
        const { session: _session, ...model } = m;
        return model;
      }),
    };
    if (models[0]?.session) row.session = models[0].session;
    if (reasoning) row.reasoning = reasoning;
    if (priced.length > 0) {
      const mix = { input: 0, cache_write: 0, cache_read: 0, output: 0, total: 0 };
      for (const m of priced) for (const k of Object.keys(mix) as (keyof typeof mix)[]) mix[k] += m.price![k];
      row.price = {
        mix,
        models_by_alias: models.filter((m) => m.price_approx).length,
        models_no_price: models.length - priced.length,
        tokens_no_price: 0,
      };
    }
    return row;
  });
}

function unattributed(scale: number): PricedUsage {
  const rows: Row[] = [
    { hour: 0, harness: "claude_code", model: "claude-opus-5-5", requests: 900 * scale, input: 9e6 * scale, cache_write: 2e6 * scale, cache_read: 9e8 * scale, output: 4e6 * scale, reasoning: 0 },
    { hour: 0, harness: "claude_code", model: "claude-fable-5-2", requests: 400 * scale, input: 4e6 * scale, cache_write: 1e6 * scale, cache_read: 3e8 * scale, output: 2e6 * scale, reasoning: 0 },
    { hour: 0, harness: "codex", model: "gpt-6-luna", requests: 60 * scale, input: 6e5 * scale, cache_write: 0, cache_read: 4e7 * scale, output: 2e5 * scale, reasoning: 1e5 * scale },
  ];
  const s = sumRows(rows);
  const models = modelRows(rows);
  return { ...s, price: windowPrice(rows), models };
}

interface StepPlan {
  node: string;
  title: string;
  session: string;
  harness: string;
  host: string;
  start: number;
  minutes: number;
  est?: [number, number];
  review?: "accepted" | "sent_back" | "pending";
  waitMin?: number;
}

export function seedAgentsFixture(project: ProjectState, anchor: string, full: boolean): ProjectAnalytics {
  const A = Date.parse(anchor);
  const random = rng(7);
  const sid = (n: number, tail: string) => ulidOf(A - 40 * DAY + n * HOUR, tail);
  const ORCH = sid(1, "ORCH00004KQ2");
  const WORKER = sid(2, "WKR000HRDR");
  const SOLO = sid(3, "SOLO0007Q4N");
  const PAGE = sid(4, "AGY0000PAGE");
  const N8R2M = sid(5, "AGY00008R2M");
  const OLD = sid(6, "AGY00000OLD");
  const QUIET = [7, 8, 9, 10, 11, 12].map((n) => sid(n, `AGYQ${n}`));

  const session = (id: string, harness: SessionState["harness"], host: string, last: number, live: boolean, extra: Partial<SessionState> = {}): SessionState => ({
    id,
    host,
    harness,
    last_event: ulidOf(last, `${id.slice(-6)}E`),
    last_event_ts: new Date(last).toISOString(),
    liveness: live ? "live" : "quiet",
    stalled_on: [],
    ...extra,
  });
  const sessions: SessionState[] = [
    session(ORCH, "claude_code", LOCAL, A - 2 * 60_000, true, { current_node: "library/redesign" }),
    session(WORKER, "claude_code", LOCAL, A - 60_000, true),
    session(SOLO, "claude_code", LOCAL, A - 3 * DAY, false),
    session(PAGE, "agy", LOCAL, A - 6 * DAY, false),
    session(N8R2M, "agy", LOCAL, A - 2 * DAY, false),
    session(OLD, "agy", REMOTE, A - 18 * DAY, false),
    ...QUIET.map((id, i) => session(id, "agy", LOCAL, A - (i * 3 + 1) * HOUR - i * DAY, false)),
  ];
  if (full) {
    Object.assign(sessions[0]!, { children: [WORKER], role: "orchestrator", model: "claude-opus-5-5", effort: "high" });
    Object.assign(sessions[1]!, { parent: ORCH, role: "worker", model: "claude-fable-5-2" });
    Object.assign(sessions[2]!, { role: "solo", model: "claude-opus-5-5" });
    for (const s of sessions.slice(3)) Object.assign(s, { role: "solo", model: "gemini-4-neon" });
  }
  for (const s of sessions) project.sessions[s.id] = s;

  const plans: StepPlan[] = [
    { node: "reader/cover-art", title: "Cover art", session: PAGE, harness: "agy", host: LOCAL, start: -6.6 * DAY, minutes: 160, est: [60, 180], waitMin: 4 },
    { node: "reader/page-layout", title: "Page layout", session: PAGE, harness: "agy", host: LOCAL, start: -6.4 * DAY, minutes: 125, est: [60, 180] },
    { node: "reader/illustrations", title: "Illustrations", session: PAGE, harness: "agy", host: LOCAL, start: -6.2 * DAY, minutes: 72, est: [45, 90], review: "accepted" },
    { node: "stats/reading-time", title: "Reading time", session: PAGE, harness: "agy", host: LOCAL, start: -6.05 * DAY, minutes: 91, est: [45, 90], review: "accepted", waitMin: 2 },
    { node: "settings/language", title: "Settings: language", session: PAGE, harness: "agy", host: LOCAL, start: -5.9 * DAY, minutes: 38, est: [30, 60], review: "accepted" },
    { node: "library/badges", title: "Library badges", session: PAGE, harness: "agy", host: LOCAL, start: -5.8 * DAY, minutes: 26, est: [20, 40] },
    { node: "sync/highlights", title: "Highlight sync", session: SOLO, harness: "claude_code", host: LOCAL, start: -4.5 * DAY, minutes: 141, est: [45, 105], review: "accepted", waitMin: 55 },
    { node: "library/tags", title: "Article tags", session: SOLO, harness: "claude_code", host: LOCAL, start: -4.3 * DAY, minutes: 40, est: [30, 60], review: "sent_back" },
    { node: "library/cache-cleanup", title: "Cache cleanup", session: SOLO, harness: "claude_code", host: LOCAL, start: -3.6 * DAY, minutes: 64, est: [45, 90], review: "pending" },
    { node: "reader/type-scale", title: "Type scale", session: N8R2M, harness: "agy", host: LOCAL, start: -2.9 * DAY, minutes: 112, est: [120, 240], review: "accepted", waitMin: 28 },
    { node: "feeds/refresh", title: "Feed refresh", session: N8R2M, harness: "agy", host: LOCAL, start: -2.75 * DAY, minutes: 78, est: [40, 90], review: "accepted", waitMin: 14 },
    { node: "library/weekly-digest", title: "Weekly digest", session: N8R2M, harness: "agy", host: LOCAL, start: -2.6 * DAY, minutes: 41, est: [20, 50], review: "accepted" },
    { node: "library/shelf-order", title: "Shelf order", session: N8R2M, harness: "agy", host: LOCAL, start: -2.5 * DAY, minutes: 14, est: [10, 30] },
    { node: "sync/image-cache", title: "Image cache", session: OLD, harness: "agy", host: REMOTE, start: -19 * DAY, minutes: 95, est: [60, 120], review: "accepted" },
    { node: "sync/bookmarks", title: "Bookmark sync", session: OLD, harness: "agy", host: REMOTE, start: -18.6 * DAY, minutes: 50, est: [30, 60], review: "accepted" },
  ];

  const lanes: Lane[] = [
    { session: ORCH, harness: "claude_code", model: "claude-opus-5-5", spans: [[-40 * 60_000, 0]], rate: 160 },
    { session: WORKER, harness: "claude_code", model: "claude-fable-5-2", spans: [[-6 * 60_000, 0]], rate: 20 },
    { session: SOLO, harness: "claude_code", model: "claude-opus-5-5", spans: [[-4.5 * DAY, -4.2 * DAY], [-3.6 * DAY, -3.5 * DAY]], rate: 38 },
    { session: PAGE, harness: "agy", model: "gemini-4-neon", spans: [[-6.6 * DAY, -5.75 * DAY]], rate: 26 },
    { session: N8R2M, harness: "agy", model: "gemini-4-neon", spans: [[-2.9 * DAY, -2.45 * DAY]], rate: 30 },
    { session: N8R2M, harness: "agy", model: "gemini-4-hydrogen-tiered-high", spans: [[-2.6 * DAY, -2.55 * DAY]], rate: 12 },
    { session: OLD, harness: "agy", model: "gemini-4-neon", spans: [[-19 * DAY, -18.5 * DAY]], rate: 20 },
    ...QUIET.map((id, i): Lane => ({
      session: id,
      harness: "agy",
      model: "gemini-4-neon",
      spans: [[-(i * 3 + 1) * HOUR - i * DAY - 3 * HOUR, -(i * 3 + 1) * HOUR - i * DAY]],
      rate: 18,
    })),
    { harness: "pi", model: "glm-5.4", spans: [[-5 * DAY, -4.9 * DAY], [-1.2 * DAY, -1.1 * DAY]], rate: 14 },
  ];

  const rows: Row[] = [];
  const firstHour = Math.floor((A - 30 * DAY) / HOUR) * HOUR;
  for (let hour = firstHour; hour <= A; hour += HOUR) {
    for (const lane of lanes) {
      const overlap = lane.spans.reduce((sum, [s, e]) => sum + Math.max(0, Math.min(hour + HOUR, A + e) - Math.max(hour, A + s)), 0);
      if (overlap <= 0) continue;
      const requests = Math.max(1, Math.round(lane.rate * (overlap / HOUR) * (0.7 + random() * 0.6)));
      const cc = lane.harness === "claude_code";
      const row: Row = {
        hour,
        harness: lane.harness,
        model: lane.model,
        requests,
        input: Math.round(requests * (cc ? 3_000 : 6_000) * (0.8 + random() * 0.4)),
        cache_write: cc ? Math.round(requests * 9_000 * (0.8 + random() * 0.4)) : 0,
        cache_read: Math.round(requests * (cc ? 110_000 : 250_000) * (0.85 + random() * 0.3)),
        output: Math.round(requests * (cc ? 1_400 : 1_350) * (0.8 + random() * 0.4)),
        reasoning: cc ? 0 : Math.round(requests * 450),
      };
      if (lane.session) row.session = lane.session;
      rows.push(row);
    }
  }
  const inWindow = (days: number) => rows.filter((r) => r.hour + HOUR > A - days * DAY);

  const steps: StepRun[] = [];
  const waits: HumanWait[] = [];
  plans.forEach((p, i) => {
    const start = A + p.start;
    const end = start + p.minutes * 60_000;
    const run: StepRun = {
      node: p.node,
      title: p.title,
      session: p.session,
      harness: p.harness as StepRun["harness"],
      host: p.host,
      started_at: new Date(start).toISOString(),
      finished_at: new Date(end).toISOString(),
      duration_ms: end - start,
    };
    if (full) {
      const inside = rows.filter((r) => r.session === p.session && r.hour + HOUR > start && r.hour < end);
      const share = (r: Row) => Math.max(0, Math.min(r.hour + HOUR, end) - Math.max(r.hour, start)) / HOUR;
      const scaled = inside.map((r) => ({ ...r, requests: r.requests * share(r), input: r.input * share(r), cache_write: r.cache_write * share(r), cache_read: r.cache_read * share(r), output: r.output * share(r), reasoning: r.reasoning * share(r) }));
      const s = sumRows(scaled);
      const usage: StepUsage = {
        requests: Math.round(s.requests),
        input: Math.round(s.input),
        cache_write: Math.round(s.cache_write),
        cache_read: Math.round(s.cache_read),
        output: Math.round(s.output),
      };
      if (s.reasoning) usage.reasoning = Math.round(s.reasoning);
      const price = priced(scaled);
      if (price) usage.price = price;
      run.usage = usage;
    }
    steps.push(run);
    const feature: FeatureState = {
      node: p.node,
      title: p.title,
      slice: "Agents fixture",
      demo_kind: "screenshot",
      priority: 1,
      paused: false,
      handoff: false,
      depends_on: [],
      field_sources: {},
      field_revisions: {},
      graph_revision: "rev0",
      progress: p.review === "accepted" ? "verified" : "done",
      gate: "open",
      basis: "firm",
      liveness: "quiet",
      assumptions: [],
      taints: [],
      waits_on: [],
      unblocks: [],
      session: p.session,
    };
    if (p.est) {
      feature.eta = {
        agent_range: { min_s: p.est[0] * 60, max_s: p.est[1] * 60 },
        anchor: run.started_at,
        paused_s: 0,
        agent_finish: { earliest: run.started_at, latest: run.finished_at! },
        late_by_s: 0,
        paused: false,
      };
    }
    project.features[p.node] ??= feature;
    if (p.review) {
      const id = ulidOf(end, `DLV${i}`);
      const delivery: DeliveryState = {
        id,
        node: p.node,
        attempt: ulidOf(start, `ATT${i}`),
        name: p.title,
        demos: [],
        criteria: [],
        disclosure: { proven: [], not_proven_yet: [], faked_for_now: [] },
        review: p.review,
        review_history: [],
        review_frontier: [],
        review_conflict: false,
        revision: "0".repeat(64),
      };
      if (p.review !== "pending") delivery.review_event = ulidOf(end + 20 * 60_000, `REV${i}`);
      project.deliveries[id] = delivery;
    }
    if (p.waitMin) {
      const asked = start + (end - start) * 0.35;
      waits.push({
        id: ulidOf(asked, `ASK${i}`),
        kind: "decision",
        label: `Question on ${p.title}`,
        host: LOCAL,
        asked_at: new Date(asked).toISOString(),
        answered_at: new Date(asked + p.waitMin * 60_000).toISOString(),
        wait_ms: p.waitMin * 60_000,
        node: p.node,
      });
    }
  });
  const liveNode = "library/redesign";
  project.features[liveNode] ??= {
    node: liveNode,
    title: "Library redesign",
    slice: "Agents fixture",
    demo_kind: "screenshot",
    priority: 1,
    paused: false,
    handoff: false,
    depends_on: [],
    field_sources: {},
    field_revisions: {},
    graph_revision: "rev0",
    progress: "doing",
    gate: "open",
    basis: "firm",
    liveness: "live",
    assumptions: [],
    taints: [],
    waits_on: [],
    unblocks: [],
    session: ORCH,
    attempt: ulidOf(A - 12 * 60_000, "ATTLIVE"),
    claim: { state: "held", since: new Date(A - 12 * 60_000).toISOString(), last_word: new Date(A - 60_000).toISOString() },
  };
  steps.push({
    node: liveNode,
    title: "Library redesign",
    session: ORCH,
    harness: "claude_code",
    host: LOCAL,
    started_at: new Date(A - 12 * 60_000).toISOString(),
    duration_ms: 12 * 60_000,
  });
  steps.sort((a, b) => a.started_at.localeCompare(b.started_at));
  waits.push({
    id: ulidOf(A - 9 * HOUR, "ASKHO"),
    kind: "handoff",
    label: "approved handoff",
    host: REMOTE,
    asked_at: new Date(A - 15 * HOUR - 9 * 60_000).toISOString(),
    answered_at: new Date(A - 9 * HOUR).toISOString(),
    wait_ms: 6 * HOUR + 9 * 60_000,
    thread_id: ulidOf(A - 16 * HOUR, "THR"),
  });
  waits.sort((a, b) => a.answered_at.localeCompare(b.answered_at));

  const through = new Date(A).toISOString();
  const slots: TokenSlot[] = [];
  const slotBy = new Map<string, Row[]>();
  for (const r of inWindow(30)) {
    const key = `${r.hour}\u0000${r.harness}`;
    slotBy.set(key, [...(slotBy.get(key) ?? []), r]);
  }
  for (const list of slotBy.values()) {
    const first = list[0]!;
    const s = sumRows(list);
    const price = priced(list);
    const slot: TokenSlot = {
      start: new Date(first.hour).toISOString(),
      harness: first.harness,
      new_tokens: s.input + s.cache_write + s.output,
      cache_read: s.cache_read,
      requests: s.requests,
    };
    if (price) slot.price = price.total;
    const unpriced = list.filter((r) => !RATES[r.model]);
    if (unpriced.length) slot.tokens_no_price = unpriced.reduce((sum, r) => sum + r.input + r.cache_write + r.cache_read + r.output, 0);
    slots.push(slot);
  }
  slots.sort((a, b) => a.start.localeCompare(b.start) || a.harness.localeCompare(b.harness));

  const analytics: ProjectAnalytics = {
    steps,
    waits,
    daily_finished: [],
    by_harness: [],
    reviews: { accepted: 0, sent_back: 0, corrected: 0, instant_excluded: 0 },
    token_models_24h: modelRows(inWindow(1)),
    token_models_7d: modelRows(inWindow(7)),
    token_models_30d: modelRows(inWindow(30)),
    token_slots: slots,
    token_hosts: [{ host: LOCAL, is_local: true, has_logs: true, through }],
    tokens_7d: tokenUsage(inWindow(7), through),
    tokens_30d: tokenUsage(inWindow(30), through),
    price_24h: windowPrice(inWindow(1)),
    price_7d: windowPrice(inWindow(7)),
    price_30d: windowPrice(inWindow(30)),
    unattributed_24h: unattributed(1),
    unattributed_7d: unattributed(3),
    unattributed_30d: unattributed(9),
    price_table: { repo: "BerriAI/litellm", commit: "b80037679dbd63fc754a164755792fd53b2517f1", date: "2026-12-04T21:33:02.000Z", origin: "bundled", models: 4588 },
  };
  if (full) {
    analytics.token_sessions_24h = sessionRows(inWindow(1));
    analytics.token_sessions_7d = sessionRows(inWindow(7));
    analytics.token_sessions_30d = sessionRows(inWindow(30));
  }
  project.summary.calibration = [
    { harness: "claude_code", samples: 9, ratio_milli: 2080 },
    { harness: "agy", samples: 12, ratio_milli: 920 },
  ];
  project.stats = {
    agents_running: 2,
    agents_idle: 0,
    agents_stalled: 0,
    finished_24h: 0,
    agent_ms_24h: 0,
    timed_steps: plans.length,
    instant_excluded: 0,
    tokens: tokenUsage(inWindow(1), through),
    analytics,
  };
  return analytics;
}
