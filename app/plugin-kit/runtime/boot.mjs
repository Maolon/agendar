// @ts-nocheck -- JS-compatible source is exercised as the exact worker bytes.
let booted = false;

self.addEventListener("message", function boot(event) {
  if (booted) return;
  booted = true;
  self.removeEventListener("message", boot);
  const message = event.data;
  const hello = message.hello;
  const grants = message.grants;
  if (!grants.includes("webgl2")) {
    try {
      Object.defineProperty(globalThis, "OffscreenCanvas", { value: undefined, configurable: true });
      Object.defineProperty(globalThis, "Worker", { value: undefined, configurable: true });
    } catch {
    }
  } else {
    installWorkerLimit();
  }

  let receiver = null;
  self.addEventListener("message", (next) => {
    receiver?.(next.data);
  });
  const context = {
    hello,
    files: hello.files,
    send(value, transfer = []) {
      self.postMessage(value, transfer);
    },
    onMessage(handler) {
      receiver = handler;
    },
  };

  void (async () => {
    const module = await import(message.entryUrl);
    await module.activate(context);
  })().catch(() => {
    context.send({ t: "error", code: "init_failed", message: "Plugin activation failed", fatal: true });
  });
});

function installWorkerLimit() {
  try {
    const NativeWorker = globalThis.Worker;
    if (typeof NativeWorker !== "function") return;
    const children = new Set();
    function BoundedWorker(...args) {
      if (children.size >= 2) throw new Error("Plugin nested worker limit reached");
      const child = new NativeWorker(...args);
      children.add(child);
      try {
        const terminate = child.terminate;
        Object.defineProperty(child, "terminate", {
          configurable: true,
          value: () => {
            children.delete(child);
            terminate.call(child);
          },
        });
      } catch {
      }
      return child;
    }
    Object.setPrototypeOf(BoundedWorker, null);
    const prototype = Object.create(NativeWorker.prototype);
    Object.defineProperty(prototype, "constructor", { value: BoundedWorker, configurable: true, writable: true });
    Object.defineProperty(BoundedWorker, "prototype", { value: prototype });
    Object.defineProperty(globalThis, "Worker", { value: BoundedWorker, configurable: true, writable: true });
  } catch {
  }
}
