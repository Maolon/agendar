import { useEffect, useRef, useState } from "react";
import { Package, Plug, RefreshCw } from "lucide-react";
import { useClient } from "../api/store";
import { failureOf } from "../state/setup";
import type { ListStandalonePluginsData, StandalonePluginPack, ThemePack } from "../api/types";
import { useT } from "../i18n";
import { Group, Row } from "./SettingsParts";

function clearRetiredFlags(data: ListStandalonePluginsData) {
  for (const digest of data.retired_digests ?? []) {
    window.localStorage.removeItem(`agendar.plugin-hang.v1:${digest}`);
  }
}

export function StandalonePluginSettings() {
  const client = useClient();
  const t = useT();
  const [data, setData] = useState<ListStandalonePluginsData | null>(null);
  const [themes, setThemes] = useState<ThemePack[]>([]);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const live = useRef(true);

  async function reload() {
    setLoading(true);
    setProblem(null);
    try {
      const [plugins, packs] = await Promise.all([
        client.listStandalonePlugins(),
        client.listThemePacks(),
      ]);
      if (!live.current) return;
      clearRetiredFlags(plugins);
      setData(plugins);
      setThemes(packs);
      window.dispatchEvent(new CustomEvent("agendar:themes-reloaded", { detail: packs }));
    } catch (cause) {
      if (live.current) setProblem(failureOf(cause).message);
    } finally {
      if (live.current) setLoading(false);
    }
  }

  useEffect(() => {
    live.current = true;
    void reload();
    return () => { live.current = false; };
  }, [client]);

  async function refreshThemes() {
    const packs = await client.listThemePacks();
    if (!live.current) return;
    setThemes(packs);
    window.dispatchEvent(new CustomEvent("agendar:themes-reloaded", { detail: packs }));
  }

  async function attach(theme: string, plugin: string | null) {
    setBusy(theme);
    setProblem(null);
    try {
      const next = await client.setPluginAttachment({ theme, slot: "studio.actors", plugin });
      if (!live.current) return;
      setData(next);
      await refreshThemes();
    } catch (cause) {
      if (live.current) setProblem(failureOf(cause).message);
    } finally {
      if (live.current) setBusy(null);
    }
  }

  async function remove(pack: StandalonePluginPack) {
    setBusy(pack.slug);
    setProblem(null);
    try {
      const next = await client.removeStandalonePlugin({ slug: pack.slug });
      if (!live.current) return;
      const digests = new Set<string>();
      if (pack.plugin) digests.add(pack.plugin.digest);
      for (const theme of themes) {
        for (const selection of theme.resolved_plugins ?? []) {
          if (selection.pack_slug === pack.slug && selection.plugin) digests.add(selection.plugin.digest);
        }
      }
      for (const digest of digests) window.localStorage.removeItem(`agendar.plugin-hang.v1:${digest}`);
      setData(next);
      setRemoving(null);
      await refreshThemes();
    } catch (cause) {
      if (live.current) setProblem(failureOf(cause).message);
    } finally {
      if (live.current) setBusy(null);
    }
  }

  const packs = data?.packs ?? [];
  const attachments = data?.attachments ?? [];
  return (
    <Group
      id="settings-agent-plugins"
      title={t("plugins.title")}
      aside={(
        <button type="button" className="btn sm" disabled={loading || busy !== null} onClick={() => void reload()}>
          <RefreshCw size={14} aria-hidden="true" />
          {loading ? t("skin.reloading") : t("plugins.reload")}
        </button>
      )}
    >
      {problem ? <p className="srow-note err" role="alert">{problem}</p> : null}
      {themes.map((theme) => {
        const selected = attachments.find((item) => item.theme === theme.slug && item.slot === "studio.actors")?.plugin ?? "";
        return (
          <Row
            key={theme.slug}
            icon={Plug}
            label={theme.name}
            below={theme.plugin_errors.length > 0 ? (
              <ul className="studio-pack-row__errors">
                {theme.plugin_errors.map((error, index) => <li key={`${error.code}:${index}`}>{error.message}</li>)}
              </ul>
            ) : undefined}
          >
            <select
              className="sselect"
              aria-label={t("plugins.attach_for", { name: theme.name })}
              value={selected}
              disabled={busy !== null || loading}
              onChange={(event) => void attach(theme.slug, event.target.value || null)}
            >
              <option value="">{t("plugins.none")}</option>
              {packs.flatMap((pack) => {
                const plugin = pack.plugin;
                if (!plugin) return [];
                return [(
                  <option key={pack.slug} value={plugin.id} disabled={!plugin.runnable}>
                    {plugin.name ?? plugin.id}{plugin.runnable ? "" : ` · ${t("plugins.unavailable")}`}
                  </option>
                )];
              })}
            </select>
          </Row>
        );
      })}
      {packs.length === 0 && data ? <p className="srow-empty">{t("plugins.empty")}</p> : null}
      {packs.map((pack) => {
        const name = pack.plugin?.name ?? pack.plugin?.id ?? pack.slug;
        const confirming = removing === pack.slug;
        return (
          <Row
            key={pack.slug}
            icon={Package}
            label={name}
            hint={pack.plugin ? `${pack.plugin.version} · ${pack.slug}` : t("plugins.unavailable")}
            below={confirming ? (
              <div className="srow-confirm" role="group" aria-label={t("plugins.remove_confirm", { name })}>
                <span>{t("plugins.remove_confirm", { name })}</span>
                <button type="button" className="btn sm danger" disabled={busy !== null} onClick={() => void remove(pack)}>
                  {t("action.remove")}
                </button>
                <button type="button" className="btn sm" disabled={busy !== null} onClick={() => setRemoving(null)}>
                  {t("action.cancel")}
                </button>
              </div>
            ) : undefined}
          >
            <button
              type="button"
              className="btn sm"
              aria-label={t("plugins.remove_named", { name })}
              disabled={busy !== null}
              onClick={() => setRemoving(pack.slug)}
            >
              {t("action.remove")}
            </button>
          </Row>
        );
      })}
    </Group>
  );
}
