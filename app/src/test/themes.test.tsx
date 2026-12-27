import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import { App } from "../App";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ClientContext, SnapshotStore } from "../api/store";
import type { SetPreferencesRequest, SkinId, StudioMode, ThemePack } from "../api/types";
import { MESSAGES } from "../i18n/messages";
import {
  ALLOWED_THEME_TOKEN_KEYS,
  BUILT_IN_SKINS,
  applySkinToDocument,
  clearThemeTokenOverrides,
  isSafeCssColor,
  sanitizeThemeTokens,
} from "../state/themes";
import { Settings } from "../views/Settings";
import { FakeClient, makeSnapshot } from "./fixtures";
import { studioPackFixture } from "./studioFixtures";

const here = path.dirname(fileURLToPath(import.meta.url));
const read = (file: string) => readFileSync(path.join(here, "..", file), "utf8");

const PACK: ThemePack = {
  id: "pack:custom",
  slug: "custom",
  name: "Custom Night",
  tokens: { "--page": "#101820", "--amber": "rgb(255, 180, 0)", "--fg": "hsl(40, 30%, 92%)" },
  plugins: [],
  plugin_errors: [],
};

const OTHER: ThemePack = {
  id: "pack:other",
  slug: "other",
  name: "Other",
  tokens: { "--win": "#202020" },
  plugins: [],
  plugin_errors: [],
};

function freshRoot(): HTMLElement {
  return document.createElement("html");
}

afterEach(() => {
  const root = document.documentElement;
  clearThemeTokenOverrides(root);
  delete root.dataset.skin;
});

describe("isSafeCssColor", () => {
  it.each([
    "#fff",
    "#FFFA",
    "#101820",
    "#10182080",
    "rgb(255, 180, 0)",
    "rgba(20, 20, 20, 0.06)",
    "rgb(255 180 0 / 50%)",
    "hsl(40, 30%, 92%)",
    "hsla(40, 30%, 92%, .5)",
    "hsl(-40 30% 92%)",
  ])("accepts %s", (value) => {
    expect(isSafeCssColor(value)).toBe(true);
  });

  it.each([
    "",
    "red",
    "transparent",
    "#ff",
    "#fffff",
    "#ggg",
    "url(https://example.com/x.png)",
    "rgb(1,2,3); background: url(x)",
    "@import 'x'",
    "#fff}body{display:none",
    "{color:red}",
    "expression(alert(1))",
    "rgb(1, 2, 3",
    "rgb(1, 2)",
    "rgb(1, 2, 3, 4, 5)",
    "rgb(a, b, c)",
    "rgb(1px, 2px, 3px)",
    "rgb(var(--x), 1, 1)",
    "calc(1px + 2px)",
    "\"#fff\"",
    "'#fff'",
    "<script>",
    "#fff\\9",
    "#fff\n",
    "rgb(1,2,3)/*x*/",
    "var(--fg)",
    `rgb(${"1,".repeat(40)}1)`,
  ])("rejects %s", (value) => {
    expect(isSafeCssColor(value)).toBe(false);
  });
});

describe("sanitizeThemeTokens", () => {
  it("keeps only allowlisted keys with safe colors", () => {
    expect(
      sanitizeThemeTokens({
        "--page": "#101820",
        "--fg": " rgb(1, 2, 3) ",
        "--evil": "#fff",
        "--radius-card": "#fff",
        "--ui": "#fff",
        "--amber": "url(https://x)",
        "--red": "#fff; --page: url(x)",
        "--blue": "red",
        color: "#fff",
      }),
    ).toEqual({ "--page": "#101820", "--fg": "rgb(1, 2, 3)" });
  });

  it("matches the backend allowlist of color tokens", () => {
    expect(ALLOWED_THEME_TOKEN_KEYS).toContain("--page");
    expect(ALLOWED_THEME_TOKEN_KEYS).toContain("--on-accent");
    expect(ALLOWED_THEME_TOKEN_KEYS).not.toContain("--shadow");
    expect(ALLOWED_THEME_TOKEN_KEYS).not.toContain("--ui");
    const rust = read("../src-tauri/src/themes.rs");
    const block = /TOKEN_NAMES: &\[&str\] = &\[([^\]]*)\]/.exec(rust)?.[1] ?? "";
    const names = [...block.matchAll(/"(--[\w-]+)"/g)].map((match) => match[1]);
    expect(names).toEqual([...ALLOWED_THEME_TOKEN_KEYS]);
  });

  it("returns nothing for empty or missing input", () => {
    expect(sanitizeThemeTokens({})).toEqual({});
    expect(sanitizeThemeTokens(undefined as unknown as Record<string, string>)).toEqual({});
  });
});

