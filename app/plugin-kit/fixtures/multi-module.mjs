export async function activate(ctx) {
  const { hello } = ctx;
  const chunk = await import(ctx.files["plugin/chunk.mjs"]);
  ctx.report({ row: "multi-module", context: "plugin", pass: chunk.answer() === 42,
    details: { imported: "plugin/chunk.mjs", answer: chunk.answer() } });
  ctx.send({ t: "ready", nonce: hello.nonce, api: hello.manifest.api,
    slots: hello.manifest.slots, plugin: { id: hello.manifest.id, version: hello.manifest.version } });
  ctx.onMessage((message) => {
    if (message.t === "init") {
      ctx.send({ t: "inited", slot: message.slot, rigs: message.rigKeys.map((_, index) => index), sockets: [], events: [] });
    } else if (message.t === "tick") {
      const bitmap = chunk.bitmap();
      const actors = message.slots["studio.actors"].actors;
      ctx.send({ t: "frame", seq: message.seq, epoch: message.epoch, bitmaps: [bitmap],
        slots: { "studio.actors": { actors: actors.map(() => ({ bitmap: 0, src: [0, 0, 32, 32], anchor: [16, 32] })) } } }, [bitmap]);
    }
  });
}
