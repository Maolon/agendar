export async function activate(ctx) {
  const { hello } = ctx;
  const granted = hello.grants.includes("wasm");
  const types = {
    "plugin/image.webp": "image/webp", "plugin/image.png": "image/png",
    "plugin/data.json": "application/json", "plugin/alpha.bin": "application/octet-stream",
    "plugin/add.wasm": "application/wasm",
  };
  const responses = {};
  let filesPass = true;
  for (const [path, expected] of Object.entries(types)) {
    try {
      const response = await fetch(ctx.files[path]);
      const type = response.headers.get("content-type");
      responses[path] = { status: response.status, type };
      if (response.status !== 200 || type !== expected) filesPass = false;
    } catch {
      responses[path] = { status: 0, type: "fetch rejected" };
      filesPass = false;
    }
  }
  let webp = null;
  let png = null;
  try {
    webp = await createImageBitmap(await (await fetch(ctx.files["plugin/image.webp"])).blob(), { premultiplyAlpha: "premultiply", colorSpaceConversion: "none" });
    png = await createImageBitmap(await (await fetch(ctx.files["plugin/image.png"])).blob());
  } catch { filesPass = false; }
  let wasmResult = "refused";
  try {
    const module = await WebAssembly.instantiateStreaming(fetch(ctx.files["plugin/add.wasm"]));
    wasmResult = module.instance.exports.add(2, 3) === 5 ? "ok" : "wrong result";
  } catch { }
  if (granted ? wasmResult !== "ok" : wasmResult !== "refused") filesPass = false;
  ctx.report({ row: "z", context: "plugin", pass: Boolean(filesPass && webp && png),
    details: { responses, webpDecoded: !!webp, pngDecoded: !!png, wasmGranted: granted, wasmStreaming: wasmResult } });
  ctx.report({ row: "aa", context: "plugin", pass: webp ? await exactPremultiplied(ctx, webp) : false,
    details: { premultiplyAlpha: "premultiply", unpackPremultiply: true } });
  webp?.close();
  png?.close();

  ctx.send({ t: "ready", nonce: hello.nonce, api: hello.manifest.api,
    slots: hello.manifest.slots, plugin: { id: hello.manifest.id, version: hello.manifest.version } });
  ctx.onMessage((message) => {
    if (message.t === "init") {
      ctx.send({ t: "inited", slot: message.slot, rigs: message.rigKeys.map((_, index) => index), sockets: [], events: [] });
    } else if (message.t === "tick") {
      const bitmap = checkerBitmap();
      const actors = message.slots["studio.actors"].actors;
      ctx.send({ t: "frame", seq: message.seq, epoch: message.epoch, bitmaps: [bitmap],
        slots: { "studio.actors": { actors: actors.map(() => ({ bitmap: 0, src: [0, 0, 96, 96], anchor: [48, 96] })) } } }, [bitmap]);
    }
  });
}

async function exactPremultiplied(ctx, bitmap) {
  const reference = new Uint8Array(await (await fetch(ctx.files["plugin/alpha.bin"])).arrayBuffer());
  const canvas = new OffscreenCanvas(bitmap.width, bitmap.height);
  const gl = canvas.getContext("webgl2");
  if (!gl || reference.length !== bitmap.width * bitmap.height * 4) return false;
  const texture = gl.createTexture();
  gl.bindTexture(gl.TEXTURE_2D, texture);
  gl.pixelStorei(gl.UNPACK_PREMULTIPLY_ALPHA_WEBGL, true);
  gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.NONE);
  gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, gl.RGBA, gl.UNSIGNED_BYTE, bitmap);
  const framebuffer = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, framebuffer);
  gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, texture, 0);
  const actual = new Uint8Array(reference.length);
  gl.readPixels(0, 0, bitmap.width, bitmap.height, gl.RGBA, gl.UNSIGNED_BYTE, actual);
  for (let index = 0; index < reference.length; index += 4) {
    const alpha = reference[index + 3];
    for (let channel = 0; channel < 3; channel += 1) {
      if (actual[index + channel] !== Math.round(reference[index + channel] * alpha / 255)) return false;
    }
    if (actual[index + 3] !== alpha) return false;
  }
  return true;
}

function checkerBitmap() {
  const canvas = new OffscreenCanvas(96, 96);
  const draw = canvas.getContext("2d");
  draw.fillStyle = "#70c1b3";
  draw.fillRect(0, 0, 96, 96);
  draw.fillStyle = "#172033";
  for (let y = 0; y < 96; y += 16) for (let x = 0; x < 96; x += 16) {
    if ((x + y) / 16 % 2 === 0) draw.fillRect(x, y, 16, 16);
  }
  return canvas.transferToImageBitmap();
}
