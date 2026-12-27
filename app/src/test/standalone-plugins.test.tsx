import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { createClient } from "../api/client";
import { ClientContext } from "../api/store";
import type { ListStandalonePluginsData, SetPluginAttachmentRequest } from "../api/types";
import { StandalonePluginSettings } from "../components/StandalonePluginSettings";
import { FakeClient } from "./fixtures";
import { studioPackFixture } from "./studioFixtures";

const base = "a".repeat(64);
const attached = "b".repeat(64);
const plugin = {
  id: "fixture.checker", version: "1.0.0", api: 1,
  slots: { "studio.actors": 1 }, digest: base, runnable: true, changed: false,
  name: "Standalone checker", built_by: "agendar-tests",
};
const theme = studioPackFixture({
  slug: "paper", id: "pack:paper", name: "Paper",
  resolved_plugins: [{
    slot: "studio.actors", source: "theme_attachment", pack_slug: "checker",
    plugin: { ...plugin, digest: attached },
  }],
});

function setup() {
  let data: ListStandalonePluginsData = {
    packs: [{ slug: "checker", plugin, plugin_errors: [] }], warnings: [], attachments: [],
  };
  const client = new FakeClient();
  const setPluginAttachment = vi.fn(async (request: SetPluginAttachmentRequest) => {
    data = {
      ...data,
      attachments: request.plugin ? [{ theme: request.theme, slot: request.slot, plugin: request.plugin }] : [],
    };
    return data;
  });
  const removeStandalonePlugin = vi.fn(async () => {
    data = { packs: [], warnings: [], attachments: [] };
    return data;
  });
  Object.assign(client, {
    listStandalonePlugins: vi.fn(async () => data),
    listThemePacks: vi.fn(async () => [theme]),
    setPluginAttachment,
    removeStandalonePlugin,
  });
  render(<ClientContext.Provider value={client}><StandalonePluginSettings /></ClientContext.Provider>);
  const externalRemove = () => {
    data = { packs: [], warnings: [], attachments: [], retired_digests: [base, attached] };
  };
  return { client, setPluginAttachment, removeStandalonePlugin, externalRemove };
}

describe("standalone plugin Settings", () => {
  it("clears retired flags through the shared theme-pack client scan", async () => {
    window.localStorage.setItem(`agendar.plugin-hang.v1:${base}`, "1");
    window.localStorage.setItem(`agendar.plugin-hang.v1:${attached}`, "1");
    const client = createClient({
      invoke: async () => ({ v: 1, ok: true, data: {
        packs: [], warnings: [], retired_digests: [base, attached],
      } }),
      listen: vi.fn(),
    });
    await client.listThemePacks();
    expect(window.localStorage.getItem(`agendar.plugin-hang.v1:${base}`)).toBeNull();
    expect(window.localStorage.getItem(`agendar.plugin-hang.v1:${attached}`)).toBeNull();
  });


  it("attaches and detaches a theme slot without a consent prompt", async () => {
    const user = userEvent.setup();
    const { setPluginAttachment } = setup();
    const select = await screen.findByRole("combobox", { name: "Agent plugin for Paper" });
    expect(screen.getByRole("option", { name: "Theme default" })).toBeInTheDocument();
    expect(screen.queryByText("Paper · actors")).toBeNull();
    expect(screen.queryByText("Use a standalone plugin for this theme slot.")).toBeNull();
    await user.selectOptions(select, "fixture.checker");
    await waitFor(() => expect(setPluginAttachment).toHaveBeenLastCalledWith({
      theme: "paper", slot: "studio.actors", plugin: "fixture.checker",
    }));
    expect(screen.queryByText(/consent/i)).toBeNull();
    await user.selectOptions(select, "");
    await waitFor(() => expect(setPluginAttachment).toHaveBeenLastCalledWith({
      theme: "paper", slot: "studio.actors", plugin: null,
    }));
  });

  it("clears base and grant-aware flags after an external pack removal scan", async () => {
    const user = userEvent.setup();
    const { externalRemove } = setup();
    window.localStorage.setItem(`agendar.plugin-hang.v1:${base}`, "1");
    window.localStorage.setItem(`agendar.plugin-hang.v1:${attached}`, "1");
    externalRemove();
    await user.click(await screen.findByRole("button", { name: "Reload plugins" }));
    await waitFor(() => expect(window.localStorage.getItem(`agendar.plugin-hang.v1:${base}`)).toBeNull());
    expect(window.localStorage.getItem(`agendar.plugin-hang.v1:${attached}`)).toBeNull();
  });

  it("deletes only after confirmation and clears the removed snapshot flags", async () => {
    const user = userEvent.setup();
    const { removeStandalonePlugin } = setup();
    window.localStorage.setItem(`agendar.plugin-hang.v1:${base}`, "1");
    window.localStorage.setItem(`agendar.plugin-hang.v1:${attached}`, "1");
    await user.click(await screen.findByRole("button", { name: "Remove Standalone checker" }));
    expect(removeStandalonePlugin).not.toHaveBeenCalled();
    const confirmation = screen.getByRole("group", { name: /Remove Standalone checker from this computer/ });
    await user.click(within(confirmation).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(removeStandalonePlugin).toHaveBeenCalledWith({ slug: "checker" }));
    expect(window.localStorage.getItem(`agendar.plugin-hang.v1:${base}`)).toBeNull();
    expect(window.localStorage.getItem(`agendar.plugin-hang.v1:${attached}`)).toBeNull();
    expect(await screen.findByText("No standalone plugin packs found.")).toBeInTheDocument();
  });
});
