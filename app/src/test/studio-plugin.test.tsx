import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { AgentStudio } from "../components/AgentStudio";
import type { ThemePack, ThemePlugin } from "../api/types";
import type { PluginMount } from "../plugins/productionHost";
import { fakeContext, studioPackFixture, studioSnapshot } from "./studioFixtures";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const eventListeners = vi.hoisted(() => new Map<string, (payload: unknown) => void>());
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (event: string, callback: (payload: unknown) => void) => {
    eventListeners.set(event, callback);
    return () => eventListeners.delete(event);
  }),
}));

const plugin: ThemePlugin = {
  id: "example.engine", version: "1.0.0", slots: { "studio.actors": 1 },
  digest: "d".repeat(64), runnable: true, changed: false,
};
const mount: PluginMount = {
  mountUrl: `agendar-plugin://localhost/${"a".repeat(32)}/runner.html`,
  nonce: "b".repeat(32),
  files: { "plugin/main.mjs": `agendar-plugin://localhost/${"a".repeat(32)}/${"c".repeat(32)}` },
  manifest: { id: plugin.id, version: plugin.version, api: 1, slots: { "studio.actors": 1 }, entry: "plugin/main.mjs" },
  grants: ["webgl2"], digest: plugin.digest, changed: false,
};

function pack(overrides: Partial<ThemePack> = {}): ThemePack {
  return studioPackFixture({ plugins: [plugin], ...overrides });
}

function view(activePack: ThemePack, mode: "room" | "strip" = "room") {
  return <AgentStudio mode={mode} snapshot={studioSnapshot()} motion={false} activePack={activePack} onSelect={vi.fn()} />;
}

describe("Studio installed theme plugins", () => {
  beforeEach(() => {
    window.localStorage.clear();
    eventListeners.clear();
    vi.stubGlobal("requestAnimationFrame", undefined);
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(() => fakeContext());
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation(async (command) => command === "mount_theme_plugin" ? structuredClone(mount) : undefined);
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("shows the verification notice and never invokes a mount for an invalid plugin", async () => {
    render(view(pack({ plugins: [{ ...plugin, runnable: false }] })));
    expect(await screen.findByTestId("plugin-notice")).toHaveTextContent("Agent plugin failed its check; showing sprites.");
    expect(vi.mocked(invoke)).not.toHaveBeenCalledWith("mount_theme_plugin", expect.anything());
  });

  it("mounts the native resolved standalone candidate instead of an embedded fallback", async () => {
    render(view(pack({
      plugins: [],
      resolved_plugins: [{ slot: "studio.actors", source: "theme_attachment", pack_slug: "checker", plugin }],
    })));
    await waitFor(() => expect(vi.mocked(invoke)).toHaveBeenCalledWith("mount_theme_plugin", {
      request: { themeSlug: "ai-chan-studio", pluginId: "example.engine" },
    }));
    expect(document.querySelector('iframe[title="Agendar plugin"]')).not.toBeNull();
  });

  it("announces a changed install returned by the production command", async () => {
    vi.mocked(invoke).mockImplementation(async (command) => command === "mount_theme_plugin"
      ? { ...structuredClone(mount), changed: true } : undefined);
    render(view(pack()));
    expect(await screen.findByTestId("plugin-notice")).toHaveTextContent("Agent plugin updated; running the new version.");
  });

  it("disposes and revokes on a theme reload/switch boundary", async () => {
    const view = render(<AgentStudio mode="room" snapshot={studioSnapshot()} motion={false} activePack={pack()} onSelect={vi.fn()} />);
    await waitFor(() => expect(document.querySelector('iframe[title="Agendar plugin"]')).not.toBeNull());
    view.rerender(<AgentStudio mode="room" snapshot={studioSnapshot()} motion={false} activePack={pack({ slug: "other", id: "pack:other", plugins: [] })} onSelect={vi.fn()} />);
    await waitFor(() => expect(vi.mocked(invoke)).toHaveBeenCalledWith("dispose_plugin_mount", { mountUrl: mount.mountUrl }));
    expect(document.querySelector('iframe[title="Agendar plugin"]')).toBeNull();
  });

  it("revokes on native close and creates a fresh mount for reopen", async () => {
    render(view(pack()));
    await waitFor(() => expect(document.querySelector('iframe[title="Agendar plugin"]')).not.toBeNull());
    await act(async () => eventListeners.get("agendar:plugin-dispose")?.({}));
    await waitFor(() => expect(vi.mocked(invoke)).toHaveBeenCalledWith("dispose_plugin_mount", { mountUrl: mount.mountUrl }));
    await waitFor(() => expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "mount_theme_plugin")).toHaveLength(2));
    expect(document.querySelector('iframe[title="Agendar plugin"]')).not.toBeNull();
  });

  it("keeps the same iframe mounted and suspends rather than remounting in strip mode", async () => {
    const active = pack();
    const rendered = render(view(active));
    await waitFor(() => expect(document.querySelector('iframe[title="Agendar plugin"]')).not.toBeNull());
    const frame = document.querySelector('iframe[title="Agendar plugin"]');
    rendered.rerender(view(active, "strip"));
    expect(document.querySelector('iframe[title="Agendar plugin"]')).toBe(frame);
    rendered.rerender(view(active, "room"));
    expect(document.querySelector('iframe[title="Agendar plugin"]')).toBe(frame);
    expect(vi.mocked(invoke).mock.calls.filter(([command]) => command === "mount_theme_plugin")).toHaveLength(1);
  });
});
