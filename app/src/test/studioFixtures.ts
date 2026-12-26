import type { MailThreadState, SessionState, Snapshot, ThemePack } from "../api/types";
import { makeNeed, makeProject, makeSnapshot } from "./fixtures";

export const T = "2026-02-10T14:00:00.000Z";
export const IMG = "data:image/png;base64,iVBORw0KGgo=";
export const IMG_LIGHT = "data:image/webp;base64,UklGRg==";

export function fakeContext(): CanvasRenderingContext2D {
  const target: Record<string, unknown> = { imageSmoothingEnabled: true };
  return new Proxy(target, {
    get: (t, key: string) => (key in t ? t[key] : () => undefined),
    set: (t, key: string, value) => {
      t[key] = value;
      return true;
    },
  }) as unknown as CanvasRenderingContext2D;
}

export function session(id: string, overrides: Partial<SessionState> = {}): SessionState {
  return {
    id,
    host: "h-fixture",
    harness: "claude_code",
    last_event: `ev-${id}`,
    last_event_ts: T,
    liveness: "live",
    stalled_on: [],
    ...overrides,
  };
}

export function thread(id: string, overrides: Partial<MailThreadState> = {}): MailThreadState {
  return {
    id,
    status: "open",
    created_at: T,
    updated_at: T,
    messages: [],
    needs_agent_ack: false,
    needs_human_read: true,
    ...overrides,
  } as MailThreadState;
}

export function studioSnapshot(): Snapshot {
  const base = makeSnapshot();
  const alpha = makeProject("alpha", {
    sessions: {
      s1: session("s1", { harness: "claude_code", current_node: "core/one" }),
      s2: session("s2", { harness: "dsh", stalled_on: ["src-need"] }),
      s3: session("s3", { harness: "codex" }),
      s4: session("s4", { harness: "opencode", liveness: "lost" }),
    },
    mail: { th1: thread("th1", { target_session: "s3" }) },
  });
  const beta = makeProject("beta", {
    sessions: { s5: session("s5", { harness: "gemini", liveness: "quiet" }) },
  });
  return {
    ...base,
    state: { ...base.state, projects: { alpha, beta } },
    needs: [makeNeed({ id: "need-1", project: "alpha", source: "src-need", kind: "decide", node: "core/nine", unblocks: [] })],
    presence: [{ key: "p1", harness: "agy", state: "permission", since: T, folder: "ark", project: "beta" }],
  };
}

export function busySnapshot(n: number): Snapshot {
  const base = makeSnapshot();
  const projects = Object.fromEntries(
    Array.from({ length: n }, (_, i) => {
      const slug = `p${i}`;
      return [slug, makeProject(slug, { sessions: { [`w${i}`]: session(`w${i}`, { current_node: `n/${i}` }) } })];
    }),
  );
  return { ...base, state: { ...base.state, projects }, needs: [], presence: [] };
}

export function studioPackFixture(overrides: Partial<ThemePack> = {}): ThemePack {
  return {
    id: "pack:ai-chan-studio",
    slug: "ai-chan-studio",
    name: "AI-chan Studio",
    tokens: { "--page": "#101820", "--st-brass": "#d4af37", "--st-wood": "#553322" },
    room: { modular: true, background: IMG, background_light: IMG_LIGHT },
    sprites: { claude_code: IMG, codex: IMG, gemini: IMG, dsh: IMG },
    plugins: [],
    plugin_errors: [],
    ...overrides,
  };
}
