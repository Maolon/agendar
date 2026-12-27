// @ts-nocheck -- JS-compatible source is exercised as the exact worker bytes.
const BOOT_SOURCE = atob("Ly8gQHRzLW5vY2hlY2sgLS0gSlMtY29tcGF0aWJsZSBzb3VyY2UgaXMgZXhlcmNpc2VkIGFzIHRoZSBleGFjdCB3b3JrZXIgYnl0ZXMuCmxldCBib290ZWQgPSBmYWxzZTsKCnNlbGYuYWRkRXZlbnRMaXN0ZW5lcigibWVzc2FnZSIsIGZ1bmN0aW9uIGJvb3QoZXZlbnQpIHsKICBpZiAoYm9vdGVkKSByZXR1cm47CiAgYm9vdGVkID0gdHJ1ZTsKICBzZWxmLnJlbW92ZUV2ZW50TGlzdGVuZXIoIm1lc3NhZ2UiLCBib290KTsKICBjb25zdCBtZXNzYWdlID0gZXZlbnQuZGF0YTsKICBjb25zdCBoZWxsbyA9IG1lc3NhZ2UuaGVsbG87CiAgY29uc3QgZ3JhbnRzID0gbWVzc2FnZS5ncmFudHM7CiAgaWYgKCFncmFudHMuaW5jbHVkZXMoIndlYmdsMiIpKSB7CiAgICB0cnkgewogICAgICBPYmplY3QuZGVmaW5lUHJvcGVydHkoZ2xvYmFsVGhpcywgIk9mZnNjcmVlbkNhbnZhcyIsIHsgdmFsdWU6IHVuZGVmaW5lZCwgY29uZmlndXJhYmxlOiB0cnVlIH0pOwogICAgICBPYmplY3QuZGVmaW5lUHJvcGVydHkoZ2xvYmFsVGhpcywgIldvcmtlciIsIHsgdmFsdWU6IHVuZGVmaW5lZCwgY29uZmlndXJhYmxlOiB0cnVlIH0pOwogICAgfSBjYXRjaCB7CiAgICB9CiAgfSBlbHNlIHsKICAgIGluc3RhbGxXb3JrZXJMaW1pdCgpOwogIH0KCiAgbGV0IHJlY2VpdmVyID0gbnVsbDsKICBzZWxmLmFkZEV2ZW50TGlzdGVuZXIoIm1lc3NhZ2UiLCAobmV4dCkgPT4gewogICAgcmVjZWl2ZXI/LihuZXh0LmRhdGEpOwogIH0pOwogIGNvbnN0IGNvbnRleHQgPSB7CiAgICBoZWxsbywKICAgIGZpbGVzOiBoZWxsby5maWxlcywKICAgIHNlbmQodmFsdWUsIHRyYW5zZmVyID0gW10pIHsKICAgICAgc2VsZi5wb3N0TWVzc2FnZSh2YWx1ZSwgdHJhbnNmZXIpOwogICAgfSwKICAgIG9uTWVzc2FnZShoYW5kbGVyKSB7CiAgICAgIHJlY2VpdmVyID0gaGFuZGxlcjsKICAgIH0sCiAgfTsKCiAgdm9pZCAoYXN5bmMgKCkgPT4gewogICAgY29uc3QgbW9kdWxlID0gYXdhaXQgaW1wb3J0KG1lc3NhZ2UuZW50cnlVcmwpOwogICAgYXdhaXQgbW9kdWxlLmFjdGl2YXRlKGNvbnRleHQpOwogIH0pKCkuY2F0Y2goKCkgPT4gewogICAgY29udGV4dC5zZW5kKHsgdDogImVycm9yIiwgY29kZTogImluaXRfZmFpbGVkIiwgbWVzc2FnZTogIlBsdWdpbiBhY3RpdmF0aW9uIGZhaWxlZCIsIGZhdGFsOiB0cnVlIH0pOwogIH0pOwp9KTsKCmZ1bmN0aW9uIGluc3RhbGxXb3JrZXJMaW1pdCgpIHsKICB0cnkgewogICAgY29uc3QgTmF0aXZlV29ya2VyID0gZ2xvYmFsVGhpcy5Xb3JrZXI7CiAgICBpZiAodHlwZW9mIE5hdGl2ZVdvcmtlciAhPT0gImZ1bmN0aW9uIikgcmV0dXJuOwogICAgY29uc3QgY2hpbGRyZW4gPSBuZXcgU2V0KCk7CiAgICBmdW5jdGlvbiBCb3VuZGVkV29ya2VyKC4uLmFyZ3MpIHsKICAgICAgaWYgKGNoaWxkcmVuLnNpemUgPj0gMikgdGhyb3cgbmV3IEVycm9yKCJQbHVnaW4gbmVzdGVkIHdvcmtlciBsaW1pdCByZWFjaGVkIik7CiAgICAgIGNvbnN0IGNoaWxkID0gbmV3IE5hdGl2ZVdvcmtlciguLi5hcmdzKTsKICAgICAgY2hpbGRyZW4uYWRkKGNoaWxkKTsKICAgICAgdHJ5IHsKICAgICAgICBjb25zdCB0ZXJtaW5hdGUgPSBjaGlsZC50ZXJtaW5hdGU7CiAgICAgICAgT2JqZWN0LmRlZmluZVByb3BlcnR5KGNoaWxkLCAidGVybWluYXRlIiwgewogICAgICAgICAgY29uZmlndXJhYmxlOiB0cnVlLAogICAgICAgICAgdmFsdWU6ICgpID0+IHsKICAgICAgICAgICAgY2hpbGRyZW4uZGVsZXRlKGNoaWxkKTsKICAgICAgICAgICAgdGVybWluYXRlLmNhbGwoY2hpbGQpOwogICAgICAgICAgfSwKICAgICAgICB9KTsKICAgICAgfSBjYXRjaCB7CiAgICAgIH0KICAgICAgcmV0dXJuIGNoaWxkOwogICAgfQogICAgT2JqZWN0LnNldFByb3RvdHlwZU9mKEJvdW5kZWRXb3JrZXIsIG51bGwpOwogICAgY29uc3QgcHJvdG90eXBlID0gT2JqZWN0LmNyZWF0ZShOYXRpdmVXb3JrZXIucHJvdG90eXBlKTsKICAgIE9iamVjdC5kZWZpbmVQcm9wZXJ0eShwcm90b3R5cGUsICJjb25zdHJ1Y3RvciIsIHsgdmFsdWU6IEJvdW5kZWRXb3JrZXIsIGNvbmZpZ3VyYWJsZTogdHJ1ZSwgd3JpdGFibGU6IHRydWUgfSk7CiAgICBPYmplY3QuZGVmaW5lUHJvcGVydHkoQm91bmRlZFdvcmtlciwgInByb3RvdHlwZSIsIHsgdmFsdWU6IHByb3RvdHlwZSB9KTsKICAgIE9iamVjdC5kZWZpbmVQcm9wZXJ0eShnbG9iYWxUaGlzLCAiV29ya2VyIiwgeyB2YWx1ZTogQm91bmRlZFdvcmtlciwgY29uZmlndXJhYmxlOiB0cnVlLCB3cml0YWJsZTogdHJ1ZSB9KTsKICB9IGNhdGNoIHsKICB9Cn0K");
const text = new TextEncoder();
let hostPort = null;
let plugin = null;
let mountNonce = "";
let mountPrefix = "";
let hello = null;
let state = "booting";
let dead = false;
let outstanding = null;
let degradeScale = 1;
const controlTimes = [];
let nonfatalErrors = 0;
let settledSeq = 0;
let droppedCredit = null;
let readyDeadline = null;
let frameDeadline = null;
const initSent = new Map();
const inited = new Map();
const declaredSockets = new Map();
const declaredEvents = new Map();

