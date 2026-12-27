const GATE_SOURCE = atob(__AGENDAR_GATE_SOURCE__);
let mounted = false;

self.addEventListener("message", (event) => {
  if (mounted || event.source !== self.parent) return;
  const message = event.data;
  if (
    typeof message !== "object" || message === null || Array.isArray(message) ||
    message.t !== "mount" || typeof message.nonce !== "string" ||
    !/^[0-9a-f]{32}$/.test(message.nonce) || event.ports.length !== 1
  ) return;
  mounted = true;
  const gateUrl = URL.createObjectURL(new Blob([GATE_SOURCE], { type: "text/javascript" }));
  const gate = new Worker(gateUrl, { type: "module" });
  gate.postMessage(
    { t: "mount", nonce: message.nonce, mountUrl: new URL("./", location.href).href },
    [event.ports[0]],
  );
});
