# Agendar plugin conformance kit 1.0.0

Check an `agendar-plugin/1` plugin **without installing or running Agendar**. The kit verifies a snapshot, serves only those verified bytes through `agendar-plugin:`, mounts the production iframe/runner/gate/boot path in native WebKit, drives the one-credit host scheduler and degrade ladder, and writes a machine-readable conformance report.

The kit is self-contained. Its runtime does not import Agendar, `app/src/`, a package registry, or a browser automation service. The checked-in `v1.d.ts` and `vocab-v1.json` are byte-identical to the app's frozen interface files; tests also compare `runtime/runner.mjs`, `gate.mjs`, and `boot.mjs` with the exact generated production bytes.

## Requirements and WebKit choice

- macOS with `swiftc` (Xcode Command Line Tools) and Node.js 20 or newer.
- No `npm install` or Playwright download is needed.
- The runner compiles a small, temporary Swift `WKWebView` app (about **133 KiB** for the measured arm64 binary), launches it through LaunchServices, and removes it afterward. This uses the same WebKit engine as Agendar's macOS app. A transparent, non-key 1×1 host window keeps WebKit unoccluded without showing a window. The checker fixture proves the result: approximately 60 rAF callbacks/s in the reference run, rather than a hidden page's zero callbacks.

This kit is currently a macOS/WKWebView conformance tool. It does not claim Linux WebKitGTK or Windows WebView2 coverage.

## Vendor and check a plugin

Copy the entire `plugin-kit/` directory into your repository and run:

```sh
node plugin-kit/run.mjs path/to/your/plugin
```

If your package links the included bin, the same command is:

```sh
agendar-plugin-check path/to/your/plugin
```

The input can be either:

- a **standalone pack** with `plugin.json` containing `{"format":"agendar-plugin-pack/1","plugin":{…manifest…}}`; or
- a **theme directory** with `theme.json` and `plugins[]`. The runnable `studio.actors/1` candidate is checked.

Every declared file is confined to the pack and verified for its path, extension, SHA-256, image magic, individual size, and total plugin size. Manifest and theme JSON are capped at 256 KiB. The mount uses the verified in-memory snapshot, not later disk reads. Verification diagnostics contain error codes and safe messages, not local filesystem paths.

Useful options:

```sh
node plugin-kit/run.mjs path/to/your/plugin \
  --actors 6 --stage 1.18 --dpr 2 --frames frames.csv --report report.json
```

- `--actors 0..64`: default `6`.
- `--stage 0.05..4`: default `0.78125`, the Studio transform at 1200×800 CSS px.
- `--dpr 1..3`: default `1`.
- `--duration 500..60000`: running measurement time in ms; fixture defaults vary for ladder and stress checks.
- `--frames FILE.csv` or `--frames FILE.json`: per-frame rows for a single run.
- `--report FILE.json`: also save the structured stdout report.
- `--help`: full CLI usage.

The command prints JSON to stdout. Diagnostics and per-fixture suite progress go to stderr.

## First-party fixtures

Run one fixture or the complete standalone matrix:

```sh
node plugin-kit/run.mjs --fixture checker
node plugin-kit/run.mjs --fixture files-wasm --frames files.json
node plugin-kit/run.mjs --all-fixtures --report suite.json
node plugin-kit/run.mjs --list-fixtures
```

The suite covers checker, theme-declared and user-chosen standalone attachments, full-size GL atlas, files with and without `wasm`, dynamic multi-module loading, plugin/nested-Worker loopback probes, disposal workload, the 20 ms and 40 ms ladder workloads, six performance/stress variants, and every `hostile-*` schema, lifecycle, credit, rate, geometry, giant-clone, and bitmap probe. Fixture source is first-party code already in this kit. Production boot has no test-only `ctx.report`; the fixture materializer turns a failed probe report into a fatal plugin error, so the production gate and boot bytes remain unchanged.

An expected hostile teardown is a **pass** when the actual gate violation has the specified code. For example:

```sh
node plugin-kit/run.mjs --fixture hostile-k-spin
# exit 0: expected off, actual off, gate code 9
```

`install-changes`, `standalone-ac`, `ab-arm`, and `ab-check` deliberately remain app-only fixtures in `ship-gate.mjs` because they require Agendar's install record, production attachment resolver, two independent app mounts, or persistent hang sentinel. The headless `standalone-theme` and `standalone-user` fixtures cover their exact `hello.files` sets and granted-asset reads.

## Read the report

Top-level fields:

