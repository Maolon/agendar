import vm from "node:vm";
import { describe, expect, it, vi } from "vitest";
import bootSource from "../plugins/boot.ts?raw";

async function boot(grants = ["webgl2"], reject = false) {
  const listeners = new Set<(event: { data: any }) => void>();
  const posted: any[] = [];
  const imported: string[] = [];
  const activate = vi.fn((ctx: any) => {
    if (reject) return Promise.reject(new Error("private detail"));
    ctx.onMessage((message: unknown) => ctx.send({ echoed: message }));
    return undefined;
  });
  const other = vi.fn();
  const self = {
    addEventListener: vi.fn((_type: string, handler: (event: { data: any }) => void) => { listeners.add(handler); }),
    removeEventListener: vi.fn((_type: string, handler: (event: { data: any }) => void) => { listeners.delete(handler); }),
    postMessage: vi.fn((message: unknown) => { posted.push(message); }),
  };
  const context = vm.createContext({
    self,
    OffscreenCanvas: class {},
    Worker: class { terminate() {} },
    __bootImport: async (specifier: string) => {
      imported.push(specifier);
      return { activate, other };
    },
  });
  const executable = bootSource.replace("await import(message.entryUrl)", "await globalThis.__bootImport(message.entryUrl)");
  expect(executable).not.toBe(bootSource);
  const script = new vm.Script(executable);
  script.runInContext(context);
  const initial = [...listeners][0]!;
  const message = {
    hello: { nonce: "a".repeat(32), files: { "plugin/main.mjs": "agendar-plugin://localhost/m/f" } },
    entryUrl: "agendar-plugin://localhost/m/f", grants,
  };
  initial({ data: message });
  initial({ data: { ...message, entryUrl: "agendar-plugin://localhost/other/f" } });
  await vi.waitFor(() => expect(activate).toHaveBeenCalledTimes(1));
  return { listeners, posted, imported, activate, other, self, context };
}

describe("plugin boot blob", () => {
  it("takes only the first message, imports its entry and calls only activate(ctx)", async () => {
    const result = await boot();
    expect(result.imported).toEqual(["agendar-plugin://localhost/m/f"]);
    expect(result.other).not.toHaveBeenCalled();
    expect(result.listeners.size).toBe(1);
    const ctx = result.activate.mock.calls[0]![0];
    expect(ctx.hello.nonce).toBe("a".repeat(32));
    expect(ctx.files).toBe(ctx.hello.files);
    ctx.send({ t: "ready" });
    expect(result.posted).toEqual([{ t: "ready" }]);
    const protocol = [...result.listeners][0]!;
    protocol({ data: { t: "suspend" } });
    expect(result.posted.at(-1)).toEqual({ echoed: { t: "suspend" } });
  });

  it("removes canvas and worker globals before activation without webgl2", async () => {
    const result = await boot([]);
    const activatedGlobals = result.activate.mock.calls[0]![0];
    expect(activatedGlobals).toBeDefined();
    expect((result.context as any).OffscreenCanvas).toBeUndefined();
    expect((result.context as any).Worker).toBeUndefined();
  });

  it("best-effort bounds the plugin to two live nested Workers", async () => {
    const result = await boot(["webgl2"]);
    const Worker = (result.context as any).Worker;
    const first = new Worker("blob:first");
    const second = new Worker("blob:second");
    expect(() => new Worker("blob:third")).toThrow("nested worker limit");
    expect(() => new Worker.prototype.constructor("blob:prototype-bypass")).toThrow("nested worker limit");
    expect(Object.getPrototypeOf(Worker)).toBeNull();
    first.terminate();
    expect(() => new Worker("blob:after-terminate")).not.toThrow();
    expect(() => second.terminate()).not.toThrow();
  });

  it("keeps globals with webgl2 and sends a fixed fatal activation error", async () => {
    const allowed = await boot(["webgl2"]);
    expect((allowed.context as any).OffscreenCanvas).toBeDefined();
    const failed = await boot(["webgl2"], true);
    await vi.waitFor(() => expect(failed.posted).toContainEqual({
      t: "error", code: "init_failed", message: "Plugin activation failed", fatal: true,
    }));
    expect(JSON.stringify(failed.posted)).not.toContain("private detail");
  });
});
