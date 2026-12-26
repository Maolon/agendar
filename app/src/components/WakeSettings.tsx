import { Skeleton } from "./Skeleton";
import { useEffect, useState, type FormEvent } from "react";
import { Cpu, FolderGit2, Gauge, Plus, Power, Route, Server, Zap } from "lucide-react";
import type {
  Harness,
  ProjectSlug,
  ProjectWakeMode,
  Snapshot,
  WakeConfig,
  WakeConfigResponse,
  WakeDriver,
  WakeLimits,
  WakeProfileConfig,
} from "../api/types";
import { useClient } from "../api/store";
import { useT, type MessageKey } from "../i18n";
import { failureOf } from "../state/setup";
import { hasAutoProfile, projectWakeMode } from "../state/wake";
import { harnessLabel } from "./NowCards";
import { Group, Row, Switch } from "./SettingsParts";

const HARNESSES: Harness[] = ["claude_code", "codex", "gemini", "agy", "opencode", "cursor", "pi", "dsh", "herdr", "generic"];
const DRIVERS: WakeDriver[] = ["herdr", "cli_headless", "acpx"];
const LIMIT_KEYS: { key: keyof WakeLimits; label: MessageKey; max: number; min: number }[] = [
  { key: "debounce_s", label: "wake.set.debounce", min: 0, max: 3600 },
  { key: "cooldown_s", label: "wake.set.cooldown", min: 0, max: 86400 },
  { key: "max_concurrent_per_project", label: "wake.set.concurrent", min: 1, max: 8 },
  { key: "max_wakes_per_hour", label: "wake.set.per_hour", min: 1, max: 60 },
];
const PROFILE_ID = /^[a-z0-9][a-z0-9_-]{0,31}$/;

