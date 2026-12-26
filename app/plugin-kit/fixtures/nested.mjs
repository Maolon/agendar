self.postMessage({ t: "probe", result: { row: "boot-stage", context: "nested", pass: true, details: { stage: "evaluated" } } });
self.onmessage = async (event) => {
  if (typeof event.data?.probeUrl !== "string") return;
  const { runCoreProbes } = await import(event.data.probeUrl);
  await runCoreProbes("nested", (result) => self.postMessage({ t: "probe", result }));
  const canvas = new OffscreenCanvas(32, 32);
  const gl = canvas.getContext("webgl2");
  if (!gl) throw new Error("nested WebGL2 unavailable");
  gl.clearColor(0.2, 0.8, 0.55, 1);
  gl.clear(gl.COLOR_BUFFER_BIT);
  const bitmap = canvas.transferToImageBitmap();
  self.postMessage({ t: "gl", bitmap }, [bitmap]);
};
