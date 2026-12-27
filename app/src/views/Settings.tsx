import { Skeleton } from "../components/Skeleton";
import { crossfade } from "../motion/crossfade";
import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import {
  Bell,
  BookOpen,
  Bot,
  Check,
  Clock,
  Copy,
  Database,
  Eye,
  FolderGit2,
  HardDrive,
  Info,
  Languages,
  LayoutPanelTop,
  LayoutTemplate,
  Monitor,
  Palette,
  Package,
  Plug,
  RefreshCw,
  Send,
  ShieldCheck,
  SlidersHorizontal,
  Sparkles,
  SunMoon,
  Terminal,
  TriangleAlert,
  Volume2,
  type LucideIcon,
} from "lucide-react";
import { errorCode } from "../api/client";
import { formatAgo, formatBytes, newRequestId } from "../api/format";
import { expectedFields, projectFields, projectPatch } from "../state/agenda";
import { useClient } from "../api/store";
import { useSlidingIndicator, ViewStage } from "../motion";
import {
  SkillInstallButton,
  SkillNote,
  StatusBadge as Badge,
  useSkillStatus,
} from "../components/SkillControl";
import type {
  Binding,
  LayoutMode,
  LocalConfig,
  Preferences,
  SetupLocation,
  SkinId,
  Snapshot,
  StudioMode,
  StudioPackId,
  ThemePack,
  StorageUsage,
  Theme,
  UnlinkRepoData,
  UsageNumbers,
  UpdateStatus,
} from "../api/types";
import { harnessLabel } from "../components/NowCards";
import { LANGUAGE_NAMES, LANGUAGE_OPTIONS, detectLanguage, systemLanguages, useT, type Translate } from "../i18n";
import type { MessageKey } from "../i18n/messages";
import { failureOf, useInstallTool, vaultPathProblem, type ToolConnection } from "../state/setup";
import { Group, ICON_SIZE, Row, Switch } from "../components/SettingsParts";
import { StandalonePluginSettings } from "../components/StandalonePluginSettings";
import { WakeSettings } from "../components/WakeSettings";
import { applySkinToDocument, BUILT_IN_SKINS, isPackSkin } from "../state/themes";
import { resolveStudioPack, studioPacks } from "../studio/packs";
import { isImageDataUrl } from "../studio/sprites";
import "../styles/studio-shell.css";

export type SettingsTab = "general" | "agents" | "notifications" | "storage" | "about";

export interface SettingsProps {
  themePacks?: ThemePack[] | null;
  snapshot: Snapshot;
  onPreferences: (preferences: Preferences) => void;
  onRefresh: () => void;
  initialTab?: SettingsTab;
}

const TABS: { id: SettingsTab; icon: LucideIcon; label: MessageKey }[] = [
  { id: "general", icon: SlidersHorizontal, label: "tab.general" },
  { id: "agents", icon: Bot, label: "tab.agents" },
  { id: "notifications", icon: Bell, label: "tab.notifications" },
  { id: "storage", icon: HardDrive, label: "tab.storage" },
  { id: "about", icon: Info, label: "tab.about" },
];

const THEMES: { value: Theme; label: MessageKey }[] = [
  { value: "system", label: "theme.system" },
  { value: "light", label: "theme.light" },
  { value: "dark", label: "theme.dark" },
];

const STUDIO_MODES: { value: StudioMode; label: MessageKey }[] = [
  { value: "off", label: "studio.mode.off" },
  { value: "strip", label: "studio.mode.strip" },
  { value: "room", label: "studio.mode.room" },
];

type PreferencePatch = {
  layout?: LayoutMode;
  theme?: Theme;
  skin?: SkinId;
  studio_mode?: StudioMode;
  studio_pack?: StudioPackId;
  motion?: boolean;
  notifications?: boolean;
  language?: NonNullable<Preferences["language"]>;
  update_check?: boolean;
  notification_sound?: boolean;
};

function useReducedMotion(): boolean {
  const query = "(prefers-reduced-motion: reduce)";
  const [reduced, setReduced] = useState(
    () => typeof window !== "undefined" && window.matchMedia?.(query).matches === true,
  );
  useEffect(() => {
    const list = window.matchMedia?.(query);
    if (!list) return;
    const update = () => setReduced(list.matches);
    list.addEventListener?.("change", update);
    return () => list.removeEventListener?.("change", update);
  }, []);
  return reduced;
}

function Path({ value, empty }: { value?: string | null | undefined; empty: string }) {
  return value ? <code className="spath">{value}</code> : <span className="muted">{empty}</span>;
}

function CopyButton({ text }: { text: string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className="btn sm"
      onClick={() => {
        void navigator.clipboard?.writeText(text).then(() => setCopied(true));
      }}
    >
      {copied ? <Check size={14} aria-hidden="true" /> : <Copy size={14} aria-hidden="true" />}
      {copied ? t("action.copied") : t("action.copy")}
    </button>
  );
}