describe("applySkinToDocument", () => {
  it("omits data-skin for calm and sets it for built-in skins", () => {
    const root = freshRoot();
    expect(applySkinToDocument(root, "cozy-studio")).toEqual([]);
    expect(root.dataset.skin).toBe("cozy-studio");
    applySkinToDocument(root, "warm-paper");
    expect(root.dataset.skin).toBe("warm-paper");
    applySkinToDocument(root, "calm");
    expect(root.hasAttribute("data-skin")).toBe(false);
    applySkinToDocument(root, "cozy-studio");
    applySkinToDocument(root, undefined);
    expect(root.hasAttribute("data-skin")).toBe(false);
  });

  it("applies a pack's sanitized tokens inline and clears them when switching away", () => {
    const root = freshRoot();
    const hostile: ThemePack = {
      ...PACK,
      tokens: { ...PACK.tokens, "--red": "url(https://x)", "--evil": "#fff", "--shadow": "#000" },
    };
    const applied = applySkinToDocument(root, "pack:custom", [OTHER, hostile]);
    expect(applied.sort()).toEqual(["--amber", "--fg", "--page"]);
    expect(root.dataset.skin).toBe("pack:custom");
    expect(root.style.getPropertyValue("--page")).toBe("#101820");
    expect(root.style.getPropertyValue("--amber")).toBe("rgb(255, 180, 0)");
    expect(root.style.getPropertyValue("--red")).toBe("");
    expect(root.style.getPropertyValue("--evil")).toBe("");
    expect(root.style.getPropertyValue("--win")).toBe("");

    applySkinToDocument(root, "pack:other", [OTHER, hostile]);
    expect(root.style.getPropertyValue("--page")).toBe("");
    expect(root.style.getPropertyValue("--win")).toBe("#202020");

    applySkinToDocument(root, "pack:custom", [hostile]);
    applySkinToDocument(root, "cozy-studio", [hostile]);
    expect(root.dataset.skin).toBe("cozy-studio");
    expect(root.style.getPropertyValue("--page")).toBe("");
    expect(root.style.getPropertyValue("--fg")).toBe("");
    applySkinToDocument(root, "pack:custom", [hostile]);
    applySkinToDocument(root, "calm");
    expect(root.hasAttribute("data-skin")).toBe(false);
    expect(root.getAttribute("style") ?? "").toBe("");
  });

  it("names a pack it cannot find without applying any override", () => {
    const root = freshRoot();
    applySkinToDocument(root, "pack:custom", [PACK]);
    expect(applySkinToDocument(root, "pack:gone", [PACK])).toEqual([]);
    expect(root.dataset.skin).toBe("pack:gone");
    expect(root.style.getPropertyValue("--page")).toBe("");
  });

  it("leaves unrelated inline styles alone", () => {
    const root = freshRoot();
    root.style.setProperty("--titlebar", "50px");
    applySkinToDocument(root, "pack:custom", [PACK]);
    clearThemeTokenOverrides(root, ["--page", "--titlebar"]);
    expect(root.style.getPropertyValue("--page")).toBe("");
    expect(root.style.getPropertyValue("--amber")).toBe("rgb(255, 180, 0)");
    expect(root.style.getPropertyValue("--titlebar")).toBe("50px");
  });
});

