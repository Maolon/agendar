const WIDTH = 2304;
const HEIGHT = 1664;
const CELL_W = 192;
const CELL_H = 208;

export async function activate(ctx) {
  const { hello } = ctx;
  const canvas = new OffscreenCanvas(WIDTH, HEIGHT);
  const gl = canvas.getContext("webgl2", { alpha: true, premultipliedAlpha: true });
  if (!gl) throw new Error("GL atlas requires WebGL2");
  gl.disable(gl.DEPTH_TEST);
  gl.clearColor(0.09, 0.12, 0.2, 1);
  gl.clear(gl.COLOR_BUFFER_BIT);
  gl.enable(gl.SCISSOR_TEST);
  for (let row = 0; row < 8; row += 1) for (let column = 0; column < 12; column += 1) {
    gl.scissor(column * CELL_W, row * CELL_H, CELL_W, CELL_H);
    gl.clearColor(0.25 + column / 24, 0.35 + row / 24, 0.65, 1);
    gl.clear(gl.COLOR_BUFFER_BIT);
  }
  gl.disable(gl.SCISSOR_TEST);
  ctx.report({ row: "gl-atlas", context: "plugin", pass: true,
    details: { width: WIDTH, height: HEIGHT, origin: "WebGL2 OffscreenCanvas", interfaceChanged: false } });
  ctx.send({ t: "ready", nonce: hello.nonce, api: hello.manifest.api,
    slots: hello.manifest.slots, plugin: { id: hello.manifest.id, version: hello.manifest.version } });
  ctx.onMessage((message) => {
    if (message.t === "degrade") return;
    if (message.t === "init") {
      ctx.send({ t: "inited", slot: message.slot, rigs: message.rigKeys.map((_, index) => index), sockets: [], events: [] });
      return;
    }
    if (message.t !== "tick") return;
    const bitmap = canvas.transferToImageBitmap();
    const actors = message.slots["studio.actors"].actors;
    const output = actors.map((_, index) => {
      const cell = index % 96;
      return { bitmap: 0, src: [(cell % 12) * CELL_W, Math.floor(cell / 12) * CELL_H, CELL_W, CELL_H],
        anchor: [CELL_W / 2, CELL_H] };
    });
    ctx.send({ t: "frame", seq: message.seq, epoch: message.epoch, bitmaps: [bitmap],
      slots: { "studio.actors": { actors: output } }, stats: { draws: actors.length } }, [bitmap]);
  });
}