const MODE_BADGES: Record<Exclude<ProjectWakeMode, "disabled">, { tone: string; label: MessageKey; hint: MessageKey }> = {
  cold_and_warm: { tone: "sbadge ok", label: "wake.set.mode.cold_and_warm", hint: "wake.set.mode.cold_and_warm_hint" },
  cold_only: { tone: "sbadge ok", label: "wake.set.mode.cold_only", hint: "wake.set.mode.cold_only_hint" },
  warm_only: { tone: "sbadge wk-warm", label: "wake.set.mode.warm_only", hint: "wake.set.mode.warm_only_hint" },
  manual_only: { tone: "sbadge", label: "wake.set.mode.manual_only", hint: "wake.set.mode.manual_only_hint" },
};
const UNSAFE_LABEL = /[\p{Cc}/\\`$;|&<>"]/u;

interface ProfileDraft {
  id: string;
  label: string;
  harness: Harness;
  driver: WakeDriver;
  cwd: string;
  args: string;
  auto: boolean;
}

function draftOf(id: string, profile: WakeProfileConfig): ProfileDraft {
  return {
    id,
    label: profile.label,
    harness: profile.harness,
    driver: profile.driver,
    cwd: profile.cwd ?? "",
    args: (profile.extra_args ?? []).join("\n"),
    auto: profile.auto_wake_threads === true,
  };
}

const NEW_DRAFT: ProfileDraft = { id: "", label: "", harness: "claude_code", driver: "herdr", cwd: "", args: "", auto: false };

function sortedUnique(values: readonly string[]): string[] {
  return [...new Set(values)].sort();
}

function cleanConfig(config: WakeConfig): WakeConfig {
  const primary = sortedUnique(config.primary_for_projects ?? []);
  const auto = sortedUnique(config.auto_wake_projects ?? []).filter((slug) => primary.includes(slug));
  const profiles = Object.entries(config.profiles ?? {});
  const dispatcher =
    config.dispatcher_profile !== undefined && config.profiles?.[config.dispatcher_profile]
      ? config.dispatcher_profile
      : undefined;
  return {
    v: 1,
    enabled: config.enabled,
    ...(primary.length ? { primary_for_projects: primary } : {}),
    ...(auto.length ? { auto_wake_projects: auto } : {}),
    limits: config.limits,
    ...(profiles.length ? { profiles: Object.fromEntries(profiles) } : {}),
    ...(config.warm_wake_herdr === true ? { warm_wake_herdr: true } : {}),
    ...(dispatcher !== undefined ? { dispatcher_profile: dispatcher } : {}),
  };
}

export function WakeSettings({ snapshot }: { snapshot: Snapshot }) {
  const client = useClient();
  const t = useT();
  const [data, setData] = useState<WakeConfigResponse | null | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<{ text: string; error: boolean } | null>(null);
  const [editing, setEditing] = useState<{ original: string | null; draft: ProfileDraft } | null>(null);
  const [limits, setLimits] = useState<Record<keyof WakeLimits, string> | null>(null);

  useEffect(() => {
    let cancelled = false;
    client
      .getWakeConfig()
      .then((loaded) => {
        if (!cancelled) setData(loaded);
      })
      .catch(() => {
        if (!cancelled) setData(null);
      });
    return () => {
      cancelled = true;
    };
  }, [client]);

  if (data === undefined) {
    return (
      <Group id="settings-wake" title={t("wake.set.title")}>
        <Skeleton shape="list" label={t("wake.set.loading")} />
      </Group>
    );
  }
  if (data === null) {
    return (
      <Group id="settings-wake" title={t("wake.set.title")}>
        <p className="srow-empty" role="status" data-wake-state="unavailable">
          {t("wake.set.load_error")}
        </p>
      </Group>
    );
  }

  const config = data.config;
  const profiles = Object.entries(config.profiles ?? {});
  const primary = new Set(config.primary_for_projects ?? []);
  const auto = new Set(config.auto_wake_projects ?? []);
  const armed = new Set(data.armed_projects);
  const titles = new Map<ProjectSlug, string>();
  for (const project of Object.values(snapshot.state.projects)) {
    if (!project.summary.archived) titles.set(project.summary.slug, project.summary.title);
  }
  for (const slug of [...primary, ...auto, ...armed]) if (!titles.has(slug)) titles.set(slug, slug);
  const projects = [...titles].sort((left, right) => left[1].localeCompare(right[1]));
  const assumedLinked = new Set<ProjectSlug>([...titles.keys()]);
  const modes = data.project_modes;
  const modeOf = (slug: ProjectSlug): ProjectWakeMode =>
    modes ? (modes[slug] ?? "disabled") : projectWakeMode(config, slug, assumedLinked);
  const shownLimits = limits ?? limitText(config.limits);
  const on = config.enabled;
  const hasProfiles = profiles.length > 0;

  async function save(next: WakeConfig): Promise<boolean> {
    setBusy(true);
    setNote(null);
    try {
      const saved = await client.setWakeConfig({ config: cleanConfig(next) });
      setData(saved);
      setNote({ text: t("wake.set.saved"), error: false });
      return true;
    } catch (cause) {
      setNote({ text: failureOf(cause).message, error: true });
      return false;
    } finally {
      setBusy(false);
    }
  }

  function toggleProject(list: "primary" | "auto", slug: ProjectSlug, on: boolean): void {
    const nextPrimary = new Set(primary);
    const nextAuto = new Set(auto);
    const set = list === "primary" ? nextPrimary : nextAuto;
    if (on) set.add(slug);
    else set.delete(slug);
    if (list === "primary" && !on) nextAuto.delete(slug);
    void save({ ...config, primary_for_projects: [...nextPrimary], auto_wake_projects: [...nextAuto] });
  }

  function enableCold(slug: ProjectSlug): void {
    void save({
      ...config,
      primary_for_projects: [...primary, slug],
      auto_wake_projects: [...auto, slug],
    });
  }

  function removeProfile(id: string): void {
    const next = { ...(config.profiles ?? {}) };
    delete next[id];
    const { dispatcher_profile: dispatcher, ...rest } = config;
    void save({ ...rest, profiles: next, ...(dispatcher !== undefined && dispatcher !== id ? { dispatcher_profile: dispatcher } : {}) });
  }

  function setDispatcher(id: string): void {
    const { dispatcher_profile: _dropped, ...rest } = config;
    void save(id ? { ...rest, dispatcher_profile: id } : rest);
  }

  async function saveProfile(event: FormEvent): Promise<void> {
    event.preventDefault();
    if (!editing) return;
    const draft = editing.draft;
    const id = draft.id.trim();
    const label = draft.label.trim();
    const cwd = draft.cwd.trim();
    const problem = !PROFILE_ID.test(id)
      ? t("wake.set.bad_id")
      : id !== editing.original && config.profiles?.[id]
        ? t("wake.set.id_taken")
        : !label || [...label].length > 48 || UNSAFE_LABEL.test(label) || label.includes("..")
          ? t("wake.set.bad_label")
          : cwd && !cwd.startsWith("/") && !/^[A-Za-z]:[\\/]/.test(cwd)
            ? t("wake.set.bad_cwd")
            : null;
    if (problem) {
      setNote({ text: problem, error: true });
      return;
    }
    const before = editing.original ? config.profiles?.[editing.original] : undefined;
    const args = draft.args
      .split("\n")
      .map((arg) => arg.trim())
      .filter(Boolean);
    const profile: WakeProfileConfig = {
      label,
      harness: draft.harness,
      driver: draft.driver,
      ...(cwd ? { cwd } : {}),
      ...(before?.executable ? { executable: before.executable } : {}),
      ...(args.length ? { extra_args: args } : {}),
      ...(before?.projects?.length ? { projects: before.projects } : {}),
      ...(draft.auto ? { auto_wake_threads: true } : {}),
    };
    const next = { ...(config.profiles ?? {}) };
    if (editing.original && editing.original !== id) delete next[editing.original];
    next[id] = profile;
    const renamed = editing.original !== null && editing.original !== id && config.dispatcher_profile === editing.original;
    if (await save({ ...config, profiles: next, ...(renamed ? { dispatcher_profile: id } : {}) })) setEditing(null);
  }

  async function saveLimits(event: FormEvent): Promise<void> {
    event.preventDefault();
    const next = { ...config.limits };
    for (const { key } of LIMIT_KEYS) {
      const value = Number(shownLimits[key]);
      if (Number.isInteger(value) && value >= 0) next[key] = value;
    }
    if (await save({ ...config, limits: next })) setLimits(null);
  }

  const update = (patch: Partial<ProfileDraft>) =>
    setEditing((current) => (current ? { ...current, draft: { ...current.draft, ...patch } } : current));

  return (
    <Group id="settings-wake" title={t("wake.set.title")}>
      <Row
        icon={Power}
        label={t("wake.set.enable")}
        hint={t("wake.set.enable_hint")}
        below={
          <p className="srow-note">
            {t("wake.set.file")}: <code className="spath">{data.path}</code>
            {data.exists ? null : <span className="muted">{` · ${t("wake.set.file_missing")}`}</span>}
          </p>
        }
      >
        <Switch
          checked={config.enabled}
          label={t("wake.set.enable")}
          disabled={busy}
          onChange={(enabled) => void save({ ...config, enabled })}
        />
      </Row>

      {!config.enabled ? (
        <div className="srow2">
          <p className="srow-note" data-wake-state="off">
            {t("wake.set.off_note")}
          </p>
        </div>
      ) : null}

      {on ? (
      <Row icon={Zap} label={t("wake.set.warm_herdr")} hint={t("wake.set.warm_herdr_hint")}>
        <Switch
          checked={config.warm_wake_herdr === true}
          label={t("wake.set.warm_herdr")}
          disabled={busy}
          onChange={(warm) => void save({ ...config, warm_wake_herdr: warm })}
        />
      </Row>
      ) : null}

      {on && hasProfiles ? (
        <>
      <Row icon={Route} label={t("wake.set.dispatcher")} hint={t("wake.set.dispatcher_hint")}>
        <select
          className="sselect"
          aria-label={t("wake.set.dispatcher")}
          value={config.dispatcher_profile !== undefined && config.profiles?.[config.dispatcher_profile] ? config.dispatcher_profile : ""}
          disabled={busy || profiles.length === 0}
          onChange={(event) => setDispatcher(event.target.value)}
        >
          <option value="">{t("wake.set.dispatcher_none")}</option>
          {profiles.map(([id, profile]) => (
            <option key={id} value={id}>
              {`${profile.label} (${id})`}
            </option>
          ))}
        </select>
      </Row>

      <Row icon={FolderGit2} label={t("wake.set.projects")} hint={t("wake.set.projects_hint")}
        below={
          projects.length ? (
            <ul className="wk-projects">
              {projects.map(([slug, title]) => {
                const mode = modeOf(slug);
                const badge = mode === "disabled" ? null : MODE_BADGES[mode];
                const cold = mode === "cold_and_warm" || mode === "cold_only";
                const optedIn = primary.has(slug) && auto.has(slug);
                const canCold = hasAutoProfile(config, slug, assumedLinked);
                return (
                <li key={slug} className="wk-project" data-wake-mode={mode}>
                  <span className="wk-project-name" title={slug}>
                    {title}
                    {badge ? (
                      <span className={badge.tone} data-wake-mode={mode} title={t(badge.hint)}>
                        {t(badge.label)}
                      </span>
                    ) : null}
                  </span>
                  <label className="wk-check">
                    <input
                      type="checkbox"
                      checked={primary.has(slug)}
                      disabled={busy}
                      aria-label={`${t("wake.set.primary")} · ${title}`}
                      onChange={(event) => toggleProject("primary", slug, event.target.checked)}
                    />
                    {t("wake.set.primary")}
                  </label>
                  <label className="wk-check">
                    <input
                      type="checkbox"
                      checked={auto.has(slug)}
                      disabled={busy || !primary.has(slug)}
                      aria-label={`${t("wake.set.auto")} · ${title}`}
                      onChange={(event) => toggleProject("auto", slug, event.target.checked)}
                    />
                    {t("wake.set.auto")}
                  </label>
                  {config.enabled && !cold && (mode === "warm_only" || mode === "manual_only") ? (
                    !optedIn && canCold ? (
                      <button
                        type="button"
                        className="btn sm ghost wk-cold"
                        disabled={busy}
                        aria-label={`${t("wake.set.enable_cold")} · ${title}`}
                        title={t("wake.set.enable_cold_hint")}
                        onClick={() => enableCold(slug)}
                      >
                        {t("wake.set.enable_cold")}
                      </button>
                    ) : optedIn ? (
                      <span className="wk-mode-hint">{t("wake.set.cold_needs_profile")}</span>
                    ) : null
                  ) : null}
                </li>
                );
              })}
            </ul>
          ) : (
            <p className="srow-note">{t("wake.set.no_projects")}</p>
          )
        }
      />
        </>
      ) : null}

      {on && !hasProfiles ? (
        <div className="srow2">
          <p className="srow-note" data-wake-state="no-profile">
            {t("wake.set.need_profile")}
          </p>
        </div>
      ) : null}

      {on ? (
      <Row
        icon={Cpu}
        label={t("wake.set.profiles")}
        below={
          <>
            {profiles.length ? (
              <ul className="wk-profiles">
                {profiles.map(([id, profile]) => (
                  <li key={id} className="wk-profile" data-profile={id}>
                    <span className="wk-profile-main">
                      <strong>{profile.label}</strong>
                      <code className="spath">{id}</code>
                      {config.dispatcher_profile === id ? <span className="sbadge">{t("wake.set.dispatcher_badge")}</span> : null}
                      <span className="muted">
                        {`${harnessLabel(profile.harness)} · ${t(`wake.driver.${profile.driver}` as MessageKey)}`}
                        {profile.auto_wake_threads ? ` · ${t("wake.set.auto")}` : ""}
                      </span>
                    </span>
                    <span className="wk-profile-acts">
                      <button
                        type="button"
                        className="btn sm"
                        disabled={busy}
                        aria-label={`${t("wake.set.edit")} ${profile.label}`}
                        onClick={() => setEditing({ original: id, draft: draftOf(id, profile) })}
                      >
                        {t("wake.set.edit")}
                      </button>
                      <button
                        type="button"
                        className="btn sm ghost"
                        disabled={busy}
                        aria-label={`${t("wake.set.remove")} ${profile.label}`}
                        onClick={() => removeProfile(id)}
                      >
                        {t("wake.set.remove")}
                      </button>
                    </span>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="srow-note">{t("wake.set.no_profiles")}</p>
            )}
            {editing ? (
              <form className="wk-form" aria-label={t("wake.set.profiles")} onSubmit={(event) => void saveProfile(event)}>
                <label>
                  <span>{t("wake.set.f.id")}</span>
                  <input type="text" value={editing.draft.id} spellCheck={false} onChange={(event) => update({ id: event.target.value })} />
                </label>
                <label>
                  <span>{t("wake.set.f.label")}</span>
                  <input type="text" value={editing.draft.label} onChange={(event) => update({ label: event.target.value })} />
                </label>
                <label>
                  <span>{t("wake.set.f.harness")}</span>
                  <select value={editing.draft.harness} onChange={(event) => update({ harness: event.target.value as Harness })}>
                    {HARNESSES.map((harness) => (
                      <option key={harness} value={harness}>
                        {harnessLabel(harness)}
                      </option>
                    ))}
                  </select>
                </label>
                <label>
                  <span>{t("wake.set.f.driver")}</span>
                  <select value={editing.draft.driver} onChange={(event) => update({ driver: event.target.value as WakeDriver })}>
                    {DRIVERS.map((driver) => (
                      <option key={driver} value={driver}>
                        {t(`wake.driver.${driver}` as MessageKey)}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="wk-wide">
                  <span>{t("wake.set.f.cwd")}</span>
                  <input type="text" value={editing.draft.cwd} spellCheck={false} onChange={(event) => update({ cwd: event.target.value })} />
                </label>
                <label className="wk-wide">
                  <span>{t("wake.set.f.args")}</span>
                  <textarea rows={2} value={editing.draft.args} spellCheck={false} onChange={(event) => update({ args: event.target.value })} />
                </label>
                <label className="wk-check wk-wide">
                  <input type="checkbox" checked={editing.draft.auto} onChange={(event) => update({ auto: event.target.checked })} />
                  {t("wake.set.f.auto")}
                </label>
                <span className="wk-form-acts wk-wide">
                  <button type="submit" className="btn sm primary" disabled={busy}>
                    {t("wake.set.save")}
                  </button>
                  <button type="button" className="btn sm ghost" onClick={() => setEditing(null)}>
                    {t("wake.set.cancel")}
                  </button>
                </span>
              </form>
            ) : null}
          </>
        }
      >
        {editing ? null : (
          <button type="button" className="btn sm" disabled={busy} onClick={() => setEditing({ original: null, draft: { ...NEW_DRAFT } })}>
            <Plus size={14} aria-hidden="true" />
            {t("wake.set.add")}
          </button>
        )}
      </Row>
      ) : null}

      {on ? (
      <Row
        icon={Gauge}
        label={t("wake.set.limits")}
        hint={t("wake.set.limits_hint")}
        below={
          <form className="wk-form wk-limits" aria-label={t("wake.set.limits")} onSubmit={(event) => void saveLimits(event)}>
            {LIMIT_KEYS.map(({ key, label, min, max }) => (
              <label key={key}>
                <span>{t(label)}</span>
                <input
                  type="number"
                  min={min}
                  max={max}
                  step={1}
                  value={shownLimits[key]}
                  onChange={(event) => setLimits({ ...shownLimits, [key]: event.target.value })}
                />
              </label>
            ))}
            <span className="wk-form-acts wk-wide">
              <button type="submit" className="btn sm" disabled={busy || limits === null}>
                {t("wake.set.save_limits")}
              </button>
            </span>
          </form>
        }
      />
      ) : null}

      {on || data.children.length ? (
      <Row
        icon={Server}
        label={t("wake.set.children")}
        below={
          data.children.length ? (
            <ul className="wk-children">
              {data.children.map((child) => (
                <li key={`${child.wake}:${child.pid}`} className="mono">
                  {t("wake.set.child", { project: child.project, profile: child.profile, pid: child.pid })}
                </li>
              ))}
            </ul>
          ) : (
            <p className="srow-note">{t("wake.set.no_children")}</p>
          )
        }
      />
      ) : null}

      {note ? (
        <div className="srow2">
          <p className={note.error ? "srow-note err" : "srow-note"} role={note.error ? "alert" : "status"}>
            {note.text}
          </p>
        </div>
      ) : null}
    </Group>
  );
}

function limitText(limits: WakeLimits): Record<keyof WakeLimits, string> {
  return {
    debounce_s: String(limits.debounce_s),
    cooldown_s: String(limits.cooldown_s),
    max_concurrent_per_project: String(limits.max_concurrent_per_project),
    max_wakes_per_hour: String(limits.max_wakes_per_hour),
  };
}
