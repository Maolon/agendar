# Changelog

## 1.1.0 — plugin-kit-v1.1.0

- Tick pacing follows the ladder clock instead of the display frame: a credit is issued as soon as the previous frame is back and the period has passed, so level 0 reaches about 58 frames/s instead of about 40. Still one tick in flight; ack semantics unchanged.
- Timer pacing only bridges fresh display frames: if the host has not drawn for 50 ms, ticks stop until the next display frame.
- Added `--raf <file.csv>` (per-sample rAF timestamps and gaps), `--sprite-only` (sprite-loop baseline), and `--css-width` / `--css-height` (pin the host viewport).
- Per-frame rows gain `painted_ts` and `handler_ms`; reports state `crossOriginIsolated`, observed clock resolution and the viewport.
- First-party checker fixtures now also require at least 57 frame records/s at level 0.

## 1.0.0 — plugin-kit-v1.0.0

- Released the standalone `agendar-plugin/1` conformance kit for plugin authors to vendor.
- Added byte-checked `v1.d.ts`, `vocab-v1.json`, and generated production runner/gate/boot artifacts.
- Added confined manifest/file verification and owned in-memory snapshot mounts.
- Added the native headless-WKWebView runner, one-credit 60/30/15 Hz scheduling, host revalidation, §6.2 budgets, and the degrade ladder.
- Added verification/lifecycle/violation reports, host p50/p95/p99 measures, frame rates, expected fixture outcomes, and exit codes 0/1/2.
- Added CSV/JSON per-frame rows with host epoch timestamps and optional-stat presence preservation.
- Added the complete first-party fixture matrix, including GL atlas, files/WASM, multi-module, nested Workers, ladder/performance workloads, and hostile gate probes.
- Kept real-app-only IPC, ship-row, install-record, sentinel, cleanup, attachment, and loopback-listener evidence in `ship-gate.mjs`.
