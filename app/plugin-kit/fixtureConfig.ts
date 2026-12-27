export interface FixtureResult {
  row: string;
  context: string;
  pass: boolean;
  details?: unknown;
}

export interface FixtureConfig {
  row?: string;
  violation?: number;
  negativeY?: boolean;
  cleanup?: { closed: number; forwarded: number };
  stress?: number;
  perf?: "checker" | "gl-atlas";
  ladder?: 20 | 40;
  disposeWorkers?: boolean;
  ab?: "arm" | "check";
  required?: string[];
}

const networkContexts = ["frame", "gate", "plugin", "nested"];
const LOOPBACK_REQUIRED = [
  "a:frame", "h:frame", "l:frame-header-only", "m:gate", "m-live-pair:gate", "n:gate", "j:nested",
  ...["c"].flatMap((row) => ["frame", "gate", "plugin"].map((context) => `${row}:${context}`)),
  ...["b", "d", "e", "f", "g", "y"].flatMap((row) => networkContexts.map((context) => `${row}:${context}`)),
];

export function fixtureConfig(fixture: string): FixtureConfig {
  if (fixture === "loopback") return { required: LOOPBACK_REQUIRED };
  if (fixture === "files" || fixture === "files-wasm") return { required: ["z:plugin", "aa:plugin"] };
  if (fixture === "multi-module") return { required: ["multi-module:plugin"] };
  if (fixture === "install-changes") return { required: ["t:native"] };
  if (fixture === "standalone-ac") return { required: ["ac:native"] };
  if (fixture === "gl-atlas") return { required: ["gl-atlas:plugin"] };
  if (fixture === "dispose-workers") return { row: "s", disposeWorkers: true };
  if (fixture === "ab-arm") return { ab: "arm" };
  if (fixture === "ab-check") return { ab: "check" };
  if (fixture === "ladder-40") return { ladder: 40, row: "ladder-40" };
  if (fixture === "ladder-20") return { ladder: 20, row: "ladder-20" };
  const perf = fixture.match(/^perf-(checker|gl-atlas)(?:-(24|48))?$/);
  if (perf) return { perf: perf[1] as "checker" | "gl-atlas", stress: perf[2] ? Number(perf[2]) : undefined };
  if (!fixture.startsWith("hostile-")) return {};
  if (fixture === "hostile-i-negative-y") return { row: "i", negativeY: true };
  if (fixture.startsWith("hostile-i-")) return { row: "i" };
  if (fixture === "hostile-k-spin") return { row: "k", violation: 9 };
  if (fixture === "hostile-o-flood") return { row: "o", violation: 6 };
  if (fixture === "hostile-p-giant") return { row: "p", violation: 1 };
  if (fixture.startsWith("hostile-q-")) return { row: "q", violation: 5 };
  if (fixture === "hostile-r-burst") return { row: "r", violation: 7, cleanup: { closed: 100, forwarded: 0 } };
  if (fixture === "hostile-x-queued") return { row: "x", violation: 5, cleanup: { closed: 51, forwarded: 0 } };
  if (fixture === "hostile-u-id" || fixture === "hostile-u-slots") return { row: "u", violation: 2 };
  if (fixture === "hostile-u-nonce" || fixture === "hostile-u-manifest") return { row: "u", violation: 4 };
  if (fixture.startsWith("hostile-v-")) return { row: "v", violation: 1 };
  if (fixture.startsWith("hostile-w-")) return { row: "w", violation: 3 };
  return { row: "unknown" };
}

export function percentile(values: readonly number[], quantile: number): number {
  if (!values.length) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.max(0, Math.min(sorted.length - 1, Math.ceil(sorted.length * quantile) - 1))]!;
}

export function distribution(values: readonly number[]) {
  return {
    samples: values.length,
    p50: percentile(values, 0.5),
    p95: percentile(values, 0.95),
    p99: percentile(values, 0.99),
    longest: values.length ? Math.max(...values) : 0,
  };
}