function linear(channel: number): number {
  return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
}
function luminance(hex: string): number {
  const value = hex.replace("#", "");
  const [r, g, b] = [0, 2, 4].map((at) => parseInt(value.slice(at, at + 2), 16) / 255) as [number, number, number];
  return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
}
function contrast(a: string, b: string): number {
  const [x, y] = [luminance(a), luminance(b)];
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

describe("skins stylesheet", () => {
  const css = read("styles/themes.css");
  const blocks = [...css.matchAll(/(:root[^{]*)\{([^}]*)\}/g)].map((match) => {
    const tokens: Record<string, string> = {};
    for (const decl of (match[2] ?? "").matchAll(/(--[\w-]+):\s*(#[0-9a-fA-F]{6})\s*;/g)) {
      tokens[decl[1]!] = decl[2]!.toLowerCase();
    }
    return { selector: (match[1] ?? "").trim(), tokens };
  });

  it("is imported after the token set and before every component stylesheet", () => {
    const main = read("main.tsx");
    const sheets = [...main.matchAll(/^import "\.\/styles\/([\w-]+)\.css";$/gm)].map((match) => match[1]);
    expect(sheets.slice(0, 3)).toEqual(["tokens", "motion", "themes"]);
    expect(read("styles/motion.css")).not.toMatch(/--(page|win|side|fg|line|fill|tile|amber|red|green|blue|term|thumb)[\w-]*\s*:/);
  });

  it("defines light, system-dark and explicit-dark palettes for both skins", () => {
    for (const skin of ["cozy-studio", "warm-paper"]) {
      const selectors = blocks.map((block) => block.selector);
      expect(selectors).toContain(`:root[data-skin="${skin}"]`);
      expect(selectors).toContain(`:root[data-skin="${skin}"]:not([data-theme="light"])`);
      expect(selectors).toContain(`:root[data-skin="${skin}"][data-theme="dark"]`);
    }
    expect(css).toMatch(/@media \(prefers-color-scheme: dark\)/);
    expect(blocks).toHaveLength(6);
  });

  it("holds WCAG AA text contrast and the approved accent label in every palette", () => {
    for (const { selector, tokens } of blocks) {
      for (const key of ALLOWED_THEME_TOKEN_KEYS.filter(
        (name) => name !== "--sel" && !name.startsWith("--st-"),
      )) {
        expect(tokens[key], `${selector} ${key}`).toBeDefined();
      }
      for (const surface of ["--win", "--page", "--side", "--fill"]) {
        expect(contrast(tokens["--fg"]!, tokens[surface]!), `${selector} --fg on ${surface}`).toBeGreaterThanOrEqual(7);
        expect(contrast(tokens["--fg2"]!, tokens[surface]!), `${selector} --fg2 on ${surface}`).toBeGreaterThanOrEqual(4.5);
      }
      for (const accent of ["--red", "--green", "--blue", "--amber-ink"]) {
        expect(contrast(tokens[accent]!, tokens["--win"]!), `${selector} ${accent}`).toBeGreaterThanOrEqual(4.5);
      }
      expect(tokens["--on-accent"]).toBe("#1d1d1f");
      expect(contrast(tokens["--on-accent"]!, tokens["--amber"]!), `${selector} label on amber`).toBeGreaterThanOrEqual(4.5);
      expect(contrast(tokens["--term-fg"]!, tokens["--term"]!), `${selector} terminal`).toBeGreaterThanOrEqual(7);
    }
  });

  it("only recolors: no layout, font or import rules", () => {
    expect(css).not.toMatch(/@import|url\(|--ui|--mono|--radius|--pane|--titlebar/);
  });
});

type PackClient = FakeClient & { packs: ThemePack[] };

function packClient(packs: ThemePack[] = [PACK]): PackClient {
  const client = Object.assign(new FakeClient(), { packs });
  const original = client.listThemePacks.bind(client);
  (client as { listThemePacks: () => Promise<ThemePack[]> }).listThemePacks = async () => {
    await original();
    return client.packs;
  };
  return client;
}

function renderSettings(client: FakeClient, skin?: SkinId, studio?: StudioMode) {
  const snapshot = makeSnapshot();
  if (skin) snapshot.preferences.skin = skin;
  if (studio) snapshot.preferences.studio_mode = studio;
  const onPreferences = vi.fn();
  render(
    <ClientContext.Provider value={client}>
      <Settings snapshot={snapshot} onPreferences={onPreferences} onRefresh={vi.fn()} />
    </ClientContext.Provider>,
  );
  return { snapshot, onPreferences };
}

function prefCalls(client: FakeClient): SetPreferencesRequest[] {
  return client.calls.filter((call) => call.command === "set_preferences").map((call) => call.request as SetPreferencesRequest);
}

const packCalls = (client: FakeClient) => client.calls.filter((call) => call.command === "list_theme_packs").length;

describe("Settings › General skin and Agent Studio", () => {
  it("lists built-in skins plus local packs and saves the chosen skin", async () => {
    const client = packClient();
    const { snapshot } = renderSettings(client);
    const select = screen.getByRole("combobox", { name: "Skin" });
    await waitFor(() => expect(within(select).getByRole("option", { name: "Custom Night" })).toBeInTheDocument());
    expect(within(select).getAllByRole("option").map((option) => option.textContent)).toEqual([
      "Calm",
      "Cozy Studio",
      "Warm Paper",
      "Custom Night",
    ]);
    expect(select).toHaveValue("calm");
    expect(screen.getByText("1 local Theme Packs")).toBeInTheDocument();

    const user = userEvent.setup();
    await user.selectOptions(select, "cozy-studio");
    await waitFor(() => expect(prefCalls(client)).toHaveLength(1));
    expect(prefCalls(client)[0]).toMatchObject({ skin: "cozy-studio", expected_revision: snapshot.preferences.revision });

    await user.selectOptions(select, "pack:custom");
    await waitFor(() => expect(prefCalls(client)).toHaveLength(2));
    expect(prefCalls(client)[1]).toMatchObject({ skin: "pack:custom" });
  });

  it("saves the Agent Studio mode", async () => {
    const client = packClient([studioPackFixture()]);
    renderSettings(client, undefined, "strip");
    const group = await screen.findByRole("radiogroup", { name: "Agent Studio" });
    expect(within(group).getAllByRole("radio").map((radio) => radio.parentElement?.textContent)).toEqual([
      "Off",
      "Compact strip",
      "Full studio",
    ]);
    expect(within(group).getByRole("radio", { name: "Compact strip" })).toBeChecked();
    const user = userEvent.setup();
    await user.click(within(group).getByRole("radio", { name: "Full studio" }));
    await waitFor(() => expect(prefCalls(client)).toHaveLength(1));
    expect(prefCalls(client)[0]).toMatchObject({ studio_mode: "room" });
    await user.click(within(group).getByRole("radio", { name: "Off" }));
    await waitFor(() => expect(prefCalls(client)).toHaveLength(2));
    expect(prefCalls(client)[1]).toMatchObject({ studio_mode: "off" });
  });

  it("defaults the studio to off when the preference is unset", async () => {
    renderSettings(packClient([studioPackFixture()]));
    expect(await screen.findByRole("radio", { name: "Off" })).toBeChecked();
  });

  it("reloads local packs on request and applies the active pack", async () => {
    const client = packClient();
    client.packs = [];
    renderSettings(client, "pack:custom");
    await waitFor(() => expect(screen.getByText("No local Theme Packs found.")).toBeInTheDocument());
    const select = screen.getByRole("combobox", { name: "Skin" });
    expect(select).toHaveValue("pack:custom");
    expect(within(select).getByRole("option", { name: "custom (not found)" })).toBeInTheDocument();
    expect(packCalls(client)).toBe(1);

    client.packs = [PACK, OTHER];
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Reload packs" }));
    await waitFor(() => expect(within(select).getByRole("option", { name: "Custom Night" })).toBeInTheDocument());
    expect(packCalls(client)).toBe(2);
    expect(within(select).getByRole("option", { name: "Other" })).toBeInTheDocument();
    expect(within(select).queryByRole("option", { name: "custom (not found)" })).toBeNull();
    expect(screen.getByText("2 local Theme Packs")).toBeInTheDocument();
    expect(document.documentElement.dataset.skin).toBe("pack:custom");
    expect(document.documentElement.style.getPropertyValue("--page")).toBe("#101820");
  });

  it("says so when the packs cannot be read", async () => {
    const client = packClient();
    (client as { listThemePacks: () => Promise<ThemePack[]> }).listThemePacks = async () => {
      throw new Error("boom");
    };
    renderSettings(client);
    await waitFor(() => expect(screen.getByText("Could not read the local Theme Packs.")).toBeInTheDocument());
    expect(screen.getByRole("combobox", { name: "Skin" })).toHaveValue("calm");
  });

  it("translates every skin and studio label in all three languages", () => {
    const keys = Object.keys(MESSAGES.en).filter((key) => key.startsWith("skin.") || key.startsWith("studio."));
    for (const key of [
      "studio.title",
      "studio.mode.off",
      "studio.mode.strip",
      "studio.mode.room",
      "studio.state.working",
      "studio.state.waiting",
      "studio.state.idle",
      "studio.state.offline",
      "studio.trays",
      "studio.empty",
      "skin.label",
      "skin.calm",
      "skin.cozy_studio",
      "skin.warm_paper",
      "skin.reload_packs",
      "skin.packs_empty",
    ]) {
      expect(keys).toContain(key);
    }
    for (const language of ["zh-Hans", "zh-Hant"] as const) {
      for (const key of keys) {
        const value = MESSAGES[language][key as keyof typeof MESSAGES.en];
        expect(value, `${language} ${key}`).toBeTruthy();
        expect(value, `${language} ${key}`).not.toBe(MESSAGES.en[key as keyof typeof MESSAGES.en]);
      }
    }
    for (const skin of BUILT_IN_SKINS) expect(MESSAGES.en[skin.label]).toBeTruthy();
  });
});

describe("App › skins and local Theme Packs", () => {
  function renderApp(skin?: SkinId, packs: ThemePack[] = [PACK]) {
    const snapshot = makeSnapshot();
    if (skin) snapshot.preferences.skin = skin;
    const client = packClient(packs);
    client.snapshot = structuredClone(snapshot);
    const store = new SnapshotStore(client);
    const view = render(<App client={client} store={store} surface="main" />);
    return { client, store, view };
  }

  const root = () => document.documentElement;
  const setSkin = (store: SnapshotStore, skin: SkinId) =>
    act(() => {
      const preferences = store.getState().snapshot!.preferences;
      store.applyPreferences({ ...preferences, skin });
    });

  it("loads the local packs for a pack skin and applies its sanitized tokens", async () => {
    const { client } = renderApp("pack:custom");
    await waitFor(() => expect(root().style.getPropertyValue("--page")).toBe("#101820"));
    expect(root().dataset.skin).toBe("pack:custom");
    expect(root().style.getPropertyValue("--amber")).toBe("rgb(255, 180, 0)");
    expect(packCalls(client)).toBeGreaterThanOrEqual(1);
  });

  it("does not read the packs for a built-in skin", async () => {
    const { client } = renderApp("cozy-studio");
    await waitFor(() => expect(root().dataset.skin).toBe("cozy-studio"));
    expect(packCalls(client)).toBe(0);
    expect(root().style.getPropertyValue("--page")).toBe("");
  });

  it("switches between packs and built-in skins, cleaning up overrides back to calm", async () => {
    const { client, store } = renderApp("pack:custom", [PACK, OTHER]);
    await waitFor(() => expect(root().style.getPropertyValue("--page")).toBe("#101820"));

    const before = packCalls(client);
    setSkin(store, "pack:other");
    await waitFor(() => expect(root().style.getPropertyValue("--win")).toBe("#202020"));
    expect(root().dataset.skin).toBe("pack:other");
    expect(root().style.getPropertyValue("--page")).toBe("");
    expect(packCalls(client)).toBeGreaterThan(before);

    setSkin(store, "warm-paper");
    await waitFor(() => expect(root().dataset.skin).toBe("warm-paper"));
    expect(root().style.getPropertyValue("--win")).toBe("");

    setSkin(store, "pack:custom");
    await waitFor(() => expect(root().style.getPropertyValue("--page")).toBe("#101820"));

    setSkin(store, "calm");
    await waitFor(() => expect(root().dataset.skin).toBeUndefined());
    for (const key of ALLOWED_THEME_TOKEN_KEYS) expect(root().style.getPropertyValue(key)).toBe("");
  });

  it("names a pack it cannot read without applying overrides", async () => {
    const snapshot = makeSnapshot();
    snapshot.preferences.skin = "pack:custom";
    const client = new FakeClient(snapshot);
    (client as { listThemePacks: () => Promise<ThemePack[]> }).listThemePacks = async () => {
      throw new Error("boom");
    };
    render(<App client={client} store={new SnapshotStore(client)} surface="main" />);
    await waitFor(() => expect(root().dataset.skin).toBe("pack:custom"));
    expect(root().style.getPropertyValue("--page")).toBe("");
  });
});
