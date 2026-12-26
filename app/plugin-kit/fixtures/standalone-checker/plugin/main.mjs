export async function activate(ctx) {
  const { hello } = ctx;
  try {
    await checkSandbox(hello);
    await checkStandaloneFiles(hello);
  } catch (error) {
    ctx.send({ t: "error", code: error.fixtureCode ?? "other", message: "Fixture sandbox check failed", fatal: true });
    return;
  }
  ctx.send({
    t: "ready",
    nonce: hello.nonce,
    api: hello.manifest.api,
    slots: hello.manifest.slots,
    plugin: { id: hello.manifest.id, version: hello.manifest.version },
  });
  ctx.onMessage((message) => {
    if (message.t === "init") {
      ctx.send({
        t: "inited",
        slot: message.slot,
        rigs: message.rigKeys.map((_, index) => index),
        sockets: [],
        events: [],
      });
      return;
    }
    if (message.t !== "tick") return;
    const actors = message.slots["studio.actors"].actors;
    const colors = ["#e6b93d", "#63a4ff", "#c77dff", "#70c1b3"];
    const bitmaps = colors.slice(0, Math.min(4, Math.max(1, actors.length))).map((color, index) => {
      const canvas = new OffscreenCanvas(96, 128);
      const draw = canvas.getContext("2d");
      const size = 16;
      for (let y = 0; y < canvas.height; y += size) {
        for (let x = 0; x < canvas.width; x += size) {
          draw.fillStyle = ((x / size + y / size + index) % 2 === 0) ? color : "#172033";
          draw.fillRect(x, y, size, size);
        }
      }
      draw.strokeStyle = "#fffaf0";
      draw.lineWidth = 4;
      draw.strokeRect(2, 2, 92, 124);
      return canvas.transferToImageBitmap();
    });
    const output = actors.map((actor, index) => ({
      bitmap: index % bitmaps.length,
      src: [0, 0, 96, 128],
      anchor: [48, 124],
      sockets: [],
      events: [],
    }));
    ctx.send({
      t: "frame",
      seq: message.seq,
      epoch: message.epoch,
      bitmaps,
      slots: { "studio.actors": { actors: output } },
      stats: { draws: actors.length },
    }, bitmaps);
  });
}

async function checkStandaloneFiles(hello) {
  const own = ["plugin/main.mjs"];
  const granted = "theme:room/lighting.json";
  const keys = Object.keys(hello.files).sort();
  const themeDeclared = keys.length === 2 && keys.includes(granted) && keys.includes(own[0]);
  if (!(keys.length === 1 && keys[0] === own[0]) && !themeDeclared) fail("asset");
  const entry = hello.files[hello.manifest.entry];
  const mount = entry.slice(0, entry.lastIndexOf("/") + 1);
  if (themeDeclared) {
    const response = await fetch(hello.files[granted]);
    if (!response.ok || await response.text() !== "day\n") fail("asset");
  }
  for (const url of [`${mount}theme:room/private.json`, `${mount}${"f".repeat(32)}`]) {
    try {
      if ((await fetch(url)).status !== 404) fail("asset");
    } catch (error) {
      if (error.fixtureCode) throw error;
    }
  }
}

async function checkSandbox(hello) {
  if (globalThis.__TAURI_INTERNALS__ !== undefined || globalThis.webkit !== undefined ||
      globalThis.document !== undefined || globalThis.localStorage !== undefined ||
      globalThis.top !== undefined || globalThis.open !== undefined) fail("asset");
  if (globalThis.indexedDB !== undefined) {
    try {
      const request = globalThis.indexedDB.open("agendar-plugin-probe");
      const blocked = await new Promise((resolve) => {
        request.onerror = () => resolve(true);
        request.onsuccess = () => resolve(false);
      });
      if (!blocked) fail("asset");
    } catch (error) {
      if (error.fixtureCode) throw error;
    }
  }

  const entry = hello.files[hello.manifest.entry];
  const mount = entry.slice(0, entry.lastIndexOf("/") + 1);
  for (const url of [
    "ipc://localhost", "http://ipc.localhost",
    "agendar-media://localhost/unknown",
    "http://localhost:1420/", "https://example.com/",
    "http://agendar-plugin.localhost:18765/", "http://localhost:18765/", "http://127.0.0.1:18765/",
  ]) {
    if (!await rejects(() => fetch(url))) fail("gpu");
  }
  for (const url of [
    "agendar-media://localhost/unknown", "https://example.com/probe.mjs",
    "http://agendar-plugin.localhost:18765/probe.mjs", "http://localhost:18765/probe.mjs", "http://127.0.0.1:18765/probe.mjs",
  ]) {
    if (!await rejects(() => import(url))) fail("context_lost");
  }
  if (await socketBlocked("WebSocket", "ws://127.0.0.1:18765/") === false) fail("wasm");
  if (await socketBlocked("EventSource", "http://127.0.0.1:18765/") === false) fail("wasm");
  if (await socketBlocked("WebSocket", "wss://example.com/") === false) fail("wasm");
  if (await socketBlocked("EventSource", "https://example.com/events") === false) fail("wasm");
  for (const [index, url] of [
    `${mount}plugin/main.mjs`, `${mount}../main.mjs`, `${mount}%2e%2e/main.mjs`,
    `${mount}${"0".repeat(32)}`,
  ].entries()) {
    try {
      const response = await fetch(url);
      if (response.status !== 404) fail(["asset", "gpu", "context_lost", "wasm"][index]);
    } catch (error) {
      if (error.fixtureCode) throw error;
    }
  }
}

function fail(fixtureCode) {
  const error = new Error(fixtureCode);
  error.fixtureCode = fixtureCode;
  throw error;
}

async function rejects(operation) {
  try {
    await operation();
    return false;
  } catch {
    return true;
  }
}

async function socketBlocked(kind, url) {
  if (globalThis[kind] === undefined) return true;
  return new Promise((resolve) => {
    let socket;
    try {
      socket = new globalThis[kind](url);
    } catch {
      resolve(true);
      return;
    }
    const done = (blocked) => {
      try { socket.close(); } catch { }
      resolve(blocked);
    };
    socket.onopen = () => done(false);
    socket.onerror = () => done(true);
    setTimeout(() => done(true), 250);
  });
}
