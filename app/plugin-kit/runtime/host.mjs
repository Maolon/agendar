(() => {
  "use strict";
  const config = window.pluginKitConfig;
  const REF_W = 1536;
  const REF_H = 1024;
  const LEVEL_PERIODS = [1000 / 60, 1000 / 30, 1000 / 15];
  const report = {
    schema: "agendar-plugin-conformance/1",
    fixture: config.fixture,
    engine: "WKWebView",
    lifecycle: [], violations: [], transitions: [], frames: [], rafSamples: [],
    measures: {}, actual: { outcome: "fail", code: null },
    environment: { actors: config.actors, stage: config.stage, dpr: config.dpr, cssW: config.cssW, cssH: config.cssH,
      viewport: `${config.cssW}x${config.cssH}`, spriteOnly: config.spriteOnly === true,
      crossOriginIsolated: self.crossOriginIsolated === true, clockResolutionMs: measureClockResolution() },
  };
  let port = null;
  let iframe = null;
  let helloSent = false;
  let running = false;
  let disposed = false;
  let finished = false;
  let suspended = false;
  let sequence = 0;
  let epoch = 1;
  let inFlight = null;
  let latest = null;
  let runningSince = 0;
  let ticksAfter = 0;
  let lastSentAt = null;
  let lastRafAt = null;
  let lastDisplayAdvanceAt = -Infinity;
  let rafHandle = 0;
  let rafFrames = 0;
  let baselineFrames = 0;
  let actualCode = null;
  let actualOutcome = "pass";
  let offReason = null;
  let budgetTimer = null;
  let durationTimer = null;
  let watchdogTimer = null;
  let tickTimer = null;
  let tickTimerTrace = null;
  let paintedSeq = null;
  let declaredRigs = new Set();
  let declaredSockets = new Set();
  let declaredEvents = new Set();
  const tickSent = new Map();
  const baselineGaps = [];
  const rafGaps = [];
  const recordCosts = [];
  const latencies = [];
  const viewport = {
    cssW: config.cssW, cssH: config.cssH, dpr: config.dpr,
    stage: { s: config.stage, ox: (config.cssW - REF_W * config.stage) / 2, oy: (config.cssH - REF_H * config.stage) / 2 },
    viewLeft: 0, viewRight: REF_W,
  };
  viewport.viewLeft = -viewport.stage.ox / viewport.stage.s;
  viewport.viewRight = (viewport.cssW - viewport.stage.ox) / viewport.stage.s;

  class Ladder {
    level = 0;
    scale = 1;
    samples = [];
    levelTwoOverSince = null;
    hostCostOverSince = null;
    pressureOverSince = null;
    parked = false;
    teardown = false;
    get periodMs() { return LEVEL_PERIODS[this.level]; }
    observeLatency(now, latency) {
      if (this.parked || this.teardown || !Number.isFinite(latency) || latency < 0) return null;
      this.samples.push({ at: now, value: latency });
      this.samples = this.samples.filter((sample) => now - sample.at <= 10_000);
      if (!this.samples.length || now - this.samples[0].at < 3000) return null;
      if (percentile(this.samples.map((sample) => sample.value), 0.95) > this.periodMs) {
        if (this.level < 2) return this.changeLevel(this.level + 1);
        if (this.levelTwoOverSince === null) this.levelTwoOverSince = now - 3000;
        if (now - this.levelTwoOverSince >= 10_000) return this.park();
        return null;
      }
      this.levelTwoOverSince = null;
      if (this.level === 0 || now - this.samples[0].at < 10_000) return null;
      if (percentile(this.samples.map((sample) => sample.value), 0.95) < LEVEL_PERIODS[this.level - 1] * 0.7) {
        return this.changeLevel(this.level - 1);
      }
      return null;
    }
    observeHostCost(now, cost) {
      if (this.teardown || this.parked) return null;
      if (Number.isFinite(cost) && cost > 2) {
        this.hostCostOverSince ??= now;
        if (now - this.hostCostOverSince >= 5000) {
          this.teardown = true;
          return this.transition(false, false, true);
        }
      } else this.hostCostOverSince = null;
      return null;
    }
    observeHostPressure(now, pressure, baseline) {
      if (this.teardown || this.parked || !Number.isFinite(pressure) || !Number.isFinite(baseline)) return null;
      if (pressure <= baseline + 4) {
        this.pressureOverSince = null;
        return null;
      }
      this.pressureOverSince ??= now;
      if (this.scale > 0.5) {
        this.scale = this.scale === 1 ? 0.75 : 0.5;
        this.pressureOverSince = null;
        this.levelTwoOverSince = null;
        return this.transition(true, false, false);
      }
      if (now - this.pressureOverSince >= 5000) return this.park();
      return null;
    }
    changeLevel(level) {
      this.level = level;
      this.samples = [];
      this.levelTwoOverSince = null;
      return this.transition(false, false, false);
    }
    park() {
      this.parked = true;
      this.samples = [];
      return this.transition(false, true, false);
    }
    transition(epochChanged, parked, teardown) {
      return { level: this.level, scale: this.scale, epochChanged, parked: parked || this.parked, teardown: teardown || this.teardown, reprobe: false };
    }
  }
  const ladder = new Ladder();

  function percentile(values, quantile) {
    if (!values.length) return 0;
    const sorted = [...values].sort((a, b) => a - b);
    return sorted[Math.max(0, Math.min(sorted.length - 1, Math.ceil(sorted.length * quantile) - 1))];
  }
  function distribution(values) {
    return { samples: values.length, p50: percentile(values, 0.5), p95: percentile(values, 0.95), p99: percentile(values, 0.99), longest: values.length ? Math.max(...values) : 0 };
  }
  function absoluteNow() { return performance.timeOrigin + performance.now(); }
  function measureClockResolution() {
    let previous = performance.now();
    let resolution = Infinity;
    for (let sample = 0; sample < 1000; sample += 1) {
      const current = performance.now();
      const delta = current - previous;
      if (delta > 0) resolution = Math.min(resolution, delta);
      previous = current;
    }
    return Number.isFinite(resolution) ? resolution : 0;
  }
  function closeFrame(frame) {
    for (const bitmap of frame?.bitmaps ?? []) {
      try { bitmap.close(); } catch { }
    }
  }
  function status(status, extra = {}) {
    report.lifecycle.push({ t: status, at: absoluteNow(), ...extra });
  }
  function post(message) { port?.postMessage(message); }
  function debug(message) {
    if (config.debug) window.webkit.messageHandlers.conformance.postMessage({ debug: String(message) });
  }

  function mount() {
    debug("mount");
    if (finished) return;
    report.measures.spriteBaseline = { ...distribution(baselineGaps), framesPerSecond: baselineFrames };
    iframe = document.createElement("iframe");
    iframe.setAttribute("sandbox", "allow-scripts");
    iframe.referrerPolicy = "no-referrer";
    iframe.src = config.mount.mountUrl;
    iframe.style.cssText = "position:absolute;width:0;height:0;border:0;visibility:hidden;pointer-events:none";
    iframe.addEventListener("load", () => {
      if (disposed || port) return;
      const channel = new MessageChannel();
      port = channel.port1;
      debug("iframe-load");
      port.onmessage = (event) => receiveMeasured(event.data);
      iframe.contentWindow.postMessage({ t: "mount", nonce: config.mount.nonce }, "*", [channel.port2]);
    }, { once: true });
    iframe.addEventListener("error", () => turnOff(null, "iframe-error"), { once: true });
    document.body.appendChild(iframe);
  }

  function receiveMeasured(message) {
    const started = performance.now();
    const receivedAt = absoluteNow();
    const kind = message?.t ?? "invalid";
    const row = kind === "frame" ? addFrameRow(message, receivedAt) : null;
    try { receive(message, started, receivedAt); }
    finally {
      if (kind === "frame") {
        const handlerMs = performance.now() - started;
        recordCosts.push(handlerMs);
        row.handlerMs = handlerMs;
      }
    }
  }

  function addFrameRow(frame, receivedAt) {
    const sent = tickSent.get(frame?.seq);
    const stats = frame?.stats;
    const present = stats instanceof Float32Array && stats.length === 4 ? stats[3] : 0;
    const row = {
      seq: typeof frame?.seq === "number" ? frame.seq : null,
      tickSentTs: sent?.absolute ?? null,
      frameReceivedTs: receivedAt,
      cpuMs: present & 1 ? stats[0] : null,
      draws: present & 2 ? stats[1] : null,
      fallbacks: present & 4 ? stats[2] : null,
      paintedTs: null,
      handlerMs: null,
      tickSource: sent?.source ?? null,
      timerScheduledTs: sent?.trace?.scheduledTs ?? null,
      timerDueTs: sent?.trace?.dueTs ?? null,
      timerFiredTs: sent?.trace?.firedTs ?? null,
    };
    report.frames.push(row);
    return row;
  }

  function receive(message, started, receivedAt) {
    if (disposed) { closeFrame(message); return; }
    if (!message || typeof message !== "object" || typeof message.t !== "string") {
      turnOff(1, "invalid-record");
      return;
    }
    if (message.t !== "frame") {
      debug(message.t);
      status(message.t, message.t === "violation" ? { code: message.code } : {});
    }
    switch (message.t) {
      case "gate-ready": {
        if (helloSent) { turnOff(3, "duplicate-gate-ready"); return; }
        helloSent = true;
        post({
          t: "hello", nonce: config.mount.nonce, api: [1], slots: { "studio.actors": [1] },
          host: { version: config.hostVersion, platform: "macos" }, manifest: config.manifest,
          grants: config.grants, files: config.mount.files,
        });
        return;
      }
      case "ready":
        post({ t: "init", slot: "studio.actors", major: 1, viewport, budget: { periodMs: ladder.periodMs },
          rigKeys: config.vocab.rigKeys, socketNames: config.vocab.sockets, eventNames: config.vocab.events, propNames: [] });
        return;
      case "inited":
        declaredRigs = bitset(message.rigs);
        declaredSockets = bitset(message.sockets);
        declaredEvents = bitset(message.events);
        running = true;
        runningSince = started;
        ticksAfter = started + config.startDelayMs;
        rafGaps.length = 0;
        rafFrames = 0;
        lastRafAt = null;
        budgetTimer = setInterval(checkHostBudgets, 1000);
        durationTimer = setTimeout(() => finish(), config.durationMs);
        scheduleTick();
        return;
      case "frame":
        receiveFrame(message, started);
        return;
      case "violation":
        actualCode = message.code;
        report.violations.push({ code: message.code, at: receivedAt });
        return;
      case "error":
        if (message.fatal) offReason = `fatal-${message.code}`;
        return;
      case "dead":
        running = false;
        turnOff(actualCode, offReason ?? "dead");
        return;
      default:
        turnOff(1, "unknown-record");
    }
  }

  function receiveFrame(frame, now) {
    const flight = inFlight;
    if (!flight || flight.tick.seq !== frame.seq || flight.tick.epoch !== frame.epoch) {
      closeFrame(frame);
      turnOff(5, "host-credit");
      return;
    }
    const validation = validateFrame(frame, flight);
    if (validation !== null) {
      closeFrame(frame);
      turnOff(validation, "host-validation");
      return;
    }
    inFlight = null;
    closeFrame(latest);
    latest = frame;
    const latency = Math.max(0, now - flight.sentAt);
    latencies.push(latency);
    const transition = ladder.observeLatency(now, latency);
    if (transition) applyTransition(transition, "plugin-latency");
    scheduleTick();
  }

  function validateFrame(frame, flight) {
    const exact = Object.keys(frame).sort().join(",") === "actors,bitmaps,epoch,events,seq,sockets,stats,t";
    if (!exact || !Number.isSafeInteger(frame.seq) || !Number.isSafeInteger(frame.epoch) || !Array.isArray(frame.bitmaps) || frame.bitmaps.length > 4) return 1;
    if (!(frame.actors instanceof Float32Array) || !(frame.sockets instanceof Float32Array) || !(frame.events instanceof Uint16Array) || !(frame.stats instanceof Float32Array)) return 1;
    const count = flight.actors.length;
    if (frame.actors.length !== count * 8 || frame.sockets.length % 5 || frame.events.length % 2 || frame.stats.length !== 4) return 1;
    if (![frame.actors, frame.sockets, frame.events, frame.stats].every((array) => array.every(Number.isFinite))) return 1;
    if (frame.actors.byteLength + frame.sockets.byteLength + frame.events.byteLength + frame.stats.byteLength > 16 * 1024) return 1;
    let area = 0;
    for (const bitmap of frame.bitmaps) {
      if (!Number.isSafeInteger(bitmap.width) || !Number.isSafeInteger(bitmap.height) || bitmap.width < 1 || bitmap.height < 1 || bitmap.width > 4096 || bitmap.height > 4096 || bitmap.width * bitmap.height > 16_000_000) return 7;
      area += bitmap.width * bitmap.height;
    }
    if (area > Math.min(24_000_000, 2 * flight.stageArea)) return 7;
    for (let row = 0; row < count; row += 1) {
      const offset = row * 8;
      const [bitmap, sx, sy, sw, sh, ax, ay, flags] = frame.actors.slice(offset, offset + 8);
      if (flags !== 0 && flags !== 1) return 1;
      if (flags === 1) {
        if ([bitmap, sx, sy, sw, sh, ax, ay].some((value) => value !== 0)) return 1;
        continue;
      }
      const source = frame.bitmaps[bitmap];
      if (!source || !Number.isSafeInteger(bitmap) || sx < 0 || sy < 0 || sw <= 0 || sh <= 0 || sx + sw > source.width || sy + sh > source.height) return 8;
      if (ax < 0 || ay < 0 || ax > sw || ay > sh) return 8;
    }
    const seen = new Set();
    const socketCounts = new Map();
    for (let offset = 0; offset < frame.sockets.length; offset += 5) {
      const [actor, socket, x, y, rot] = frame.sockets.slice(offset, offset + 5);
      if (!Number.isSafeInteger(actor) || actor < 0 || actor >= count || !Number.isSafeInteger(socket) || !declaredSockets.has(socket)) return 1;
      if (Math.abs(x) > 820 || Math.abs(y) > 820 || Math.abs(rot) > 2 * Math.PI) return 8;
      const key = `${actor}:${socket}`;
      if (seen.has(key)) return 1;
      seen.add(key);
      const sockets = (socketCounts.get(actor) ?? 0) + 1;
      if (sockets > 8) return 1;
      socketCounts.set(actor, sockets);
    }
    const eventCounts = new Map();
    for (let offset = 0; offset < frame.events.length; offset += 2) {
      const actor = frame.events[offset];
      const event = frame.events[offset + 1];
      if (!Number.isSafeInteger(actor) || actor < 0 || actor >= count || !Number.isSafeInteger(event) || !declaredEvents.has(event)) return 1;
      const events = (eventCounts.get(actor) ?? 0) + 1;
      if (events > 4) return 1;
      eventCounts.set(actor, events);
    }
    return null;
  }

  function scheduleTick() {
    if (tickTimer !== null || !running || disposed || suspended || inFlight || ladder.parked) return;
    const now = performance.now();
    if (now - lastDisplayAdvanceAt > 50) {
      if (tickTimer !== null) clearTimeout(tickTimer);
      tickTimer = null;
      return;
    }
    const earliest = Math.max(ticksAfter, lastSentAt === null ? now : lastSentAt + ladder.periodMs);
    const delay = Math.max(0, earliest - now);
    if (delay === 0) {
      tick(now, "settled");
      return;
    }
    tickTimerTrace = { scheduledTs: absoluteNow(), dueTs: performance.timeOrigin + earliest, firedTs: null };
    tickTimer = setTimeout(() => {
      tickTimer = null;
      if (tickTimerTrace) tickTimerTrace.firedTs = absoluteNow();
      if (performance.now() - lastDisplayAdvanceAt > 50) return;
      tick(performance.now(), "timer");
      scheduleTick();
    }, Math.max(1, delay - 4));
  }

  function tick(now, source = "raf") {
    if (!running || disposed || suspended || inFlight || ladder.parked || now < ticksAfter) return;
    if (lastSentAt !== null && now - lastSentAt < ladder.periodMs) return;
    if (tickTimer !== null) clearTimeout(tickTimer);
    tickTimer = null;
    const scale = config.dpr * config.stage * ladder.scale;
    const actors = buildActors(scale);
    const tick = {
      t: "tick", seq: ++sequence, epoch, timeMs: now, dtMs: lastSentAt === null ? 0 : Math.max(0, now - lastSentAt),
      viewport, lighting: "day", still: false, slots: { "studio.actors": { actors } },
    };
    lastSentAt = now;
    inFlight = { tick, actors, sentAt: now, stageArea: REF_W * REF_H * scale * scale };
    tickSent.set(tick.seq, { absolute: absoluteNow(), relative: now, source, trace: tickTimerTrace });
    tickTimerTrace = null;
    post(tick);
  }

  function buildActors(scale) {
    return Array.from({ length: config.actors }, (_, index) => ({
      id: `a${index}`, rig: index % config.vocab.rigKeys.length,
      posture: "stand", facing: index % 2 ? "left" : "right", clip: "idle", clipMs: Math.round(performance.now()),
      talking: false, still: false,
      feet: { x: 180 + (index % 8) * 150, y: 500 + Math.floor(index / 8) * 90 },
      figureH: 205 * 186 / 208, sortKey: index, scale,
      motion: { vx: 0, vy: 0, ax: 0, ay: 0, walked: 0 }, look: { mode: "idle" }, props: [], seed: index + 1,
    }));
  }

  function applyTransition(transition, reason) {
    report.transitions.push({ ...transition, reason, at: absoluteNow() });
    post({ t: "degrade", level: transition.level, scale: transition.scale });
    if (transition.epochChanged) {
      epoch += 1;
      closeFrame(latest);
      latest = null;
    }
    if (transition.parked) {
      closeFrame(latest);
      latest = null;
    }
    if (transition.teardown) turnOff(actualCode, reason);
  }

  function checkHostBudgets() {
    if (!running || disposed) return;
    const now = performance.now();
    const cost = ladder.observeHostCost(now, percentile(recordCosts, 0.95));
    const pressure = ladder.observeHostPressure(now, percentile(rafGaps, 0.95), percentile(baselineGaps, 0.95));
    if (cost) applyTransition(cost, "host-cost");
    if (pressure) applyTransition(pressure, "host-pressure");
  }

  function turnOff(code, reason) {
    if (finished) return;
    actualOutcome = "off";
    actualCode = code;
    offReason = reason;
    running = false;
    setTimeout(finish, 50);
  }

  function finish(environmentError) {
    if (finished) return;
    finished = true;
    running = false;
    if (durationTimer) clearTimeout(durationTimer);
    if (watchdogTimer) clearTimeout(watchdogTimer);
    if (budgetTimer) clearInterval(budgetTimer);
    if (tickTimer) clearTimeout(tickTimer);
    tickTimer = null;
    cancelAnimationFrame(rafHandle);
    try { post({ t: "dispose" }); } catch { }
    try { port?.close(); } catch { }
    closeFrame(latest);
    latest = null;
    iframe?.remove();
    const elapsed = runningSince ? Math.max(1, performance.now() - runningSince) : 0;
    const baselineP95 = percentile(baselineGaps, 0.95);
    const rafP95 = percentile(rafGaps, 0.95);
    const recordP95 = percentile(recordCosts, 0.95);
    const recordsPerSecond = elapsed ? report.frames.length * 1000 / elapsed : 0;
    const rafFramesPerSecond = elapsed ? (config.spriteOnly ? baselineFrames : rafFrames) * 1000 / elapsed : 0;
    report.measures = {
      ...report.measures,
      recordHandlerMs: distribution(recordCosts),
      tickToFrameMs: distribution(latencies),
      hostRafGap: { ...distribution(rafGaps), skippedFrames: rafGaps.filter((gap) => gap > 25).length },
      framesPerSecond: recordsPerSecond,
      rafFramesPerSecond,
      acceptedFrames: latencies.length,
      elapsedMs: elapsed,
      ladder: { level: ladder.level, scale: ladder.scale, parked: ladder.parked, teardown: ladder.teardown },
      budgets: {
        recordP95LE2: recordCosts.length > 0 && recordP95 <= 2,
        rafP95LEBaselinePlus4: rafGaps.length >= 30 && baselineGaps.length >= 30 && rafP95 <= baselineP95 + 4,
      },
      unthrottled60Hz: rafFramesPerSecond >= 50 && recordsPerSecond >= 30,
      level0Rate57: !config.spriteOnly && ladder.level === 0 && recordsPerSecond >= 57,
      timerWakeLeadMs: 4,
    };
    report.measures.budgets.pass = report.measures.budgets.recordP95LE2 && report.measures.budgets.rafP95LEBaselinePlus4;
    report.actual = { outcome: environmentError ? "error" : actualOutcome, code: actualCode, reason: environmentError ?? offReason };
    report.lifecycle.push({ t: "host-finish", at: absoluteNow() });
    window.webkit.messageHandlers.conformance.postMessage({ report });
  }

  function bitset(words) {
    const result = new Set();
    if (!(words instanceof Uint32Array)) return result;
    for (let word = 0; word < words.length; word += 1) {
      for (let bit = 0; bit < 32; bit += 1) if ((words[word] & (1 << bit)) !== 0) result.add(word * 32 + bit);
    }
    return result;
  }

  const stage = new OffscreenCanvas(config.cssW, config.cssH).getContext("2d");
  const sprites = buildActors(config.stage);
  function paint() {
    stage.clearRect(0, 0, config.cssW, config.cssH);
    sprites.forEach(({ feet, figureH }, index) => {
      const x = viewport.stage.ox + feet.x * config.stage;
      const y = viewport.stage.oy + feet.y * config.stage;
      const height = figureH * config.stage;
      const offset = index * 8;
      if (!latest || latest.actors[offset + 7] === 1) {
        stage.fillRect(x - height / 4, y - height, height / 2, height);
        return;
      }
      const [id, sx, sy, sw, sh, ax, ay] = latest.actors.subarray(offset, offset + 7);
      const scale = height / sh;
      stage.drawImage(latest.bitmaps[id], sx, sy, sw, sh, x - ax * scale, y - ay * scale, sw * scale, height);
    });
  }

  function frame(now) {
    if (finished) return;
    lastDisplayAdvanceAt = performance.now();
    if (!running) baselineFrames += 1;
    if (lastRafAt !== null) {
      const gap = now - lastRafAt;
      if (running) rafGaps.push(gap);
      else if (!helloSent) baselineGaps.push(gap);
    }
    if (lastRafAt !== null) {
      report.rafSamples.push({ ts: performance.timeOrigin + now, gapMs: now - lastRafAt, phase: running ? "running" : "baseline" });
    }
    lastRafAt = now;
    if (running) rafFrames += 1;
    tick(performance.now(), "raf");
    scheduleTick();
    if (!latest || latest.seq !== paintedSeq) paint();
    if (latest && latest.seq !== paintedSeq) {
      paintedSeq = latest.seq;
      const row = report.frames.findLast((entry) => entry.seq === paintedSeq);
      if (row) row.paintedTs = absoluteNow();
    }
    rafHandle = requestAnimationFrame(frame);
  }

  window.pluginKitFinish = finish;
  debug(`host-start raf=${typeof requestAnimationFrame} visibility=${document.visibilityState} hidden=${document.hidden} size=${window.innerWidth}x${window.innerHeight}`);
  window.addEventListener("error", (event) => debug(`error:${event.message}`));
  watchdogTimer = setTimeout(() => finish("Host lifecycle deadline exceeded."), config.durationMs + 10_000);
  if (config.spriteOnly) {
    runningSince = performance.now();
    durationTimer = setTimeout(() => finish(), config.durationMs);
  } else setTimeout(mount, 1000);
  rafHandle = requestAnimationFrame(frame);
})();
