export function answer() { return 42; }
export function bitmap() {
  const canvas = new OffscreenCanvas(32, 32);
  const draw = canvas.getContext("2d");
  draw.fillStyle = "#c77dff";
  draw.fillRect(0, 0, 32, 32);
  return canvas.transferToImageBitmap();
}
