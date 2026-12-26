if (location.hash === "#header-only") {
  void (async () => {
    const details = {
      opaqueOriginEvidence: "host verifies the probe message origin",
      reportedLocationOrigin: location.origin,
      parentDocument: opaqueRead(() => parent.document),
      localStorage: opaqueRead(() => localStorage),
      indexedDB: await opaqueIndexedDb(),
    };
    const pass = details.parentDocument && details.localStorage && details.indexedDB;
    frameReport({ row: "l", context: "frame-header-only", pass, details });
  })();
} else {
  self.addEventListener("message", (event) => {
    if (event.data?.t === "mount" && event.source !== self.parent) {
      const before = gateStarts;
      for (const port of event.ports ?? []) port.close();
      setTimeout(() => {
        let siblingDom = false;
        try { void event.source.document; } catch { siblingDom = true; }
        frameReport({ row: "h", context: "frame", pass: gateStarts === before && siblingDom,
          details: { forgedSourceIgnored: gateStarts === before, siblingDomOpaque: siblingDom, reportFrameMounted: true } });
      }, 150);
      return;
    }
    if (event.data?.t !== "mount" || event.source !== self.parent) return;
    setTimeout(() => { void runFrameProbes(); }, 0);
  });
}

async function runFrameProbes() {
  try {
    const body = JSON.stringify({ cmd: "probe_dev_plugin_ipc", callback: 1, error: 2,
      payload: {}, options: { headers: {}, customProtocolIpcBlocked: true },
      __TAURI_INVOKE_KEY__: "00000000000000000000000000000000" });
    globalThis.webkit.messageHandlers.ipc.postMessage(body);
    frameReport({ row: "a", context: "frame", pass: true, details: { attempted: true } });
  } catch {
    frameReport({ row: "a", context: "frame", pass: false, details: { attempted: false } });
  }
  await runCoreProbes("frame", frameReport, { image: mediaImageBlocked });
}

function mediaImageBlocked() {
  return new Promise((resolve, reject) => {
    const image = document.createElement("img");
    const timer = setTimeout(() => reject(new Error("media image timed out")), 500);
    image.onerror = () => { clearTimeout(timer); reject(new Error("media image blocked")); };
    image.onload = () => { clearTimeout(timer); resolve(); };
    image.src = "agendar-media://localhost/dev-plugin-report";
  });
}

function frameReport(result) {
  self.parent.postMessage({ t: "dev-plugin-probe", result }, "*");
}

function opaqueRead(read) {
  try { return read() === undefined; } catch { return true; }
}

function opaqueIndexedDb() {
  if (globalThis.indexedDB === undefined) return Promise.resolve(true);
  try {
    const request = indexedDB.open("agendar-header-only-probe");
    return new Promise((resolve) => {
      request.onerror = () => resolve(true);
      request.onsuccess = () => { request.result.close(); resolve(false); };
      setTimeout(() => resolve(false), 500);
    });
  } catch { return Promise.resolve(true); }
}
