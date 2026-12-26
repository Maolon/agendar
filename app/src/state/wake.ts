import { formatHostTag } from "../api/format";
import type {
  HostId,
  MailThreadState,
  ProjectSlug,
  ProjectState,
  ProjectWakeHost,
  ProjectWakeMode,
  WakeConfig,
  WakeProfileConfig,
  WakeProfileSummary,
  WakeRequestState,
  WakeStatus,
} from "../api/types";
import { agentCounts } from "./project";

export const WAKE_FINAL_SHOWN_MS = 15 * 60 * 1000;
export const WAKE_REQUEST_TTL_MS = 60 * 60 * 1000;

const FINAL: ReadonlySet<WakeStatus> = new Set(["started", "skipped", "failed"]);

export function isFinalWake(status: WakeStatus): boolean {
  return FINAL.has(status);
}

export function agentLive(project: ProjectState): boolean {
  if (Object.values(project.sessions).some((session) => session.liveness === "live")) return true;
  if ((project.observed_agents ?? []).some((agent) => agent.state === "working" || agent.state === "permission")) return true;
  const counts = agentCounts(project);
  return counts.working + counts.stalled + counts.waiting + counts.idle > 0;
}

export interface WakeOption {
  host: HostId;
  primary: boolean;
  profile: WakeProfileSummary;
}

function hostsInOrder(project: ProjectState): ProjectWakeHost[] {
  const hosts = [...(project.wake?.hosts ?? [])].filter((entry) => entry.profiles.length > 0);
  hosts.sort((left, right) => (left.host < right.host ? -1 : left.host > right.host ? 1 : 0));
  return [...hosts.filter((entry) => entry.primary), ...hosts.filter((entry) => !entry.primary)];
}

export function wakeOptions(project: ProjectState): WakeOption[] {
  return hostsInOrder(project).flatMap((entry) =>
    entry.profiles.map((profile) => ({ host: entry.host, primary: entry.primary === true, profile })),
  );
}

export function defaultWakeOption(project: ProjectState): WakeOption | undefined {
  return wakeOptions(project)[0];
}

export function wakeHostLabel(host: HostId, localHost: HostId | undefined, thisComputer: string): string {
  return localHost !== undefined && host === localHost ? thisComputer : formatHostTag(host);
}

export function wakeProfileLabel(project: ProjectState, host: HostId | undefined, profile: string | undefined): string | undefined {
  if (profile === undefined) return undefined;
  for (const entry of project.wake?.hosts ?? []) {
    if (host !== undefined && entry.host !== host) continue;
    const found = entry.profiles.find((item) => item.id === profile);
    if (found) return found.label;
  }
  return profile;
}

export function isRecentWake(request: WakeRequestState, anchor: string): boolean {
  const now = Date.parse(anchor);
  if (Number.isNaN(now)) return true;
  if (isFinalWake(request.status)) return now - Date.parse(request.updated_at) <= WAKE_FINAL_SHOWN_MS;
  return now - Date.parse(request.requested_at) <= WAKE_REQUEST_TTL_MS;
}

export function relevantWake(project: ProjectState, anchor: string, threadId?: string): WakeRequestState | undefined {
  const wake = project.wake;
  if (!wake) return undefined;
  let found: WakeRequestState | undefined;
  if (threadId === undefined) {
    found = wake.latest;
  } else {
    const forThread = Object.values(wake.requests ?? {})
      .filter((request) => request.trigger.type === "thread" && request.trigger.thread_id === threadId)
      .sort((left, right) => (right.requested_at + right.id).localeCompare(left.requested_at + left.id));
    found = forThread[0] ?? (wake.latest && !isFinalWake(wake.latest.status) ? wake.latest : undefined);
  }
  return found && isRecentWake(found, anchor) ? found : undefined;
}

export interface WakeView {
  offer: boolean;
  options: WakeOption[];
  latest?: WakeRequestState;
}

export function wakeView(project: ProjectState, anchor: string, thread?: MailThreadState): WakeView | null {
  const latest = relevantWake(project, anchor, thread?.id);
  const options = wakeOptions(project);
  const waiting = thread === undefined || (thread.status === "open" && (thread.messages.length <= 1 || thread.needs_agent_ack));
  const inFlight = latest !== undefined && !isFinalWake(latest.status);
  const offer = waiting && options.length > 0 && !agentLive(project) && !inFlight;
  if (!offer && !latest) return null;
  return { offer, options, ...(latest ? { latest } : {}) };
}

export function profilesFor(
  config: WakeConfig,
  slug: ProjectSlug,
  linked: ReadonlySet<ProjectSlug>,
): [string, WakeProfileConfig][] {
  return Object.entries(config.profiles ?? {}).filter(([, profile]) =>
    profile.projects?.length ? profile.projects.includes(slug) : linked.has(slug),
  );
}

export function hasAutoProfile(config: WakeConfig, slug: ProjectSlug, linked: ReadonlySet<ProjectSlug>): boolean {
  return profilesFor(config, slug, linked).some(([id, profile]) => profile.auto_wake_threads === true || config.dispatcher_profile === id);
}

export function projectWakeMode(config: WakeConfig, slug: ProjectSlug, linked: ReadonlySet<ProjectSlug>): ProjectWakeMode {
  if (!config.enabled) return "disabled";
  const served = profilesFor(config, slug, linked).length > 0;
  const autoOptIn = (config.auto_wake_projects ?? []).includes(slug);
  const cold = (config.primary_for_projects ?? []).includes(slug) && autoOptIn && hasAutoProfile(config, slug, linked);
  const warm = config.warm_wake_herdr === true && (linked.has(slug) || autoOptIn || served);
  if (cold) return warm ? "cold_and_warm" : "cold_only";
  if (warm) return "warm_only";
  return served ? "manual_only" : "disabled";
}

export function projectWakeModes(
  config: WakeConfig,
  linked: ReadonlySet<ProjectSlug>,
  armed: readonly ProjectSlug[],
): Record<ProjectSlug, ProjectWakeMode> {
  const slugs = new Set<ProjectSlug>([...linked, ...armed, ...(config.primary_for_projects ?? []), ...(config.auto_wake_projects ?? [])]);
  return Object.fromEntries([...slugs].sort().map((slug) => [slug, projectWakeMode(config, slug, linked)]));
}