function object(value) {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function exact(value, keys) {
  if (!object(value)) return false;
  const actual = Object.keys(value).sort();
  const expected = [...keys].sort();
  return actual.length === expected.length && actual.every((key, index) => key === expected[index]);
}

function finite(value) {
  return typeof value === "number" && Number.isFinite(value);
}

function integer(value, min = 0, max = Number.MAX_SAFE_INTEGER) {
  return Number.isSafeInteger(value) && value >= min && value <= max;
}

function bytes(value) {
  return text.encode(value).length;
}

function overBytes(value, cap) {
  return value.length > cap || bytes(value) > cap;
}

function closeBitmaps(value) {
  const seen = new Set();
  const pending = [value];
  while (pending.length) {
    const current = pending.pop();
    if (typeof current !== "object" || current === null || seen.has(current) || ArrayBuffer.isView(current)) continue;
    seen.add(current);
    if (typeof current.close === "function" && finite(current.width) && finite(current.height)) {
      try { current.close(); } catch { }
    }
    const tag = Object.prototype.toString.call(current);
    if (tag === "[object Map]") {
      for (const entry of current.keys()) pending.push(entry);
      for (const entry of current.values()) pending.push(entry);
    } else if (tag === "[object Set]") {
      for (const entry of current.values()) pending.push(entry);
    } else if (Array.isArray(current)) {
      for (const item of current) pending.push(item);
    } else {
      for (const key of Object.keys(current)) pending.push(current[key]);
    }
  }
}

function post(record, transfer = []) {
  hostPort.postMessage(record, transfer);
}

function clearDeadlines() {
  if (readyDeadline !== null) clearTimeout(readyDeadline);
  if (frameDeadline !== null) clearTimeout(frameDeadline);
  readyDeadline = null;
  frameDeadline = null;
}

function armReadyDeadline() {
  if (readyDeadline !== null) clearTimeout(readyDeadline);
  readyDeadline = setTimeout(() => {
    readyDeadline = null;
    if (!dead && (state === "booting" || state === "ready")) violation(9, null);
  }, 3000);
}

function armFrameDeadline() {
  if (frameDeadline !== null) clearTimeout(frameDeadline);
  frameDeadline = null;
  if (!dead && state === "running" && outstanding) {
    frameDeadline = setTimeout(() => {
      frameDeadline = null;
      if (!dead && state === "running" && outstanding) violation(9, null);
    }, 3000);
  }
}

function stop(sendDead = true) {
  dead = true;
  state = "dead";
  outstanding = null;
  clearDeadlines();
  if (plugin) plugin.terminate();
  if (sendDead) post({ t: "dead" });
}

function violation(code, message) {
  if (dead) {
    try { closeBitmaps(message); } catch { }
    return;
  }
  dead = true;
  state = "dead";
  outstanding = null;
  clearDeadlines();
  if (plugin) plugin.terminate();
  try {
    post({ t: "violation", code });
    post({ t: "dead" });
  } finally {
    try { closeBitmaps(message); } catch { }
  }
}

function stringViolation(message) {
  if (message.t === "ready") {
    if (typeof message.nonce !== "string" || bytes(message.nonce) !== 32 || !/^[0-9a-f]{32}$/.test(message.nonce)) return 2;
    if (!object(message.plugin) || typeof message.plugin.id !== "string" || typeof message.plugin.version !== "string") return 2;
    if (overBytes(message.plugin.id, 64) || overBytes(message.plugin.version, 64)) return 2;
    if (!object(message.slots)) return 1;
    const keys = Object.keys(message.slots);
    if (keys.length > 4) return 2;
    for (const key of keys) if (overBytes(key, 32) || !hello || !Object.hasOwn(hello.slots, key)) return 2;
  } else if (message.t === "inited") {
    if (typeof message.slot !== "string" || overBytes(message.slot, 32) || !hello || !Object.hasOwn(hello.slots, message.slot)) return 2;
  } else if (message.t === "error") {
    if (typeof message.code !== "string" || overBytes(message.code, 32) || !/^[a-z0-9_.-]+$/.test(message.code)) return 2;
    if (typeof message.message !== "string" || overBytes(message.message, 280)) return 2;
  }
  return 0;
}

function rateViolation(message) {
  if (message.t === "frame") return false;
  const now = Date.now();
  while (controlTimes.length && now - controlTimes[0] >= 1000) controlTimes.shift();
  controlTimes.push(now);
  return controlTimes.length > 8;
}

function manifestMatches(message) {
  const expected = hello.manifest;
  const expectedKeys = Object.keys(expected.slots).sort();
  const actualKeys = Object.keys(message.slots).sort();
  return message.nonce === hello.nonce && message.api === expected.api &&
    message.plugin.id === expected.id && message.plugin.version === expected.version &&
    expectedKeys.length === actualKeys.length &&
    expectedKeys.every((key, index) => key === actualKeys[index] && message.slots[key] === expected.slots[key]);
}

function ready(message) {
  if (state !== "booting") return violation(3, message);
  if (!exact(message, ["t", "nonce", "api", "slots", "plugin"]) ||
      !exact(message.plugin, ["id", "version"]) || !integer(message.api) || !object(message.slots) ||
      !Object.values(message.slots).every((major) => integer(major))) return violation(1, message);
  if (!manifestMatches(message)) return violation(4, message);
  state = "ready";
  post({ t: "ready", api: message.api, slots: new Uint8Array(Object.keys(hello.manifest.slots).map((key) => hello.manifest.slots[key])) });
}

function bitset(indices, size) {
  const out = new Uint32Array(Math.ceil(size / 32));
  for (const index of indices) out[Math.floor(index / 32)] |= 1 << (index % 32);
  return out;
}

function indexList(value, size) {
  if (!Array.isArray(value) || value.length > 32) return null;
  const unique = new Set(value);
  if (unique.size !== value.length) return null;
  for (const index of value) if (!integer(index, 0, size - 1)) return null;
  return value;
}

function initialized(message) {
  if (state !== "ready" || !initSent.has(message.slot) || inited.has(message.slot)) return violation(3, message);
  if (!exact(message, ["t", "slot", "rigs", "sockets", "events"])) return violation(1, message);
  const sizes = initSent.get(message.slot);
  const rigs = indexList(message.rigs, sizes.rigs);
  const sockets = indexList(message.sockets, sizes.sockets);
  const events = indexList(message.events, sizes.events);
  if (!rigs || !sockets || !events) return violation(1, message);
  const slotIndex = Object.keys(hello.manifest.slots).indexOf(message.slot);
  if (slotIndex < 0) return violation(4, message);
  inited.set(message.slot, true);
  declaredSockets.set(message.slot, new Set(sockets));
  declaredEvents.set(message.slot, new Set(events));
  post({
    t: "inited", slot: slotIndex,
    rigs: bitset(rigs, sizes.rigs), sockets: bitset(sockets, sizes.sockets), events: bitset(events, sizes.events),
  });
  if (Object.keys(hello.manifest.slots).every((slot) => inited.has(slot))) {
    if (readyDeadline !== null) clearTimeout(readyDeadline);
    readyDeadline = null;
    state = "running";
  }
}

function pluginError(message) {
  if (!exact(message, ["t", "code", "message", "fatal"]) || typeof message.fatal !== "boolean") return violation(1, message);
  if (state === "booting" && !message.fatal) return violation(3, message);
  if (message.fatal) {
    const codes = { init_failed: 1, asset: 2, gpu: 3, context_lost: 4, wasm: 5 };
    post({ t: "error", code: codes[message.code] ?? 0, fatal: true });
    closeBitmaps(message);
    stop();
    return;
  }
  nonfatalErrors += 1;
  if (nonfatalErrors > 16) return violation(6, message);
  const codes = { init_failed: 1, asset: 2, gpu: 3, context_lost: 4, wasm: 5 };
  post({ t: "error", code: codes[message.code] ?? 0, fatal: false });
}

function validBitmap(bitmap) {
  return object(bitmap) && integer(bitmap.width, 1, 4096) && integer(bitmap.height, 1, 4096) &&
    bitmap.width * bitmap.height <= 16_000_000 && typeof bitmap.close === "function";
}

function socketRows(value, allowed) {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.length > 8) return null;
  const seen = new Set();
  for (const row of value) {
    if (!Array.isArray(row) || row.length !== 4 || !integer(row[0]) || !allowed.has(row[0]) ||
        !row.slice(1).every(finite) || seen.has(row[0])) return null;
    if (Math.abs(row[1]) > 4 * 205 || Math.abs(row[2]) > 4 * 205 || Math.abs(row[3]) > 2 * Math.PI) return null;
    seen.add(row[0]);
  }
  return value;
}

