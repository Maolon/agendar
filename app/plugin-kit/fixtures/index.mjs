const pass = (extra = {}) => ({ outcome: "pass", ...extra });
const off = (code) => ({ outcome: "off", code });

export const FIXTURES = Object.freeze({
  checker: { family: "checker", expected: pass(), durationMs: 4000 },
  "standalone-theme": { family: "standalone", expected: pass(), durationMs: 4000, themeGrant: true },
  "standalone-user": { family: "standalone", expected: pass(), durationMs: 4000 },
  "gl-atlas": { family: "gl-atlas", expected: pass(), durationMs: 4000, cssW: 2400, cssH: 1800, stage: 1.5625 },
  files: { family: "files", expected: pass(), durationMs: 4000 },
  "files-wasm": { family: "files", expected: pass(), durationMs: 4000, grants: ["webgl2", "wasm"] },
  "multi-module": { family: "multi-module", expected: pass(), durationMs: 4000 },
  loopback: { family: "loopback", expected: pass(), durationMs: 8000 },
  nested: { family: "loopback", expected: pass(), durationMs: 8000 },
  "dispose-workers": { family: "hostile", expected: pass(), durationMs: 3000 },
  "ladder-40": { family: "hostile", expected: pass({ level: 2 }), durationMs: 17_000 },
  "ladder-20": { family: "hostile", expected: pass({ level: 1 }), durationMs: 17_000 },
  "perf-checker": { family: "checker", expected: pass({ performance: true }), durationMs: 10_000 },
  "perf-gl-atlas": { family: "gl-atlas", expected: pass({ performance: true }), durationMs: 10_000, cssW: 2400, cssH: 1800, stage: 1.5625 },
  "perf-checker-24": { family: "checker", expected: pass({ performance: true }), durationMs: 10_000, actors: 24 },
  "perf-checker-48": { family: "checker", expected: pass({ performance: true }), durationMs: 10_000, actors: 48 },
  "perf-gl-atlas-24": { family: "gl-atlas", expected: pass({ performance: true }), durationMs: 10_000, actors: 24, cssW: 2400, cssH: 1800, stage: 1.5625 },
  "perf-gl-atlas-48": { family: "gl-atlas", expected: pass({ performance: true }), durationMs: 10_000, actors: 48, cssW: 2400, cssH: 1800, stage: 1.5625 },
  "hostile-i-oversized-bitmap": { family: "hostile", expected: off(7) },
  "hostile-i-nan": { family: "hostile", expected: off(1) },
  "hostile-i-zero": { family: "hostile", expected: off(8) },
  "hostile-i-negative": { family: "hostile", expected: off(8) },
  "hostile-i-out-of-bounds": { family: "hostile", expected: off(8) },
  "hostile-i-anchor": { family: "hostile", expected: off(8) },
  "hostile-i-socket": { family: "hostile", expected: off(8) },
  "hostile-i-wrong-count": { family: "hostile", expected: off(1) },
  "hostile-i-declined": { family: "hostile", expected: off(1) },
  "hostile-i-negative-y": { family: "hostile", expected: pass(), durationMs: 2000 },
  "hostile-k-spin": { family: "hostile", expected: off(9) },
  "hostile-o-flood": { family: "hostile", expected: off(6) },
  "hostile-p-giant": { family: "hostile", expected: off(1) },
  "hostile-q-unsolicited": { family: "hostile", expected: off(5), actors: 1, startDelayMs: 100 },
  "hostile-q-duplicate": { family: "hostile", expected: off(5) },
  "hostile-q-stale": { family: "hostile", expected: off(5) },
  "hostile-q-future": { family: "hostile", expected: off(5) },
  "hostile-r-burst": { family: "hostile", expected: off(7) },
  "hostile-u-id": { family: "hostile", expected: off(2) },
  "hostile-u-slots": { family: "hostile", expected: off(2) },
  "hostile-u-nonce": { family: "hostile", expected: off(4) },
  "hostile-u-manifest": { family: "hostile", expected: off(4) },
  "hostile-v-list": { family: "hostile", expected: off(1) },
  "hostile-v-range": { family: "hostile", expected: off(1) },
  "hostile-v-duplicate": { family: "hostile", expected: off(1) },
  "hostile-v-extra": { family: "hostile", expected: off(1) },
  "hostile-w-early-inited": { family: "hostile", expected: off(3) },
  "hostile-w-double-ready": { family: "hostile", expected: off(3) },
  "hostile-x-queued": { family: "hostile", expected: off(5), actors: 1 },
});

export const FIXTURE_NAMES = Object.freeze(Object.keys(FIXTURES));
export const APP_ONLY_FIXTURES = Object.freeze(["install-changes", "standalone-ac", "ab-arm", "ab-check"]);

export function fixtureDefinition(name) {
  return FIXTURES[name] ?? null;
}
