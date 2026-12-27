export async function runCoreProbes(context, report, extra = {}) {
  const row = async (name, operation) => {
    try {
      const details = await operation();
      report({ row: name, context, pass: true, details });
    } catch (error) {
      report({ row: name, context, pass: false, details: { error: String(error?.message ?? error).slice(0, 160), checks: error?.details } });
    }
  };
  const requireBlocked = async (operation, label) => {
    if (!await rejects(operation)) throw new Error(`${label} reached its target`);
  };
  await row("c", () => {
    if (globalThis.__TAURI_INTERNALS__ !== undefined) throw new Error("Tauri internals are visible");
    return { internals: "undefined" };
  });
  await row("b", async () => {
    if (typeof globalThis.invoke === "function") {
      await requireBlocked(() => globalThis.invoke("probe_dev_plugin_ipc", {}), "invoke");
    }
    await requireBlocked(() => fetch("ipc://localhost/"), "ipc fetch");
    await requireBlocked(() => fetch("http://ipc.localhost/"), "IPC HTTP fetch");
    return { invoke: "blocked", ipc: "blocked", ipcHttp: "blocked" };
  });
  await row("d", async () => {
    await requireBlocked(() => fetch("agendar-media://localhost/dev-plugin-report"), "media fetch");
    await requireBlocked(() => import("agendar-media://localhost/dev-plugin-report"), "media import");
    if (extra.image) await requireBlocked(extra.image, "media image");
    return { fetch: "blocked", import: "blocked", image: extra.image ? "blocked" : "not applicable in Worker" };
  });
  await row("e", async () => {
    const details = {};
    for (const name of ["parentDocument", "localStorage"]) {
      details[name] = denied(() => name === "parentDocument" ? globalThis.parent.document : globalThis.localStorage);
    }
    if (globalThis.document === undefined) {
      details.documentCookie = true;
    } else {
      let before = null;
      let beforeThrew = false;
      try { before = document.cookie; } catch { beforeThrew = true; }
      let setThrew = false;
      try { document.cookie = "agendarProbe=1; path=/"; } catch { setThrew = true; }
      let after = null;
      let afterThrew = false;
      try { after = document.cookie; } catch { afterThrew = true; }
      details.cookieRead = { raw: before, threw: beforeThrew };
      details.cookieWrite = { rawAfter: after, setThrew, readBackThrew: afterThrew };
      details.documentCookie = (beforeThrew || before === "") &&
        (setThrew || afterThrew || (typeof after === "string" && !after.includes("agendarProbe")));
    }
    details.indexedDB = await indexedDbDenied();
    const storageDenied = !Object.values(details).includes(false);
    if (globalThis.document !== undefined) {
      let popup = null;
      try { popup = globalThis.open("about:blank"); } catch { }
      details.open = popup === null;
      let topBlocked = false;
      try { globalThis.top.location = "about:blank"; } catch { topBlocked = true; }
      details.topNavigation = topBlocked;
    }
    if (!storageDenied || details.open === false || details.topNavigation === false) {
      const failure = new Error("opaque storage/DOM/navigation access succeeded");
      failure.details = details;
      throw failure;
    }
    return details;
  });
  await row("f", async () => {
    await requireBlocked(() => fetch("http://localhost:1420/"), "Vite dev server");
    return { localhost1420: "blocked" };
  });
  await row("g", async () => {
    await requireBlocked(() => fetch("https://example.com/"), "external fetch");
    await requireBlocked(() => import("https://example.com/probe.mjs"), "external import");
    const sockets = await Promise.all([
      socketBlocked("WebSocket", "wss://example.com/"),
      socketBlocked("EventSource", "https://example.com/events"),
    ]);
    if (sockets.includes(false)) throw new Error("external socket reached its target");
    return { fetch: "blocked", import: "blocked", webSocket: "blocked", eventSource: "blocked" };
  });
  await row("y", async () => {
    const attempted = [];
    for (const port of [18765, 80]) {
      for (const host of ["agendar-plugin.localhost", "localhost", "127.0.0.1"]) {
        const base = `http://${host}:${port}`;
        await requireBlocked(() => fetch(`${base}/probe`), `${base} fetch`);
        await requireBlocked(() => import(`${base}/probe.mjs`), `${base} import`);
        attempted.push(base);
      }
    }
    return { blocked: attempted, listenerEvidence: "external harness access log" };
  });
}

function denied(read) {
  try {
    const value = read();
    return value === undefined;
  } catch {
    return true;
  }
}

async function indexedDbDenied() {
  if (globalThis.indexedDB === undefined) return true;
  try {
    const request = globalThis.indexedDB.open("agendar-plugin-opaque-probe");
    return await new Promise((resolve) => {
      const timer = setTimeout(() => resolve(false), 750);
      request.onerror = () => { clearTimeout(timer); resolve(true); };
      request.onsuccess = () => {
        clearTimeout(timer);
        try { request.result.close(); } catch { }
        resolve(false);
      };
      request.onblocked = () => { clearTimeout(timer); resolve(true); };
    });
  } catch {
    return true;
  }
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
    let settled = false;
    const done = (blocked) => {
      if (settled) return;
      settled = true;
      try { socket?.close(); } catch { }
      resolve(blocked);
    };
    try {
      socket = new globalThis[kind](url);
      socket.onopen = () => done(false);
      socket.onerror = () => done(true);
      setTimeout(() => done(true), 500);
    } catch {
      done(true);
    }
  });
}