function eventRows(value, allowed) {
  if (value === undefined) return [];
  if (!Array.isArray(value) || value.length > 4) return null;
  for (const index of value) if (!integer(index) || !allowed.has(index)) return null;
  return value;
}

function frame(message) {
  if (state === "suspended") {
    if (outstanding && message.seq === outstanding.tick.seq && message.epoch === outstanding.tick.epoch) {
      closeBitmaps(message);
      settledSeq = Math.max(settledSeq, outstanding.tick.seq);
      droppedCredit = { seq: outstanding.tick.seq, epoch: outstanding.tick.epoch };
      outstanding = null;
      armFrameDeadline();
      return;
    }
    return violation(5, message);
  }
  if (state !== "running") return violation(3, message);
  if (!outstanding || message.seq !== outstanding.tick.seq || message.epoch !== outstanding.tick.epoch) return violation(5, message);
  if (!exact(message, ["t", "seq", "epoch", "bitmaps", "slots", "stats"]) &&
      !exact(message, ["t", "seq", "epoch", "bitmaps", "slots"])) return violation(1, message);
  if (!integer(message.seq) || !integer(message.epoch) || !Array.isArray(message.bitmaps) || message.bitmaps.length > 4 ||
      !message.bitmaps.every(validBitmap)) return violation(7, message);
  const stageArea = outstanding.stageArea;
  const area = message.bitmaps.reduce((sum, bitmap) => sum + bitmap.width * bitmap.height, 0);
  if (area > Math.min(24_000_000, 2 * stageArea)) return violation(7, message);
  if (!exact(message.slots, ["studio.actors"]) || !exact(message.slots["studio.actors"], ["actors"]) ||
      !Array.isArray(message.slots["studio.actors"].actors)) return violation(1, message);
  const input = outstanding.tick.slots["studio.actors"].actors;
  const output = message.slots["studio.actors"].actors;
  if (input.length > 64 || output.length !== input.length) return violation(1, message);
  const actors = new Float32Array(input.length * 8);
  const sockets = [];
  const events = [];
  const allowedSockets = declaredSockets.get("studio.actors") ?? new Set();
  const allowedEvents = declaredEvents.get("studio.actors") ?? new Set();
  for (let index = 0; index < output.length; index += 1) {
    const actor = output[index];
    if (!object(actor)) return violation(1, message);
    if (actor.declined === true) {
      if (!exact(actor, ["declined"])) return violation(1, message);
      actors[index * 8 + 7] = 1;
      continue;
    }
    if (!exact(actor, ["bitmap", "src", "anchor", "sockets", "events"]) &&
        !exact(actor, ["bitmap", "src", "anchor", "sockets"]) &&
        !exact(actor, ["bitmap", "src", "anchor", "events"]) &&
        !exact(actor, ["bitmap", "src", "anchor"])) return violation(1, message);
    if (!integer(actor.bitmap, 0, message.bitmaps.length - 1) || !Array.isArray(actor.src) || actor.src.length !== 4 ||
        !actor.src.every(finite) || !Array.isArray(actor.anchor) || actor.anchor.length !== 2 || !actor.anchor.every(finite)) {
      return violation(1, message);
    }
    const bitmap = message.bitmaps[actor.bitmap];
    const [sx, sy, sw, sh] = actor.src;
    const [ax, ay] = actor.anchor;
    if (sx < 0 || sy < 0 || sw <= 0 || sh <= 0 || sx + sw > bitmap.width || sy + sh > bitmap.height ||
        ax < 0 || ay < 0 || ax > sw || ay > sh) return violation(8, message);
    const actorSockets = socketRows(actor.sockets, allowedSockets);
    const actorEvents = eventRows(actor.events, allowedEvents);
    if (!actorSockets || !actorEvents) return violation(8, message);
    actors.set([actor.bitmap, sx, sy, sw, sh, ax, ay, 0], index * 8);
    for (const row of actorSockets) sockets.push([index, ...row]);
    for (const event of actorEvents) events.push([index, event]);
  }
  const stats = new Float32Array(4);
  if (message.stats !== undefined) {
    if (!exact(message.stats, ["cpuMs", "draws", "fallbacks"]) &&
        !exact(message.stats, ["cpuMs", "draws"]) && !exact(message.stats, ["cpuMs", "fallbacks"]) &&
        !exact(message.stats, ["draws", "fallbacks"]) && !exact(message.stats, ["cpuMs"]) &&
        !exact(message.stats, ["draws"]) && !exact(message.stats, ["fallbacks"]) && !exact(message.stats, [])) {
      return violation(1, message);
    }
    for (const [index, key] of ["cpuMs", "draws", "fallbacks"].entries()) {
      const value = message.stats[key] ?? 0;
      if (!finite(value) || !Number.isFinite(Math.fround(value))) return violation(1, message);
      stats[index] = value;
      if (Object.hasOwn(message.stats, key)) stats[3] |= 1 << index;
    }
  }
  const socketData = new Float32Array(sockets.flat());
  const eventData = new Uint16Array(events.flat());
  if (actors.byteLength + socketData.byteLength + eventData.byteLength + stats.byteLength > 16 * 1024) {
    return violation(1, message);
  }
  settledSeq = Math.max(settledSeq, message.seq);
  droppedCredit = null;
  outstanding = null;
  armFrameDeadline();
  const record = { t: "frame", seq: message.seq, epoch: message.epoch, bitmaps: message.bitmaps,
    actors, sockets: socketData, events: eventData, stats };
  post(record, [...message.bitmaps, actors.buffer, socketData.buffer, eventData.buffer, stats.buffer]);
}