export function Settings({ snapshot, onPreferences, onRefresh, themePacks = null, initialTab = "general" }: SettingsProps) {
  const client = useClient();
  const t = useT();
  const preferences = snapshot.preferences;
  const [tab, setTab] = useState<SettingsTab>(initialTab);
  const [saving, setSaving] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const tabRefs = useRef<Record<string, HTMLButtonElement | null>>({});
  const tabBar = useRef<HTMLDivElement | null>(null);
  const tabThumb = useSlidingIndicator({ containerRef: tabBar, activeKey: tab });

  async function save(patch: PreferencePatch): Promise<void> {
    if (saving) return;
    setSaving(true);
    setProblem(null);
    try {
      const data = await client.setPreferences({
        request_id: newRequestId(),
        expected_revision: preferences.revision,
        ...patch,
      });
      onPreferences(data.preferences);
    } catch (cause) {
      setProblem(failureOf(cause).message);
      onRefresh();
    } finally {
      setSaving(false);
    }
  }

  function onTabKey(event: KeyboardEvent<HTMLDivElement>): void {
    const index = TABS.findIndex((item) => item.id === tab);
    const step = event.key === "ArrowRight" ? 1 : event.key === "ArrowLeft" ? -1 : 0;
    if (!step) return;
    event.preventDefault();
    const next = TABS[(index + step + TABS.length) % TABS.length]!;
    crossfade("settings", () => setTab(next.id));
    tabRefs.current[next.id]?.focus();
  }

  return (
    <div className="view settings">
      <div className="phead">
        <h2>{t("settings.title")}</h2>
      </div>

      <div className="stabs m-slider-track" role="tablist" aria-label={t("settings.title")} onKeyDown={onTabKey} ref={tabBar}>
        {TABS.map(({ id, icon: Glyph, label }) => (
          <button
            key={id}
            type="button"
            role="tab"
            id={`stab-${id}`}
            aria-selected={tab === id}
            aria-controls={`spanel-${id}`}
            tabIndex={tab === id ? 0 : -1}
            className="stab"
            ref={(node) => {
              tabRefs.current[id] = node;
            }}
            onClick={() => id !== tab && crossfade("settings", () => setTab(id))}
          >
            <Glyph size={17} strokeWidth={1.9} aria-hidden="true" />
            <span>{t(label)}</span>
          </button>
        ))}
        <span ref={tabThumb} className="m-slider-thumb" aria-hidden="true" />
      </div>

      {problem ? (
        <div className="alert" role="alert">
          <TriangleAlert size={ICON_SIZE} aria-hidden="true" />
          <div className="body">
            <span>{problem}</span>
          </div>
        </div>
      ) : null}

      <ViewStage transitionKey={tab} kind="tab" className="tab-stage">
      <div role="tabpanel" id={`spanel-${tab}`} aria-labelledby={`stab-${tab}`} className="spanel">
        {tab === "general" ? <GeneralTab preferences={preferences} themePacks={themePacks} saving={saving} save={save} /> : null}
        {tab === "agents" ? <AgentsTab snapshot={snapshot} /> : null}
        {tab === "notifications" ? (
          <NotificationsTab snapshot={snapshot} saving={saving} save={save} />
        ) : null}
        {tab === "storage" ? <StorageTab snapshot={snapshot} onRefresh={onRefresh} /> : null}
        {tab === "about" ? (
          <AboutTab snapshot={snapshot} saving={saving} save={save} onRefresh={onRefresh} />
        ) : null}
      </div>
      </ViewStage>
    </div>
  );
}

function GeneralTab({
  preferences,
  themePacks,
  saving,
  save,
}: {
  preferences: Preferences;
  themePacks: ThemePack[] | null;
  saving: boolean;
  save: (patch: PreferencePatch) => Promise<void>;
}) {
  const t = useT();
  const reduced = useReducedMotion();
  const detected = LANGUAGE_NAMES[detectLanguage(systemLanguages())];
  const language = preferences.language ?? "auto";
  const [reread, setReread] = useState<ThemePack[] | null>(null);
  const packs = reread ?? themePacks;
  useEffect(() => setReread(null), [themePacks]);
  useEffect(() => {
    const onReload = (event: Event) => setReread((event as CustomEvent<ThemePack[]>).detail);
    window.addEventListener("agendar:themes-reloaded", onReload);
    return () => window.removeEventListener("agendar:themes-reloaded", onReload);
  }, []);
  const layouts = studioPacks(packs);
  const active = preferences.layout === "studio" ? resolveStudioPack(preferences.studio_pack, packs) : null;
  return (
    <>
      <Group id="settings-language" title={t("general.language")}>
        <Row
          icon={Languages}
          label={t("general.language.display")}
          hint={t("general.language.detected", { name: detected })}
        >
          <select
            className="sselect"
            aria-label={t("general.language")}
            value={language}
            disabled={saving}
            onChange={(event) => void save({ language: event.target.value as PreferencePatch["language"] })}
          >
            {LANGUAGE_OPTIONS.map((option) => (
              <option key={option} value={option}>
                {option === "auto" ? t("general.language.auto") : LANGUAGE_NAMES[option]}
              </option>
            ))}
          </select>
        </Row>
      </Group>
      <Group id="settings-appearance" title={t("general.appearance")}>
        <Row icon={SunMoon} label={t("general.theme")}>
          <div className="seg" role="radiogroup" aria-label={t("general.theme")}>
            {THEMES.map((theme) => (
              <label key={theme.value} className="seg-opt" data-checked={preferences.theme === theme.value}>
                <input
                  type="radio"
                  name="settings-theme"
                  value={theme.value}
                  checked={preferences.theme === theme.value}
                  disabled={saving}
                  onChange={() => void save({ theme: theme.value })}
                />
                {t(theme.label)}
              </label>
            ))}
          </div>
        </Row>
        <Row
          icon={Sparkles}
          label={t("general.motion")}
          hint={reduced ? t("general.motion.reduced") : t("general.motion.hint")}
        >
          <Switch
            checked={preferences.motion}
            label={t("general.motion")}
            disabled={saving}
            onChange={(motion) => void save({ motion })}
          />
        </Row>
        {layouts.length > 0 ? <LayoutRow layouts={layouts} active={active} saving={saving} save={save} /> : null}
        {active ? null : <SkinRow preferences={preferences} saving={saving} save={save} />}
        {layouts.length === 0 || active ? null : (
        <Row icon={LayoutPanelTop} label={t("studio.title")} hint={t("studio.hint")}>
          <div className="seg" role="radiogroup" aria-label={t("studio.title")}>
            {STUDIO_MODES.map((mode) => {
              const checked = (preferences.studio_mode ?? "off") === mode.value;
              return (
                <label key={mode.value} className="seg-opt" data-checked={checked}>
                  <input
                    type="radio"
                    name="settings-studio-mode"
                    value={mode.value}
                    checked={checked}
                    disabled={saving}
                    onChange={() => void save({ studio_mode: mode.value })}
                  />
                  {t(mode.label)}
                </label>
              );
            })}
          </div>
        </Row>
        )}
      </Group>
      {active ? <StandalonePluginSettings /> : null}
    </>
  );
}

