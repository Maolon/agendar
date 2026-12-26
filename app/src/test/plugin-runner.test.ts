import vm from "node:vm";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it, vi } from "vitest";
import runnerSource from "../../src-tauri/src/plugins/runner.template.mjs?raw";
import { FakeWorker } from "./pluginWorkerHarness";

function runner() {
  FakeWorker.instances = [];
  let listener: ((event: any) => void) | undefined;
  const parent = { name: "parent" };
  const port = { name: "port2" };
  const self = {
    parent,
    addEventListener: vi.fn((type: string, handler: (event: any) => void) => {
      if (type === "message") listener = handler;
    }),
  };
  class URLWithObjects extends URL {
    static override createObjectURL = vi.fn(() => "blob:gate");
    static override revokeObjectURL = vi.fn();
  }
  const context = {
    self, parent, location: { href: `agendar-plugin://localhost/${"a".repeat(32)}/runner.html` },
    Worker: FakeWorker, Blob,
    __AGENDAR_GATE_SOURCE__: "Z2F0ZQ==",
    atob: () => "gate source",
    URL: URLWithObjects,
  };
  vm.runInNewContext(runnerSource, context);
  return {
    parent, port,
    emit: (source: unknown, data: unknown, ports: unknown[] = [port]) => listener?.({ source, data, ports }),
  };
}

const mount = { t: "mount", nonce: "b".repeat(32) };

describe("plugin runner", () => {
  it("accepts only the first parent-sourced mount and transfers port2 to a module gate", () => {
    const page = runner();
    page.emit({ name: "sibling" }, mount);
    expect(FakeWorker.instances).toHaveLength(0);
    page.emit(page.parent, { t: "other" });
    page.emit(page.parent, { ...mount, nonce: "short" });
    expect(FakeWorker.instances).toHaveLength(0);
    page.emit(page.parent, mount);
    expect(FakeWorker.instances).toHaveLength(1);
    const gate = FakeWorker.instances[0]!;
    expect(gate.options).toEqual({ type: "module" });
    expect(gate.sent).toHaveLength(1);
    expect(gate.sent[0]).toMatchObject({ t: "mount", nonce: mount.nonce });
    page.emit(page.parent, { ...mount, nonce: "c".repeat(32) }, [{ name: "second" }]);
    expect(FakeWorker.instances).toHaveLength(1);
    expect(gate.sent).toHaveLength(1);
  });

  it("has no evaluator, DOM HTML sink, dynamic import or port handler", () => {
    const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
    for (const forbidden of ["eval(", "Function(", "innerHTML", "import(", ".onmessage"]) {
      expect(runnerSource).not.toContain(forbidden);
    }
    expect(runnerSource).toContain("new Blob([GATE_SOURCE]");
    expect(runnerSource).toContain("[event.ports[0]]");
    const html = readFileSync(path.resolve(root, "src-tauri/src/plugins/runner.html"), "utf8");
    expect(html).toContain('type="module" src="./runner.mjs"');
    expect(html).not.toMatch(/<script[^>]*>[^<\s]/);
  });
});