function receivePlugin(event) {
  const message = event.data;
  if (dead) return closeBitmaps(message);
  try {
    if (!object(message) || typeof message.t !== "string") return violation(1, message);
    const stringCode = stringViolation(message);
    if (stringCode) return violation(stringCode, message);
    if (rateViolation(message)) return violation(6, message);
    if (message.t === "ready") return ready(message);
    if (message.t === "inited") return initialized(message);
    if (message.t === "frame") return frame(message);
    if (message.t === "error") return pluginError(message);
    return violation(1, message);
  } catch {
    return violation(1, message);
  }
}

function receiveHost(event) {
  const message = event.data;
  if (dead) return closeBitmaps(message);
  if (!hello) {
    if (!object(message) || message.t !== "hello" || message.nonce !== mountNonce ||
        !object(message.manifest) || !object(message.files) || !Array.isArray(message.grants) ||
        typeof message.manifest.entry !== "string" || !Object.hasOwn(message.files, message.manifest.entry) ||
        Object.keys(message.files).length > 64) return violation(1, message);
    const entryUrl = message.files[message.manifest.entry];
    if (typeof entryUrl !== "string" || !entryUrl.startsWith(mountPrefix) ||
        !/^[0-9a-f]{32}$/.test(entryUrl.slice(mountPrefix.length))) return violation(1, message);
    hello = message;
    const bootUrl = URL.createObjectURL(new Blob([BOOT_SOURCE], { type: "text/javascript" }));
    plugin = new Worker(bootUrl, { type: "module" });
    plugin.onmessage = receivePlugin;
    plugin.onerror = () => violation(1, null);
    plugin.postMessage({ hello, entryUrl, grants: hello.grants });
    return;
  }
  if (!object(message) || typeof message.t !== "string") return;
  if (message.t === "init" && state === "ready" && typeof message.slot === "string" &&
      Object.hasOwn(hello.manifest.slots, message.slot) && !initSent.has(message.slot)) {
    initSent.set(message.slot, { rigs: message.rigKeys.length, sockets: message.socketNames.length, events: message.eventNames.length });
    plugin.postMessage(message);
  } else if (message.t === "tick" && state === "running" && object(message.slots) &&
      object(message.slots["studio.actors"]) && Array.isArray(message.slots["studio.actors"].actors) &&
      message.slots["studio.actors"].actors.length <= 64) {
    if (outstanding) {
      if (outstanding.tick.seq === message.seq && outstanding.tick.epoch === message.epoch) return;
      return violation(5, message);
    }
    const retryDropped = droppedCredit && droppedCredit.seq === message.seq && droppedCredit.epoch === message.epoch;
    if (integer(message.seq) && message.seq <= settledSeq && !retryDropped) return;
    droppedCredit = null;
    const viewportScale = message.viewport.dpr * message.viewport.stage.s * degradeScale;
    outstanding = { tick: message, stageArea: 1536 * 1024 * viewportScale ** 2 };
    armFrameDeadline();
    plugin.postMessage(message);
  } else if (message.t === "suspend" && state === "running") {
    state = "suspended";
    armFrameDeadline();
    plugin.postMessage(message);
  } else if (message.t === "resume" && state === "suspended") {
    state = "running";
    armFrameDeadline();
    plugin.postMessage(message);
  } else if (message.t === "degrade") {
    degradeScale = message.scale;
    plugin.postMessage(message);
  } else if (message.t === "dispose") {
    stop();
  }
}

self.onmessage = (event) => {
  const message = event.data;
  if (hostPort || !object(message) || message.t !== "mount" || typeof message.nonce !== "string" ||
      typeof message.mountUrl !== "string" || event.ports.length !== 1) return;
  mountNonce = message.nonce;
  mountPrefix = message.mountUrl;
  hostPort = event.ports[0];
  armReadyDeadline();
  hostPort.onmessage = receiveHost;
  post({ t: "gate-ready" });
};