function usePackReload() {
  const client = useClient();
  const [packs, setPacks] = useState<ThemePack[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [failed, setFailed] = useState(false);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  const reload = useCallback(async (): Promise<void> => {
    setLoading(true);
    setFailed(false);
    try {
      const next = await client.listThemePacks();
      if (live.current) {
        setPacks(next);
        window.dispatchEvent(new CustomEvent("agendar:themes-reloaded", { detail: next }));
      }
    } catch {
      if (live.current) setFailed(true);
    } finally {
      if (live.current) setLoading(false);
    }
  }, [client]);
  return { packs, loading, failed, reload };
}

function ReloadPacksButton({ loading, reload }: { loading: boolean; reload: () => Promise<void> }) {
  const t = useT();
  return (
    <button type="button" className="btn sm" disabled={loading} onClick={() => void reload()}>
      <RefreshCw size={14} aria-hidden="true" />
      {loading ? t("skin.reloading") : t("skin.reload_packs")}
    </button>
  );
}

function LayoutCard({
  name,
  hint,
  checked,
  saving,
  onPick,
  children,
}: {
  name: string;
  hint: string | undefined;
  checked: boolean;
  saving: boolean;
  onPick: () => void;
  children: ReactNode;
}) {
  return (
    <label className="layout-card" data-checked={checked}>
      <input type="radio" name="settings-layout" aria-label={name} checked={checked} disabled={saving} onChange={onPick} />
      {children}
      <span className="layout-card__text">
        <span className="layout-card__name">{name}</span>
        {hint ? <span className="layout-card__hint">{hint}</span> : null}
      </span>
    </label>
  );
}

function LayoutRow({
  layouts,
  active,
  saving,
  save,
}: {
  layouts: ThemePack[];
  active: ThemePack | null;
  saving: boolean;
  save: (patch: PreferencePatch) => Promise<void>;
}) {
  const t = useT();
  const { loading, failed, reload } = usePackReload();
  const broken = layouts.filter((pack) => (pack.layout_errors ?? []).length > 0);
  return (
    <Row
      icon={LayoutTemplate}
      label={t("layout.label")}
      hint={failed ? t("skin.packs_error") : undefined}
      below={
        <>
          <div className="layout-cards" role="radiogroup" aria-label={t("layout.label")}>
            <LayoutCard
              name={t("layout.standard")}
              hint={t("layout.standard.hint")}
              checked={active === null}
              saving={saving}
              onPick={() => void save({ layout: "standard" })}
            >
              <span className="layout-mini layout-mini--standard" aria-hidden="true">
                <span className="layout-mini__side" />
                <span className="layout-mini__list">
                  <i />
                  <i />
                  <i />
                </span>
              </span>
            </LayoutCard>
            {layouts.map((pack) => {
              const preview = [pack.room?.background_light, pack.room?.background].find((url) => url && isImageDataUrl(url));
              return (
                <LayoutCard
                  key={pack.id}
                  name={pack.name}
                  hint={pack.description}
                  checked={active?.id === pack.id}
                  saving={saving}
                  onPick={() => void save({ layout: "studio", studio_pack: pack.id })}
                >
                  <span className="layout-mini layout-mini--pack" aria-hidden="true">
                    {preview ? <img src={preview} alt="" /> : <LayoutPanelTop size={22} />}
                  </span>
                </LayoutCard>
              );
            })}
          </div>
          {broken.length > 0 ? (
            <ul className="layout-errors" data-testid="layout-errors">
              {broken.flatMap((pack) => [
                <li key={`${pack.id}:head`}>{t("studio_pack.errors", { name: pack.name })}</li>,
                ...(pack.layout_errors ?? []).map((error, i) => <li key={`${pack.id}:${i}`}>{error}</li>),
              ])}
            </ul>
          ) : null}
        </>
      }
    >
      {active ? <ReloadPacksButton loading={loading} reload={reload} /> : null}
    </Row>
  );
}

function SkinRow({
  preferences,
  saving,
  save,
}: {
  preferences: Preferences;
  saving: boolean;
  save: (patch: PreferencePatch) => Promise<void>;
}) {
  const t = useT();
  const skin: SkinId = preferences.skin ?? "calm";
  const { packs, loading, failed, reload } = usePackReload();

  useEffect(() => void reload(), [reload]);

  useEffect(() => {
    if (packs === null || !isPackSkin(skin)) return;
    applySkinToDocument(document.documentElement, skin, packs);
  }, [skin, packs]);

  const list = packs ?? [];
  const unlisted = isPackSkin(skin) && !list.some((pack) => pack.id === skin);
  const hint = failed
    ? t("skin.packs_error")
    : packs === null
      ? t("skin.hint")
      : list.length === 0
        ? t("skin.packs_empty")
        : t("skin.packs_count", { count: list.length });

  return (
    <Row icon={Palette} label={t("skin.label")} hint={hint}>
      <select
        className="sselect"
        aria-label={t("skin.label")}
        value={skin}
        disabled={saving}
        onChange={(event) => void save({ skin: event.target.value as SkinId })}
      >
        {BUILT_IN_SKINS.map((option) => (
          <option key={option.id} value={option.id}>
            {t(option.label)}
          </option>
        ))}
        {list.length > 0 || unlisted ? (
          <optgroup label={t("skin.packs")}>
            {list.map((pack) => (
              <option key={pack.id} value={pack.id}>
                {pack.name}
              </option>
            ))}
            {unlisted ? (
              <option value={skin}>
                {packs === null ? skin.slice("pack:".length) : t("skin.missing", { name: skin.slice("pack:".length) })}
              </option>
            ) : null}
          </optgroup>
        ) : null}
      </select>
      <ReloadPacksButton loading={loading} reload={reload} />
    </Row>
  );
}

const SEEN_DAYS = 7;

function connectedBySkill(binding: Binding, now: number): boolean {
  if (binding.state !== "not_bound" || !binding.last_seen) return false;
  const seen = Date.parse(binding.last_seen);
  return !Number.isNaN(seen) && now - seen <= SEEN_DAYS * 24 * 60 * 60 * 1000;
}

function bindingTone(binding: Binding): "ok" | "warn" | "err" | "muted" {
  if (!binding.found && binding.state !== "bound") return "muted";
  return binding.state === "bound" ? "ok" : binding.state === "stale" ? "warn" : binding.state === "unreadable" ? "err" : "muted";
}

function bindingLabel(binding: Binding): MessageKey {
  if (!binding.found && (binding.state === "unreadable" || binding.state === "stale")) return "harness.not_found";
  return `state.${binding.state}` as MessageKey;
}

function AgentsTab({ snapshot }: { snapshot: Snapshot }) {
  const client = useClient();
  const t = useT();
  const [bindings, setBindings] = useState<Binding[] | null | undefined>(undefined);
  const [busy, setBusy] = useState<string | null>(null);
  const [notes, setNotes] = useState<Record<string, { text: string; error: boolean }>>({});
  const cli = useInstallTool(client, "path_link", true);
  const observe = useInstallTool(client, "observe_hooks", true);

  useEffect(() => {
    let cancelled = false;
    client
      .getBindings()
      .then((data) => {
        if (!cancelled) setBindings(data.bindings);
      })
      .catch(() => {
        if (!cancelled) setBindings(null);
      });
    return () => {
      cancelled = true;
    };
  }, [client]);

  function nextNote(harness: Binding["harness"], bound: boolean): string {
    return harness === "codex" && bound ? t("agents.next.codex") : t("agents.next.restart", { name: harnessLabel(harness) });
  }

  async function act(binding: Binding, action: "bind" | "unbind"): Promise<void> {
    setBusy(binding.harness);
    try {
      const data = await client.setBinding({ harness: binding.harness, action });
      setBindings((current) => {
        if (!current) return current;
        if (binding.harness === "gemini" && data.binding.state === "not_bound") {
          return current.filter((item) => item.harness !== "gemini");
        }
        return current.map((item) => (item.harness === binding.harness ? data.binding : item));
      });
      setNotes((current) => ({
        ...current,
        [binding.harness]: { text: nextNote(binding.harness, action === "bind"), error: false },
      }));
    } catch (cause) {
      setNotes((current) => ({ ...current, [binding.harness]: { text: failureOf(cause).message, error: true } }));
    } finally {
      setBusy(null);
    }
  }

  async function connectAll(): Promise<void> {
    setBusy("all");
    try {
      const data = await client.bindAll();
      setBindings(data.bindings);
      const next: Record<string, { text: string; error: boolean }> = {};
      for (const row of data.results) {
        if (row.result === "bound") next[row.harness] = { text: nextNote(row.harness, true), error: false };
        if (row.result === "other_agendar") next[row.harness] = { text: t("agents.other_agendar"), error: false };
        if (row.result === "failed") next[row.harness] = { text: row.next_step ?? "", error: true };
      }
      setNotes((current) => ({ ...current, ...next }));
    } catch (cause) {
      setNotes((current) => ({ ...current, all: { text: failureOf(cause).message, error: true } }));
    } finally {
      setBusy(null);
    }
  }

  const canConnectAll = bindings?.some((binding) => binding.found && binding.state === "not_bound") ?? false;

  return (
    <>
      <Group
        id="settings-connections"
        title={t("agents.connections")}
        aside={
          <>
            <span className="ghint">{t("agents.connections.hint")}</span>
            {canConnectAll ? (
              <button type="button" className="btn sm" disabled={busy !== null} onClick={() => void connectAll()}>
                {t("action.connect_all")}
              </button>
            ) : null}
          </>
        }
      >
        {notes.all ? (
          <p className="srow-note err" role="alert">
            {notes.all.text}
          </p>
        ) : null}
        {bindings === undefined ? (
          <Skeleton shape="list" label={t("agents.loading")} />
        ) : bindings === null ? (
          <p className="srow-empty" role="alert">
            {t("agents.load_error")}
          </p>
        ) : (
          bindings.map((binding) => {
            const name = harnessLabel(binding.harness);
            const note = notes[binding.harness];
            const kind = t(`kind.${binding.kind}` as MessageKey);
            const now = Date.now();
            const bySkill = connectedBySkill(binding, now);
            const connectLabel = bySkill
              ? t(binding.kind === "mcp" ? "action.add_mcp" : "action.add_hooks")
              : binding.state === "stale"
                ? t("action.reconnect")
                : t("action.connect");
            return (
              <Row
                key={binding.harness}
                icon={binding.kind === "hooks" ? Plug : binding.kind === "mcp" ? Package : Terminal}
                label={
                  <>
                    {name}
                    <span className="skind">{kind}</span>
                  </>
                }
                hint={binding.found || binding.harness === "gemini" ? <Path value={binding.path} empty="" /> : t("harness.not_found")}
                below={
                  note ? (
                    <p className={`srow-note${note.error ? " err" : ""}`} role={note.error ? "alert" : "status"}>
                      {note.text}
                    </p>
                  ) : binding.state === "manual" && binding.detail ? (
                    <div className="srow-copy">
                      <code className="spath">{binding.detail}</code>
                      <CopyButton text={binding.detail} />
                    </div>
                  ) : bySkill ? (
                    <p className="srow-note" role="status">
                      {t("agents.via_skill", { ago: formatAgo(binding.last_seen, new Date(now).toISOString()) })}
                    </p>
                  ) : null
                }
              >
                <Badge tone={bySkill ? "ok" : bindingTone(binding)}>
                  {bySkill ? t("state.bound") : t(bindingLabel(binding))}
                </Badge>
                {binding.harness === "gemini" ? (
                  binding.state === "bound" || binding.state === "stale" ? (
                    <button
                      type="button"
                      className="btn sm ghost"
                      aria-label={`${t("action.remove")} ${name}`}
                      disabled={busy !== null}
                      onClick={() => void act(binding, "unbind")}
                    >
                      {t("action.remove")}
                    </button>
                  ) : null
                ) : (
                  <>
                    {binding.state === "bound" && binding.older_path ? (
                      <button
                        type="button"
                        className="btn sm ghost"
                        aria-label={`${t("action.update_path")} ${name}`}
                        disabled={busy !== null}
                        onClick={() => void act(binding, "bind")}
                      >
                        {t("action.update_path")}
                      </button>
                    ) : null}
                    {binding.state === "bound" ? (
                      <button
                        type="button"
                        className="btn sm ghost"
                        aria-label={`${t("action.disconnect")} ${name}`}
                        disabled={busy !== null}
                        onClick={() => void act(binding, "unbind")}
                      >
                        {t("action.disconnect")}
                      </button>
                    ) : binding.state === "not_bound" || binding.state === "stale" ? (
                      <button
                        type="button"
                        className={bySkill ? "btn sm ghost" : "btn sm"}
                        aria-label={`${connectLabel} ${name}`}
                        disabled={busy !== null || !binding.found}
                        onClick={() => void act(binding, "bind")}
                      >
                        {connectLabel}
                      </button>
                    ) : null}
                  </>
                )}
              </Row>
            );
          })
        )}
      </Group>

      <Group id="settings-tools" title={t("agents.tools")}>
        <InstallRow
          icon={Terminal}
          label={t("agents.cli")}
          hint={t("agents.cli.hint")}
          tool={cli}
          on={t("agents.cli.installed")}
          off={t("agents.cli.missing")}
          action={t("action.install")}
          confirm={(path) => t("agents.cli.confirm", { path })}
        />
        <SkillRow />
        <InstallRow
          icon={Eye}
          label={t("agents.observe")}
          hint={t("agents.observe.hint")}
          tool={observe}
          on={t("agents.observe.on")}
          off={t("agents.observe.off")}
          action={t("action.turn_on")}
          confirm={(path) => t("agents.observe.confirm", { path })}
        />
      </Group>

      <WakeSettings snapshot={snapshot} />
    </>
  );
}

function InstallRow({
  icon,
  label,
  hint,
  tool,
  on,
  off,
  action,
  confirm,
}: {
  icon: LucideIcon;
  label: string;
  hint: string;
  tool: ToolConnection;
  on: string;
  off: string;
  action: string;
  confirm: (path: string) => string;
}) {
  const t = useT();
  const plan = tool.plan.status === "ready" ? tool.plan.value : undefined;
  const installed = tool.detection === "detected" || tool.detection === "connected";
  const unknown = tool.detection === "unverified";
  const target = plan?.destination ?? plan?.settings_path ?? "";
  return (
    <Row
      icon={icon}
      label={label}
      hint={hint}
      below={
        tool.checked && !installed && plan ? (
          <div className="srow-confirm">
            <span>{confirm(target)}</span>
            <button type="button" className="btn sm ghost" onClick={() => tool.setChecked(false)}>
              {t("action.cancel")}
            </button>
            <button
              type="button"
              className="btn sm primary"
              disabled={!tool.canInstall}
              onClick={() => void tool.install()}
            >
              {action}
            </button>
          </div>
        ) : tool.action.status === "error" ? (
          <p className="srow-note err" role="alert">
            {tool.action.message}
          </p>
        ) : null
      }
    >
      <Badge tone={installed ? "ok" : "muted"}>
        {installed ? on : unknown ? t("agents.cli.unknown") : off}
      </Badge>
      {!installed && !unknown && !tool.checked ? (
        <button type="button" className="btn sm" aria-label={`${action} ${label}`} onClick={() => tool.setChecked(true)}>
          {action}
        </button>
      ) : null}
    </Row>
  );
}

function SkillRow() {
  const client = useClient();
  const t = useT();
  const skill = useSkillStatus(client);
  return (
    <Row
      icon={BookOpen}
      label={t("agents.skill")}
      hint={t("agents.skill.hint")}
      below={<SkillNote skill={skill} />}
    >
      {skill.badge ? <Badge tone={skill.tone}>{skill.badge}</Badge> : null}
      <SkillInstallButton skill={skill} />
    </Row>
  );
}

const ON_MAC = typeof navigator !== "undefined" && /Mac/.test(navigator.userAgent);

function NotificationsTab({
  snapshot,
  saving,
  save,
}: {
  snapshot: Snapshot;
  saving: boolean;
  save: (patch: PreferencePatch) => Promise<void>;
}) {
  const client = useClient();
  const t = useT();
  const local = snapshot.local;
  const where = ON_MAC ? t("notifications.where.mac") : t("notifications.where.other");
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<string | null>(null);
  async function sendTest(): Promise<void> {
    setBusy(true);
    try {
      const sent = await client.testNotice();
      setResult(
        sent.sent
          ? t("notifications.test.sent", { where })
          : t("notifications.test.failed", { reason: sent.error ?? "—" }),
      );
    } catch {
      setResult(t("notifications.test.unreachable"));
    } finally {
      setBusy(false);
    }
  }
  const permission =
    local.notifications === "granted"
      ? t("notifications.system.granted")
      : local.notifications === "denied"
        ? t("notifications.system.denied", { where })
        : t("notifications.system.unknown");
  return (
    <Group id="settings-notifications" title={t("tab.notifications")}>
      <Row icon={Bell} label={t("notifications.desktop")} hint={t("notifications.desktop.hint")}>
        <Switch
          checked={snapshot.preferences.notifications === true}
          label={t("notifications.desktop")}
          disabled={saving}
          onChange={(notifications) => void save({ notifications })}
        />
      </Row>
      <Row icon={Volume2} label={t("notifications.sound")} hint={t("notifications.sound.hint")}>
        <Switch
          checked={snapshot.preferences.notification_sound !== false}
          label={t("notifications.sound")}
          disabled={saving}
          onChange={(notification_sound) => void save({ notification_sound })}
        />
      </Row>
      <Row
        icon={ShieldCheck}
        label={t("notifications.system")}
        below={
          local.notification_error ? (
            <p className="srow-note err" role="alert">
              {t("notifications.last_error", { error: local.notification_error })}
            </p>
          ) : null
        }
      >
        <Badge tone={local.notifications === "granted" ? "ok" : local.notifications === "denied" ? "err" : "muted"}>
          {permission}
        </Badge>
      </Row>
      <Row
        icon={Send}
        label={t("notifications.test")}
        below={
          result ? (
            <p className="srow-note" role="status">
              {result}
            </p>
          ) : null
        }
      >
        <button type="button" className="btn sm" disabled={busy} onClick={() => void sendTest()}>
          {t("notifications.test")}
        </button>
      </Row>
    </Group>
  );
}

function StorageTab({ snapshot, onRefresh }: { snapshot: Snapshot; onRefresh: () => void }) {
  const client = useClient();
  const t = useT();
  const [config, setConfig] = useState<LocalConfig | null | undefined>(undefined);
  const [usage, setUsage] = useState<StorageUsage | null | undefined>(undefined);
  const [tick, setTick] = useState(0);
  const reload = () => setTick((value) => value + 1);
  const [vaultOpen, setVaultOpen] = useState(false);
  const [locations, setLocations] = useState<SetupLocation[]>([]);
  const [vaultChoice, setVaultChoice] = useState("custom");
  const [vaultPath, setVaultPath] = useState("");
  const [vaultCreate, setVaultCreate] = useState(false);
  const [vaultBusy, setVaultBusy] = useState(false);
  const [vaultNote, setVaultNote] = useState<{ text: string; error: boolean } | null>(null);
  const [repoPath, setRepoPath] = useState("");
  const [repoProject, setRepoProject] = useState("");
  const [repoNote, setRepoNote] = useState<{ text: string; error: boolean } | null>(null);

  const storageFailure = (cause: unknown): string =>
    errorCode(cause) === "E_STALE_ANSWER" ? t("storage.changed") : failureOf(cause).message;

  useEffect(() => {
    const refresh = () => {
      if (document.visibilityState === "visible") reload();
    };
    window.addEventListener("focus", refresh);
    document.addEventListener("visibilitychange", refresh);
    return () => {
      window.removeEventListener("focus", refresh);
      document.removeEventListener("visibilitychange", refresh);
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    client
      .getLocalConfig()
      .then((data) => {
        if (!cancelled) setConfig(data);
      })
      .catch(() => {
        if (!cancelled) setConfig(null);
      });
    return () => {
      cancelled = true;
    };
  }, [client, tick]);

  useEffect(() => {
    let cancelled = false;
    client
      .getStorageUsage()
      .then((data) => {
        if (!cancelled) setUsage(data);
      })
      .catch(() => {
        if (!cancelled) setUsage(null);
      });
    return () => {
      cancelled = true;
    };
  }, [client, tick]);

  useEffect(() => {
    if (!vaultOpen) return;
    let cancelled = false;
    client
      .getSetupLocations()
      .then((data) => {
        if (!cancelled) setLocations(data.locations);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [client, vaultOpen]);

  async function switchVault(): Promise<void> {
    if (!config || vaultBusy) return;
    const location = locations.find((item) => item.id === vaultChoice);
    const path = (location ? location.path : vaultPath).trim();
    const invalid = vaultPathProblem(path);
    if (invalid) {
      setVaultNote({ text: invalid, error: true });
      return;
    }
    setVaultBusy(true);
    setVaultNote(null);
    try {
      await client.configureVault({
        request_id: newRequestId(),
        expected_config_revision: config.config_revision,
        path,
        create: location ? true : vaultCreate,
        consent: true,
      });
      setVaultNote({ text: t("storage.switched", { path }), error: false });
      setVaultOpen(false);
      reload();
      onRefresh();
    } catch (cause) {
      setVaultNote({ text: storageFailure(cause), error: true });
      reload();
    } finally {
      setVaultBusy(false);
    }
  }

  async function unlink(path: string, slug: string): Promise<void> {
    setRepoNote(null);
    let data: UnlinkRepoData;
    try {
      data = await client.unlinkRepo({ request_id: newRequestId(), repo: path, expected_project: slug });
    } catch (cause) {
      setRepoNote({ text: storageFailure(cause), error: true });
      reload();
      return;
    }
    const project = snapshot.state.projects[slug];
    if (!project || project.summary.archived || data.project_still_linked) {
      setRepoNote({ text: t("repos.unlinked", { path }), error: false });
      reload();
      return;
    }
    const title = project.summary.title;
    const edit = { archived: true };
    try {
      await client.updateProject({
        request_id: newRequestId(),
        project: slug,
        expected_fields: expectedFields(project.field_revisions, projectFields(edit)),
        patch: projectPatch(edit),
      });
      setRepoNote({ text: t("repos.unlinked_archived", { path, project: title }), error: false });
      onRefresh();
    } catch (cause) {
      setRepoNote({
        text: t("repos.unlinked_not_archived", { path, project: title, error: failureOf(cause).message }),
        error: true,
      });
    }
    reload();
  }

  async function link(): Promise<void> {
    const path = repoPath.trim();
    const project = repoProject || Object.keys(snapshot.state.projects)[0] || "";
    if (!path || !project) {
      setRepoNote({ text: t("repos.missing"), error: true });
      return;
    }
    setRepoNote(null);
    try {
      const data = await client.linkRepo({
        request_id: newRequestId(),
        repo: path,
        project,
      });
      setRepoNote({
        text: t("repos.linked", {
          repo: data.repo,
          project: snapshot.state.projects[data.project]?.summary.title ?? data.project,
        }),
        error: false,
      });
      setRepoPath("");
    } catch (cause) {
      setRepoNote({ text: failureOf(cause).message, error: true });
    }
    reload();
  }

  const repos = Object.entries(config?.repos ?? {}).sort(([a], [b]) => a.localeCompare(b));

  return (
    <>
      <Group id="settings-locations" title={t("storage.locations")}>
        {config === undefined ? (
          <Skeleton shape="list" label={t("storage.reading")} />
        ) : config === null ? (
          <p className="srow-empty" role="alert">
            {t("storage.read_error")}
          </p>
        ) : (
          <>
            <Row
              icon={Database}
              label={t("storage.vault")}
              hint={<Path value={config.vault} empty={t("storage.not_set")} />}
              below={
                <>
                  {vaultNote ? (
                    <p className={`srow-note${vaultNote.error ? " err" : ""}`} role={vaultNote.error ? "alert" : "status"}>
                      {vaultNote.text}
                    </p>
                  ) : null}
                  {vaultOpen ? (
                    <fieldset className="sform" disabled={vaultBusy}>
                      <legend className="srow-label">{t("storage.change.title")}</legend>
                      {locations.map((location) => (
                        <label key={location.id} className="setup-check">
                          <input
                            type="radio"
                            name="settings-vault"
                            checked={vaultChoice === location.id}
                            onChange={() => setVaultChoice(location.id)}
                          />
                          {location.label} <code className="spath">{location.path}</code>
                        </label>
                      ))}
                      <label className="setup-check">
                        <input
                          type="radio"
                          name="settings-vault"
                          checked={vaultChoice === "custom"}
                          onChange={() => setVaultChoice("custom")}
                        />
                        {t("storage.another")}
                      </label>
                      {vaultChoice === "custom" ? (
                        <>
                          <input
                            type="text"
                            className="setup-input"
                            aria-label={t("storage.path")}
                            placeholder={t("storage.path.placeholder")}
                            value={vaultPath}
                            onChange={(event) => setVaultPath(event.target.value)}
                          />
                          <label className="setup-check">
                            <input
                              type="checkbox"
                              checked={vaultCreate}
                              onChange={(event) => setVaultCreate(event.target.checked)}
                            />
                            {t("storage.create")}
                          </label>
                        </>
                      ) : null}
                      <p className="srow-hint">{t("storage.keep")}</p>
                      <div className="acts">
                        <button type="button" className="btn sm ghost" onClick={() => setVaultOpen(false)}>
                          {t("action.cancel")}
                        </button>
                        <button type="button" className="btn sm primary" onClick={() => void switchVault()}>
                          {vaultBusy ? t("storage.switching") : t("storage.switch")}
                        </button>
                      </div>
                    </fieldset>
                  ) : null}
                </>
              }
            >
              {vaultOpen ? null : (
                <button type="button" className="btn sm" onClick={() => setVaultOpen(true)}>
                  {t("storage.change")}
                </button>
              )}
            </Row>
            <Row icon={HardDrive} label={t("storage.data")} hint={<Path value={config.data_dir} empty={t("storage.unknown")} />} />
            <Row icon={Monitor} label={t("storage.host")} hint={<Path value={snapshot.local.host} empty={t("storage.unknown")} />} />
          </>
        )}
      </Group>

      {usage === null && !config?.vault ? null : (
        <Group id="settings-usage" title={t("usage.title")}>
          {usage === undefined ? (
            <Skeleton shape="list" label={t("usage.reading")} />
          ) : usage === null ? (
            <p className="srow-empty" role="alert">
              {t("usage.read_error")}
            </p>
          ) : usage.projects.length === 0 ? (
            <p className="srow-empty">{t("usage.none")}</p>
          ) : (
            <UsageTable usage={usage} />
          )}
        </Group>
      )}

      <Group
        id="settings-repos"
        title={t("repos.title")}
        aside={repos.length ? <span className="ghint">{t("repos.count", { n: repos.length })}</span> : null}
      >
        {repos.length ? (
          repos.map(([path, slug]) => (
            <Row
              key={path}
              icon={FolderGit2}
              label={<span className="srepo-project">{snapshot.state.projects[slug]?.summary.title ?? slug}</span>}
              hint={<code className="spath">{path}</code>}
            >
              <button
                type="button"
                className="btn sm ghost"
                aria-label={t("repos.unlink.label", { path })}
                onClick={() => void unlink(path, slug)}
              >
                {t("repos.unlink")}
              </button>
            </Row>
          ))
        ) : (
          <p className="srow-empty">{t("repos.none")}</p>
        )}
        <div className="srow2">
          <div className="slink">
            <input
              type="text"
              className="setup-input"
              aria-label={t("repos.folder")}
              placeholder={t("repos.folder.placeholder")}
              value={repoPath}
              onChange={(event) => setRepoPath(event.target.value)}
            />
            <select
              aria-label={t("repos.project")}
              className="sselect"
              value={repoProject || Object.keys(snapshot.state.projects)[0] || ""}
              onChange={(event) => setRepoProject(event.target.value)}
            >
              {Object.values(snapshot.state.projects)
                .filter((project) => !project.summary.archived)
                .map((project) => (
                  <option key={project.summary.slug} value={project.summary.slug}>
                    {project.summary.title}
                  </option>
                ))}
            </select>
            <button type="button" className="btn sm" onClick={() => void link()}>
              {t("repos.link")}
            </button>
          </div>
          {repoNote ? (
            <p className={`srow-note${repoNote.error ? " err" : ""}`} role={repoNote.error ? "alert" : "status"}>
              {repoNote.text}
            </p>
          ) : null}
        </div>
      </Group>
    </>
  );
}

function usageNotes(numbers: UsageNumbers, t: Translate): string {
  const notes: string[] = [];
  if (numbers.superseded.bytes > 0) notes.push(t("usage.superseded", { size: formatBytes(numbers.superseded.bytes) }));
  if (numbers.unreferenced.bytes > 0)
    notes.push(t("usage.unreferenced", { size: formatBytes(numbers.unreferenced.bytes) }));
  if (numbers.total_local_bytes !== numbers.total_bytes)
    notes.push(t("usage.local", { size: formatBytes(numbers.total_local_bytes) }));
  return notes.join(" · ");
}

function UsageTable({ usage }: { usage: StorageUsage }) {
  const t = useT();
  const cells = (numbers: UsageNumbers) => (
    <>
      <td>{formatBytes(numbers.total_bytes)}</td>
      <td>{formatBytes(numbers.attachments.bytes)}</td>
      <td className={numbers.reclaimable.bytes > 0 ? "susage-free" : "susage-none"}>
        {numbers.reclaimable.bytes > 0 ? formatBytes(numbers.reclaimable.bytes) : "—"}
      </td>
    </>
  );
  const name = (label: ReactNode, numbers: UsageNumbers) => {
    const notes = usageNotes(numbers, t);
    return (
      <th scope="row">
        <span className="susage-name">{label}</span>
        {notes ? <span className="susage-notes">{notes}</span> : null}
      </th>
    );
  };
  return (
    <table className="susage">
      <thead>
        <tr>
          <th scope="col">{t("usage.project")}</th>
          <th scope="col">{t("usage.total")}</th>
          <th scope="col">{t("usage.attachments")}</th>
          <th scope="col">{t("usage.free")}</th>
        </tr>
      </thead>
      <tbody>
        {usage.projects.map((project) => (
          <tr key={project.project}>
            {name(
              <>
                {project.title ?? project.project}
                {project.archived ? <span className="archived-tag">{t("search.archived")}</span> : null}
              </>,
              project,
            )}
            {cells(project)}
          </tr>
        ))}
      </tbody>
      {usage.projects.length > 1 ? (
        <tfoot>
          <tr>
            {name(t("usage.all"), usage.total)}
            {cells(usage.total)}
          </tr>
        </tfoot>
      ) : null}
    </table>
  );
}

function AboutTab({
  snapshot,
  saving,
  save,
  onRefresh,
}: {
  snapshot: Snapshot;
  saving: boolean;
  save: (patch: PreferencePatch) => Promise<void>;
  onRefresh: () => void;
}) {
  const client = useClient();
  const t = useT();
  const [config, setConfig] = useState<LocalConfig | null>(null);
  useEffect(() => {
    let cancelled = false;
    client
      .getLocalConfig()
      .then((data) => {
        if (!cancelled) setConfig(data);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [client]);
  return (
    <>
      <Group id="settings-about" title={t("tab.about")}>
        <Row
          icon={Info}
          label={t("about.version")}
          hint={<Path value={config?.app_version ?? snapshot.update?.current} empty={t("storage.unknown")} />}
        />
        <Row icon={Terminal} label={t("about.cli")} hint={<Path value={config?.cli_path} empty={t("about.cli.missing")} />} />
        <Row icon={ShieldCheck} label={t("about.protocol")} hint={t("about.protocol.value")} />
      </Group>
      {snapshot.update ? (
        <UpdatesGroup
          status={snapshot.update}
          enabled={snapshot.preferences.update_check !== false}
          saving={saving}
          save={save}
          onRefresh={onRefresh}
        />
      ) : null}
    </>
  );
}

function UpdatesGroup({
  status: cached,
  enabled,
  saving,
  save,
  onRefresh,
}: {
  status: UpdateStatus;
  enabled: boolean;
  saving: boolean;
  save: (patch: PreferencePatch) => Promise<void>;
  onRefresh: () => void;
}) {
  const client = useClient();
  const t = useT();
  const [fresh, setFresh] = useState<UpdateStatus | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const status = {
    ...(fresh && (fresh.checked_at ?? "") >= (cached.checked_at ?? "") ? fresh : cached),
    checking: cached.checking,
  };
  const failure = problem ?? (status.error ? t("update.failed", { error: status.error }) : null);
  async function checkNow(): Promise<void> {
    setBusy(true);
    setProblem(null);
    try {
      const data = await client.checkUpdates();
      setFresh(data.update);
      onRefresh();
    } catch (cause) {
      setProblem(t("update.failed", { error: failureOf(cause).message }));
    } finally {
      setBusy(false);
    }
  }
  const release = status.channel === "release";
  return (
    <Group id="settings-updates" title={t("update.title")}>
      <Row
        icon={Package}
        label={t("update.channel")}
        hint={release ? t("update.channel.release") : t("update.channel.dev")}
      />
      <Row
        icon={Sparkles}
        label={t("update.latest")}
        hint={
          status.latest
            ? t("update.latest.value", {
                version: status.latest,
                date: (status.published_at ?? "").slice(0, 10) || "—",
              })
            : t("update.latest.unknown")
        }
      >
        {release && status.latest ? (
          status.available ? (
            <Badge tone="warn">{t("update.available", { version: status.latest })}</Badge>
          ) : (
            <Badge tone="ok">{t("update.up_to_date")}</Badge>
          )
        ) : null}
        {status.url ? (
          <button type="button" className="btn sm" onClick={() => void client.openRelease().catch(() => undefined)}>
            {t("update.whats_new")}
          </button>
        ) : null}
      </Row>
      <Row
        icon={Clock}
        label={t("update.checked")}
        hint={
          status.checked_at
            ? formatAgo(status.checked_at, new Date().toISOString())
            : t("update.checked.never")
        }
        below={
          failure ? (
            <p className="srow-note err" role="alert">
              {failure}
            </p>
          ) : null
        }
      >
        <button
          type="button"
          className="btn sm"
          disabled={!enabled || busy || status.checking === true}
          onClick={() => void checkNow()}
        >
          {busy ? t("update.checking") : t("update.check_now")}
        </button>
      </Row>
      <Row icon={RefreshCw} label={t("update.auto")}>
        <Switch
          checked={enabled}
          label={t("update.auto")}
          disabled={saving}
          onChange={(update_check) => void save({ update_check })}
        />
      </Row>
    </Group>
  );
}

export type { Translate };
