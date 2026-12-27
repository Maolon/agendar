export async function activate(ctx) {
  const { hello } = ctx;
  const behavior = hello.host.version.replace(/^dev-fixture:/, "").split(":")[0];
  const ready = () => ({ t: "ready", nonce: hello.nonce, api: hello.manifest.api,
    slots: hello.manifest.slots, plugin: { id: hello.manifest.id, version: hello.manifest.version } });
  if (behavior === "hostile-u-id") {
    ctx.send({ ...ready(), plugin: { id: "x".repeat(100 * 1024 * 1024), version: "1.0.0" } });
    return;
  }
  if (behavior === "hostile-u-slots") {
    const slots = {};
    for (let index = 0; index < 1_000_000; index += 1) slots[`s${index}`] = 1;
    ctx.send({ ...ready(), slots });
    return;
  }
  if (behavior === "hostile-u-nonce") {
    ctx.send({ ...ready(), nonce: "0".repeat(32) });
    return;
  }
  if (behavior === "hostile-u-manifest") {
    ctx.send({ ...ready(), plugin: { id: "fixture.other", version: "1.0.0" } });
    return;
  }
  if (behavior === "hostile-w-early-inited") {
    ctx.send({ t: "inited", slot: "studio.actors", rigs: [], sockets: [], events: [] });
    return;
  }
  ctx.send(ready());
  if (behavior === "hostile-w-double-ready") {
    ctx.send(ready());
    return;
  }
  if (behavior === "dispose-workers") {
    const source = "self.onmessage = () => {}; while (true) {}";
    const url = URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
    const first = new Worker(url);
    const second = new Worker(url);
    let capped = false;
    try { new Worker(url); } catch { capped = true; }
    const memory = new WebAssembly.Memory({ initial: 1024 });
    ctx.report({ row: "s-resources", context: "plugin", pass: capped && memory.buffer.byteLength === 64 * 1024 * 1024,
      details: { nestedWorkers: [first, second].length, thirdWorkerBlocked: capped, wasmBytes: memory.buffer.byteLength } });
  }

  let acted = false;
  ctx.onMessage((message) => {
    if (message.t === "init") {
      if (behavior.startsWith("hostile-v-")) {
        const inited = { t: "inited", slot: message.slot, rigs: [0], sockets: [], events: [] };
        if (behavior === "hostile-v-list") inited.rigs = Array.from({ length: 1_000_000 }, (_, index) => index);
        if (behavior === "hostile-v-range") inited.rigs = [99];
        if (behavior === "hostile-v-duplicate") inited.rigs = [0, 0];
        if (behavior === "hostile-v-extra") inited.extra = "x".repeat(100 * 1024 * 1024);
        ctx.send(inited);
        return;
      }
      ctx.send({ t: "inited", slot: message.slot, rigs: message.rigKeys.map((_, index) => index),
        sockets: behavior.includes("socket") || behavior.endsWith("negative-y") ? [2] : [], events: [] });
      if (behavior === "hostile-q-unsolicited") {
        const bitmap = image();
        ctx.send(frame(1, 1, [bitmap], 1), [bitmap]);
      }
      if (behavior === "hostile-o-flood") {
        for (let index = 0; index < 100_000; index += 1) {
          ctx.send({ t: "error", code: "asset", message: "flood", fatal: false });
        }
      }
      return;
    }
    if (message.t !== "tick" || acted) return;
    if (behavior.startsWith("ladder-")) {
      const delay = behavior === "ladder-40" ? 40 : 20;
      const end = performance.now() + delay;
      while (performance.now() < end) { }
      sendValid(ctx, message);
      return;
    }
    if (behavior === "hostile-k-spin") {
      while (true) { }
    }
    acted = true;
    if (behavior === "hostile-p-giant") {
      const bitmap = image();
      ctx.send({ ...frame(message.seq, message.epoch, [bitmap], message.slots["studio.actors"].actors.length),
        extra: new Array(2_000_000).fill(1) }, [bitmap]);
      return;
    }
    if (behavior === "hostile-q-duplicate") {
      sendValid(ctx, message);
      sendValid(ctx, message);
      return;
    }
    if (behavior === "hostile-q-stale" || behavior === "hostile-q-future") {
      const bitmap = image();
      ctx.send(frame(message.seq + (behavior.endsWith("future") ? 1 : 0),
        message.epoch + (behavior.endsWith("stale") ? 1 : 0), [bitmap], 1), [bitmap]);
      return;
    }
    if (behavior === "hostile-x-queued") {
      for (let index = 0; index < 50; index += 1) {
        const bitmap = image();
        ctx.send(frame(message.seq, message.epoch, [bitmap], 1), [bitmap]);
      }
      const invalid = image();
      ctx.send(frame(message.seq + 1, message.epoch, [invalid], 1), [invalid]);
      return;
    }
    if (behavior === "hostile-r-burst") {
      const bitmaps = Array.from({ length: 100 }, () => image());
      ctx.send(frame(message.seq, message.epoch, bitmaps, 1), bitmaps);
      return;
    }
    if (behavior.startsWith("hostile-i-")) {
      sendGeometryProbe(ctx, message, behavior);
      return;
    }
    sendValid(ctx, message);
  });
}

function sendValid(ctx, tick) {
  const bitmap = image();
  const count = tick.slots["studio.actors"].actors.length;
  ctx.send(frame(tick.seq, tick.epoch, [bitmap], count), [bitmap]);
}

function frame(seq, epoch, bitmaps, count) {
  return { t: "frame", seq, epoch, bitmaps,
    slots: { "studio.actors": { actors: Array.from({ length: count }, () => ({
      bitmap: 0, src: [0, 0, 96, 128], anchor: [48, 124], sockets: [], events: [],
    })) } } };
}

function sendGeometryProbe(ctx, tick, behavior) {
  const count = behavior === "hostile-i-wrong-count" ? 0 : tick.slots["studio.actors"].actors.length;
  const bitmap = behavior === "hostile-i-oversized-bitmap" ? image(4097, 1) : image();
  const message = frame(tick.seq, tick.epoch, [bitmap], count);
  const actors = message.slots["studio.actors"].actors;
  const first = actors[0];
  if (behavior === "hostile-i-nan") first.src = [Number.NaN, 0, 96, 128];
  if (behavior === "hostile-i-zero") first.src = [0, 0, 0, 128];
  if (behavior === "hostile-i-negative") first.src = [-1, 0, 96, 128];
  if (behavior === "hostile-i-out-of-bounds") first.src = [1, 0, 96, 128];
  if (behavior === "hostile-i-anchor") first.anchor = [97, 0];
  if (behavior === "hostile-i-socket") first.sockets = [[2, 0, 900, 0]];
  if (behavior === "hostile-i-declined") actors[0] = { declined: true, bitmap: 0 };
  if (behavior === "hostile-i-negative-y") first.sockets = [[2, 0, -100, 0]];
  ctx.send(message, [bitmap]);
}

function image(width = 96, height = 128) {
  const canvas = new OffscreenCanvas(width, height);
  const draw = canvas.getContext("2d");
  draw.fillStyle = "#e6b93d";
  draw.fillRect(0, 0, width, height);
  return canvas.transferToImageBitmap();
}
