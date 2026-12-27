import { useContext, useState, type FormEvent } from "react";
import { currentLanguage, tx, type Language, type MessageKey } from "../i18n";
import { formatAgo, newRequestId } from "../api/format";
import { ClientContext } from "../api/store";
import { errorCode, surfaceFromLocation } from "../api/client";
import type { PresenceRow, Snapshot } from "../api/types";
import { Icon, type IconName } from "./Icon";
import "../styles/presence-untracked.css";

const HARNESS: Record<string, string> = {
  claude_code: "Claude Code",
  codex: "Codex",
  pi: "pi",
  opencode: "opencode",
  cursor: "Cursor",
  dsh: "dsh",
  agy: "Antigravity",
  gemini: "Gemini CLI",
  herdr: "Herdr",
};

const STATE: Record<PresenceRow["state"], { text: MessageKey; icon: IconName }> = {
  waiting: { text: "pres.waiting", icon: "hourglass" },
  permission: { text: "pres.permission", icon: "hand" },
  working: { text: "pres.working", icon: "bot" },
};

const WORDS: Record<Language, Record<string, string>> = {
  en: {
    other: "another computer",
    ignore: "Ignore",
    ignoreTip: "Hide this window on this computer",
    track: "Track as step",
    title: "Step title",
    save: "Track",
    cancel: "Cancel",
    exists: "A step with that name exists; pick another title.",
    failed: "Could not track it; try again.",
  },
  "zh-Hans": {
    other: "另一台电脑",
    ignore: "忽略",
    ignoreTip: "在这台电脑上隐藏这个窗口",
    track: "跟踪为步骤",
    title: "步骤标题",
    save: "跟踪",
    cancel: "取消",
    exists: "已有同名步骤，请换个标题。",
    failed: "无法跟踪，请重试。",
  },
  "zh-Hant": {
    other: "另一台電腦",
    ignore: "忽略",
    ignoreTip: "在這台電腦上隱藏這個視窗",
    track: "追蹤為步驟",
    title: "步驟標題",
    save: "追蹤",
    cancel: "取消",
    exists: "已有同名步驟，請換個標題。",
    failed: "無法追蹤，請重試。",
  },
};

function word(key: keyof (typeof WORDS)["en"]): string {
  return WORDS[currentLanguage()]?.[key] ?? WORDS.en[key]!;
}

export function harnessName(harness: string): string {
  return HARNESS[harness] ?? harness;
}

export function presenceText(row: PresenceRow): string {
  return tx(STATE[row.state].text);
}

export function presenceMeta(row: PresenceRow, localHost?: string | null): string {
  const parts: string[] = [];
  if (row.worktree && row.worktree !== row.folder) parts.push(row.worktree);
  if (row.context) parts.push(row.context);
  if (row.host && localHost && row.host !== localHost) parts.push(word("other"));
  return parts.join(" · ");
}

const IGNORED_KEY = "agendar.presence.ignored";
const IGNORE_LIMIT = 200;

function ignoreId(row: PresenceRow): string {
  return row.observer_key ?? row.key;
}

function readIgnored(): string[] {
  try {
    const value: unknown = JSON.parse(window.localStorage.getItem(IGNORED_KEY) ?? "[]");
    return Array.isArray(value) ? value.filter((item): item is string => typeof item === "string") : [];
  } catch {
    return [];
  }
}

function writeIgnored(ids: string[]): void {
  try {
    window.localStorage.setItem(IGNORED_KEY, JSON.stringify(ids.slice(-IGNORE_LIMIT)));
  } catch {
  }
}

export function ignorePresence(row: PresenceRow): void {
  const ids = readIgnored().filter((id) => id !== ignoreId(row));
  writeIgnored([...ids, ignoreId(row)]);
}

export function orderedPresence(rows: PresenceRow[]): PresenceRow[] {
  const ignored = new Set(readIgnored());
  const rank = (row: PresenceRow) => (row.state === "permission" ? 0 : row.state === "waiting" ? 1 : 2);
  return rows
    .filter((row) => !ignored.has(ignoreId(row)))
    .sort((a, b) => rank(a) - rank(b) || a.since.localeCompare(b.since));
}

