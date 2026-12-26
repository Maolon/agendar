export async function activate(ctx) {
  const { hello } = ctx;
  ctx.report({ row: "boot-stage", context: "plugin", pass: true, details: { stage: "activate" } });
  let nestedBitmap = null;
  const nestedSource = await (await fetch(ctx.files["plugin/nested.mjs"])).text();
  ctx.report({ row: "boot-stage", context: "plugin", pass: true, details: { stage: "nested-source" } });
  const nestedUrl = URL.createObjectURL(new Blob([nestedSource], { type: "text/javascript" }));
  const nested = new Worker(nestedUrl, { type: "module" });
  ctx.report({ row: "boot-stage", context: "plugin", pass: true, details: { stage: "nested-created" } });
  const nestedDone = new Promise((resolve, reject) => {
    nested.onmessage = (event) => {
      if (event.data?.t === "probe") ctx.report(event.data.result);
      if (event.data?.t === "gl") {
        nestedBitmap = event.data.bitmap;
        resolve();
      }
    };
    nested.onerror = (event) => {
      ctx.report({ row: "nested-error", context: "nested", pass: false, details: { message: String(event.message ?? "nested probe failed").slice(0, 160) } });
      reject(new Error("nested probe failed"));
    };
  });
  nested.postMessage({ probeUrl: ctx.files["plugin/probe-core.mjs"] });
  const ownDone = import(ctx.files["plugin/probe-core.mjs"]).then(({ runCoreProbes }) =>
    runCoreProbes("plugin", (result) => ctx.report(result)));
  const probes = Promise.all([ownDone, nestedDone]);
  let pendingInit = null;
  void probes.then(() => {
    nested.terminate();
    if (pendingInit) ctx.send({ t: "inited", slot: pendingInit.slot,
      rigs: pendingInit.rigKeys.map((_, index) => index), sockets: [], events: [] });
  }).catch(() => {
    ctx.send({ t: "error", code: "asset", message: "Nested probe failed", fatal: true });
  });

  ctx.report({ row: "boot-stage", context: "plugin", pass: true, details: { stage: "ready" } });
  ctx.send({ t: "ready", nonce: hello.nonce, api: hello.manifest.api,
    slots: hello.manifest.slots, plugin: { id: hello.manifest.id, version: hello.manifest.version } });
  ctx.onMessage(async (message) => {
    if (message.t === "init") {
      pendingInit = message;
      return;
    }
    if (message.t !== "tick") return;
    await probes;
    const actors = message.slots["studio.actors"].actors;
    const first = nestedBitmap !== null;
    const bitmap = nestedBitmap ?? checkerBitmap();
    nestedBitmap = null;
    const size = first ? 32 : 96;
    ctx.send({ t: "frame", seq: message.seq, epoch: message.epoch, bitmaps: [bitmap],
      slots: { "studio.actors": { actors: actors.map(() => ({ bitmap: 0,
        src: [0, 0, size, size], anchor: [size / 2, size] })) } },
      stats: { draws: actors.length } }, [bitmap]);
  });
}

function checkerBitmap() {
  const canvas = new OffscreenCanvas(96, 96);
  const draw = canvas.getContext("2d");
  draw.fillStyle = "#63a4ff";
  draw.fillRect(0, 0, 96, 96);
  draw.fillStyle = "#172033";
  for (let y = 0; y < 96; y += 16) for (let x = 0; x < 96; x += 16) {
    if ((x + y) / 16 % 2 === 0) draw.fillRect(x, y, 16, 16);
  }
  return canvas.transferToImageBitmap();
}