- `outcome`: `pass` only when verification and the expected runtime outcome both conform.
- `verification`: source, path-free errors, snapshot digest, declared file sizes/hashes, and candidate status.
- `expected` / `actual`: expected pass or expected off-with-code versus the observed lifecycle result.
- `lifecycle`: numeric-timestamped `gate-ready`, `ready`, `inited`, `violation`, `dead`, and host records.
- `violations`: every gate violation and its numeric code.
- `transitions`: every degrade level/scale/epoch/park/teardown transition.
- `frames`: the same rows available through `--frames`.
- `measures`:
  - `recordHandlerMs`: host record receive/revalidate/close/bookkeeping p50/p95/p99;
  - `tickToFrameMs`: host-clock tick-send to frame-record latency p50/p95/p99;
  - `framesPerSecond` and `rafFramesPerSecond`;
  - `hostRafGap` and the pre-mount `spriteBaseline`; per-sample timestamps/gaps are also in `rafSamples` and `--raf`;
  - `environment.crossOriginIsolated` and the observed `environment.clockResolutionMs` (smallest nonzero `performance.now()` delta over 1,000 reads);
  - `ladder`: final level, resolution scale, parked/teardown state;
  - `budgets`: record-handler p95 ≤2 ms and rAF-gap p95 ≤baseline +4 ms.

The one-credit scheduler never queues ticks. Level 0 targets 60 Hz; levels 1 and 2 target 30 and 15 Hz. The 20 ms workload must settle at level 1 and the 40 ms workload at level 2. The performance variants run for ten seconds at 6, 24, or 48 actors.

## Per-frame file

```sh
node plugin-kit/run.mjs --fixture checker --frames checker.csv
```

CSV header:

```text
seq,tick_sent_ts,frame_received_ts,cpuMs,draws,fallbacks,painted_ts,handler_ms
```

JSON contains the same field names. Each row represents one frame record received by the host. `tick_sent_ts` is `performance.timeOrigin + performance.now()` on the sending host; `frame_received_ts` uses the same clock when the host receives the frame record. `painted_ts` marks the first host paint of that record and `handler_ms` is its per-record host handler time. Missing optional stats or a record not painted before the run ends produce empty CSV cells (`null` in JSON). The gate's fourth reserved stats lane carries presence bits, so an omitted `cpuMs` is distinguishable from an explicit zero.

Use `--raf run-raf.csv` for unrounded per-sample host rAF timestamps and gaps (`ts,gap_ms`). The first measured gap is omitted, so each listed gap equals the difference between adjacent listed timestamps. `--sprite-only` keeps the same display, stage and actor settings without mounting a plugin, for a sprite-loop rAF baseline. `--css-width` and `--css-height` pin a shared host viewport across different packs. Timestamps are not rounded; the report states WebKit's actual clock isolation and observed resolution.

Checker and six-actor perf-checker conformance require at least 57 accepted frame records per second at ladder level 0, in addition to the existing host budgets. The other workload and hostile fixtures retain their independent expected outcomes.

## Exit codes

| Code | Meaning |
|---:|---|
| `0` | Conformance passed, including an expected hostile teardown. |
| `1` | Verification failed, the actual lifecycle/gate code differed, or §6.2 budgets/ladder expectations failed. |
| `2` | CLI usage error, unsupported platform, missing Swift/WebKit environment, process timeout, or invalid runner output. |

## What only Agendar's ship gate covers

The standalone kit exercises real production worker bytes and plugin/nested probes, but it does not claim the complete real-app ship gate. Keep `ship-gate.mjs` for:

- real Tauri IPC and guessed-key state-changing calls (row a), all main-frame/header-only/report-frame contexts, forged cross-frame `mount`, and the exact app CSP/header matrix (including h and l);
- loopback listeners on 18765 and port 80, external hit logs, and the full frame/gate/plugin/nested network matrix (especially y);
- raw/mismatched/revoked capability URL checks across mounts (m/n), bitmap-close counters and post-dead queued cleanup evidence (q/r/x), and proof that nested Workers/WASM memory are reclaimed (s);
- install-record re-verification/notices and invalid-change behavior (t), hang-sentinel persistence and clean quit (ab), visible sprite fallback, and platform-specific watchdog recovery;
- standalone-pack precedence/skip notes, two-theme independent mounts, install records and Settings behavior (the app-only parts of ac), plus every OS-specific ship-gate row that needs the actual application window.

The kit supplements those rows; it does not replace the product ship gate.

## Existing in-process mock kit

The A3 TypeScript mock kit remains available to Agendar contributors: `mockGate.ts`, `mockHost.ts`, and `ladderFixtures.ts` test host logic without a Worker, iframe, protocol handler, or network. The A5 `ship-gate.mjs` still launches the real debug app. These contributor tools are not needed to vendor or run the standalone checker.
