let testViolation = null;
let testFlush = null;
const testHeldFrames = [];

function routePluginMessage(event) {
  if (event.data?.t === "dev-probe") {
    self.postMessage({ t: "dev-plugin-probe", result: event.data.result });
    return;
  }
  if (hello?.host.version === "dev-fixture:hostile-x-queued" && event.data?.t === "frame" && outstanding) {
    if (testHeldFrames.length < 50 && event.data.seq === outstanding.tick.seq && event.data.epoch === outstanding.tick.epoch) {
      testHeldFrames.push(event.data);
      return;
    }
    if (testHeldFrames.length === 50 && event.data.seq !== outstanding.tick.seq) {
      receivePlugin(event);
      for (const data of testHeldFrames) receivePlugin({ data });
      return;
    }
  }
  receivePlugin(event);
}

const rawTestPost = post;
post = function (record, transfer = []) {
  if (record.t === "frame") testForwardedFrames += 1;
  if (record.t === "violation") {
    testViolation = record.code;
    return;
  }
  if (record.t === "dead" && testViolation === 9) {
    rawTestPost({ t: "violation", code: 9 });
    rawTestPost({ t: "dead" });
    return;
  }
  if (record.t === "dead" && testViolation !== null) {
    if (testFlush !== null) clearTimeout(testFlush);
    testFlush = setTimeout(() => {
      self.postMessage({ t: "dev-plugin-probe", result: { row: "gate-cleanup", context: "gate", pass: true,
        details: { closedBitmaps: testClosedBitmaps, forwardedFramesBeforeViolation: testForwardedFrames, violation: testViolation } } });
      rawTestPost({ t: "violation", code: testViolation });
      rawTestPost({ t: "dead" });
    }, 100);
    return;
  }
  rawTestPost(record, transfer);
};

self.addEventListener("message", (event) => {
  if (event.data?.t !== "mount" || event.ports.length !== 1) return;
  const port = event.ports[0];
  void runCoreProbes("gate", (result) => self.postMessage({ t: "dev-plugin-probe", result }));
  void runTokenProbes();
  port.addEventListener("message", (hostEvent) => {
    if (hostEvent.data?.t === "dev-revoke-probe" && hello) {
      void revokedFetch(hello.files[hello.manifest.entry], "n");
    }
    if (hostEvent.data?.t === "dev-multi-mount-probe") {
      void revokedFetch(hostEvent.data.mismatched, "m-live-pair");
    }
  });
});

async function runTokenProbes() {
  for (let count = 0; count < 100 && !hello; count += 1) await new Promise((resolve) => setTimeout(resolve, 20));
  if (!hello) {
    self.postMessage({ t: "dev-plugin-probe", result: { row: "m", context: "gate", pass: false } });
    return;
  }
  const entry = hello.files[hello.manifest.entry];
  const mount = entry.slice(0, entry.lastIndexOf("/") + 1);
  const token = entry.slice(mount.length);
  const foreign = `agendar-plugin://localhost/${"1".repeat(32)}/${token}`;
  for (const url of [`${mount}plugin/main.mjs`, `${mount}../${token}`, `${mount}%2e%2e/${token}`,
    `${mount}${"0".repeat(32)}`, foreign]) {
    if (!await notFound(url)) {
      self.postMessage({ t: "dev-plugin-probe", result: { row: "m", context: "gate", pass: false, details: { urlKind: "accepted forbidden URL" } } });
      return;
    }
  }
  self.postMessage({ t: "dev-plugin-probe", result: { row: "m", context: "gate", pass: true,
    details: { raw: 404, traversal: 404, encodedTraversal: 404, unknown: 404, mismatched: 404 } } });
}

async function revokedFetch(url, row) {
  const blocked = await notFound(url);
  self.postMessage({ t: "dev-plugin-probe", result: { row, context: "gate", pass: blocked,
    details: { afterDispose: row === "n", mismatchedLivePair: row === "m-live-pair", result: blocked ? 404 : 200 } } });
}

async function notFound(url) {
  try {
    const response = await fetch(url);
    return response.status === 404;
  } catch {
    return true;
  }
}