export function trackedNode(title: string): string {
  const slug = title
    .normalize("NFKD")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48)
    .replace(/-+$/g, "");
  return `tracked/${slug || `window-${Date.now().toString(36)}`}`;
}

function TrackForm({
  row,
  onDone,
}: {
  row: PresenceRow;
  onDone: () => void;
}) {
  const client = useContext(ClientContext);
  const [title, setTitle] = useState(row.worktree ?? row.folder ?? "");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!client || !row.project) return null;
  const project = row.project;
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    const text = title.trim();
    if (!text || busy) return;
    setBusy(true);
    setError(null);
    try {
      await client.trackWindow({ request_id: newRequestId(), project, node: trackedNode(text), title: text.slice(0, 80) });
      onDone();
    } catch (failure) {
      setError(errorCode(failure) === "E_VALIDATION" ? word("exists") : word("failed"));
      setBusy(false);
    }
  };
  return (
    <form className="presence-track" onSubmit={submit}>
      <input
        aria-label={word("title")}
        placeholder={word("title")}
        value={title}
        maxLength={80}
        autoFocus
        onChange={(event) => setTitle(event.target.value)}
      />
      <button type="submit" className="btn primary" disabled={busy || !title.trim()}>
        {word("save")}
      </button>
      <button type="button" className="btn" onClick={onDone}>
        {word("cancel")}
      </button>
      {error ? <span className="presence-track-error" role="alert">{error}</span> : null}
    </form>
  );
}

function PresenceItem({
  row,
  project,
  localHost,
  anchor,
  canTrack,
  onIgnore,
}: {
  row: PresenceRow;
  project: string | undefined;
  localHost: string | null | undefined;
  anchor: string;
  canTrack: boolean;
  onIgnore: () => void;
}) {
  const [tracking, setTracking] = useState(false);
  const meta = presenceMeta(row, localHost);
  return (
    <li className={`presence-row ${row.state}${tracking ? " tracking" : ""}`}>
      <Icon name={STATE[row.state].icon} />
      <span className="presence-main">
        <b>{harnessName(row.harness)}</b>
        {tx("pres.in", { where: project ?? row.folder, state: presenceText(row) })}
        {meta ? <span className="presence-meta"> · {meta}</span> : null}
      </span>
      <span className="presence-side">
        <span className="presence-age">{formatAgo(row.since, anchor)}</span>
        {canTrack && row.project && !tracking ? (
          <button type="button" className="presence-act" onClick={() => setTracking(true)}>
            {word("track")}
          </button>
        ) : null}
        <button type="button" className="presence-act" title={word("ignoreTip")} onClick={onIgnore}>
          {word("ignore")}
        </button>
      </span>
      {tracking ? <TrackForm row={row} onDone={() => setTracking(false)} /> : null}
    </li>
  );
}

export function PresenceRows({
  rows,
  snapshot,
  anchor,
}: {
  rows: PresenceRow[];
  snapshot: Snapshot;
  anchor: string;
}) {
  const client = useContext(ClientContext);
  const [, setIgnoredCount] = useState(0);
  const shown = orderedPresence(rows);
  if (!shown.length) return null;
  const canTrack =
    client !== null && typeof window !== "undefined" && surfaceFromLocation(window.location.search) === "main";
  const localHost = snapshot.local?.host;
  return (
    <ul className="presence" aria-label={tx("pres.label")}>
      {shown.map((row) => (
        <PresenceItem
          key={row.key}
          row={row}
          project={row.project ? snapshot.state.projects[row.project]?.summary.title : undefined}
          localHost={localHost}
          anchor={anchor}
          canTrack={canTrack}
          onIgnore={() => {
            ignorePresence(row);
            setIgnoredCount((count) => count + 1);
          }}
        />
      ))}
    </ul>
  );
}
