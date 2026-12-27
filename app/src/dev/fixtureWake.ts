import type {
  Harness,
  ProjectSlug,
  ProjectState,
  RequestWakeData,
  RequestWakeRequest,
  SetWakeConfigRequest,
  WakeChild,
  WakeConfig,
  WakeConfigResponse,
  WakeRequestState,
} from "../api/types";
import { projectWakeModes } from "../state/wake";
import type { MailRefusal, MailResult } from "./fixtureMail";

const PROFILE_ID = /^[a-z0-9][a-z0-9_-]{0,31}$/;
const MAX_LABEL = 48;
const MAX_REQUESTS = 32;
const COMMAND_HARNESSES = new Set<Harness>(["claude_code", "codex", "agy", "gemini", "opencode", "cursor", "pi"]);
const HEADLESS_HARNESSES = new Set<Harness>(["claude_code", "codex", "agy", "gemini", "opencode", "cursor"]);

function refuse(code: string, message: string, field?: string): MailRefusal {
  return { refused: { code, message, ...(field ? { field } : {}) } };
}

export function defaultWakeConfig(): WakeConfig {
  return {
    v: 1,
    enabled: false,
    limits: { debounce_s: 15, cooldown_s: 60, max_concurrent_per_project: 1, max_wakes_per_hour: 6 },
  };
}

function isWakeLabel(label: string): boolean {
  return (
    label.length > 0 &&
    label === label.trim() &&
    [...label].length <= MAX_LABEL &&
    !/[\p{Cc}/\\`$;|&<>"]/u.test(label) &&
    !label.includes("..")
  );
}

export function validateWakeConfig(config: WakeConfig): MailRefusal | null {
  for (const [id, profile] of Object.entries(config.profiles ?? {})) {
    const at = `/profiles/${id}`;
    if (!PROFILE_ID.test(id)) return refuse("E_VALIDATION", "A profile id is 1 to 32 of a-z, 0-9, `-` or `_`.", at);
    if (!isWakeLabel(profile.label)) {
      return refuse("E_VALIDATION", "A profile label is a short single-line name, never a path or command.", `${at}/label`);
    }
    if (profile.cwd !== undefined && !profile.cwd.startsWith("/")) {
      return refuse("E_VALIDATION", "A profile folder must be an absolute path.", `${at}/cwd`);
    }
    if ((profile.extra_args?.length ?? 0) > 32) {
      return refuse("E_VALIDATION", "A profile takes at most 32 extra arguments.", `${at}/extra_args`);
    }
    if (profile.driver !== "acpx" && profile.executable === undefined && !COMMAND_HARNESSES.has(profile.harness)) {
      return refuse("E_VALIDATION", "This harness has no usual command; set `executable`.", `${at}/executable`);
    }
    if (profile.driver === "cli_headless" && !HEADLESS_HARNESSES.has(profile.harness)) {
      return refuse("E_VALIDATION", "This harness has no headless mode; use the herdr or acpx driver.", `${at}/driver`);
    }
  }
  if (config.dispatcher_profile !== undefined && !config.profiles?.[config.dispatcher_profile]) {
    return refuse("E_VALIDATION", "The dispatcher must be one of the configured profiles.", "/dispatcher_profile");
  }
  const limits = config.limits;
  if (
    limits.debounce_s > 3600 ||
    limits.cooldown_s > 86400 ||
    limits.max_concurrent_per_project < 1 ||
    limits.max_concurrent_per_project > 8 ||
    limits.max_wakes_per_hour < 1 ||
    limits.max_wakes_per_hour > 60
  ) {
    return refuse(
      "E_VALIDATION",
      "Limits: debounce_s <= 3600, cooldown_s <= 86400, max_concurrent_per_project 1..=8, max_wakes_per_hour 1..=60.",
      "/limits",
    );
  }
  return null;
}

export class FixtureWake {
  private counter = 0;
  config: WakeConfig = defaultWakeConfig();
  exists = false;
  children: WakeChild[] = [];

  constructor(
    private readonly nextId: (n: number) => string,
    private readonly now: () => string = () => new Date().toISOString(),
  ) {}

  request(project: ProjectState | undefined, request: RequestWakeRequest): MailResult<RequestWakeData> {
    if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
    if (request.thread_id !== undefined && !project.mail?.[request.thread_id]) {
      return refuse("E_NOT_FOUND", `Thread ${request.thread_id} was not found.`, "/thread_id");
    }
    const wake = (project.wake ??= {});
    const hosts = wake.hosts ?? [];
    if (!hosts.length) {
      return refuse("E_CONTEXT", `No computer is armed to wake an agent for ${project.summary.slug}.`);
    }
    const offers = (host: string) =>
      hosts.some(
        (entry) =>
          entry.host === host &&
          (request.profile === undefined || entry.profiles.some((profile) => profile.id === request.profile)),
      );
    const handler = request.target_host !== undefined
      ? offers(request.target_host)
      : hosts.some((entry) => offers(entry.host));
    if (!handler) return refuse("E_CONTEXT", "No armed computer offers that wake target.");
    const at = this.now();
    this.counter += 1;
    const id = this.nextId(7000 + this.counter);
    const state: WakeRequestState = {
      id,
      trigger: request.thread_id !== undefined ? { type: "thread", thread_id: request.thread_id } : { type: "manual" },
      ...(request.target_host !== undefined ? { target_host: request.target_host } : {}),
      ...(request.profile !== undefined ? { profile: request.profile } : {}),
      status: "requested",
      requested_at: at,
      updated_at: at,
    };
    const requests = { ...(wake.requests ?? {}), [id]: state };
    const newest = Object.values(requests)
      .sort((left, right) => (right.requested_at + right.id).localeCompare(left.requested_at + left.id))
      .slice(0, MAX_REQUESTS);
    wake.requests = Object.fromEntries(newest.map((entry) => [entry.id, entry]));
    wake.latest = newest[0];
    return { project: project.summary.slug, request_id: id };
  }

  read(linked: readonly ProjectSlug[]): WakeConfigResponse {
    const armed = this.armed(linked);
    return {
      path: "~/Library/Application Support/agendar/wake.json",
      exists: this.exists,
      config: structuredClone(this.config),
      armed_projects: armed,
      project_modes: projectWakeModes(this.config, new Set(linked), armed),
      children: structuredClone(this.children),
    };
  }

  write(request: SetWakeConfigRequest, linked: readonly ProjectSlug[]): MailResult<WakeConfigResponse> {
    if (!request?.config) return refuse("E_VALIDATION", "config is required.", "/config");
    const refused = validateWakeConfig(request.config);
    if (refused) return refused;
    this.config = { ...structuredClone(request.config), v: 1 };
    this.exists = true;
    return this.read(linked);
  }

  private armed(linked: readonly ProjectSlug[]): ProjectSlug[] {
    if (!this.config.enabled) return [];
    const armed = new Set<ProjectSlug>();
    for (const profile of Object.values(this.config.profiles ?? {})) {
      for (const slug of profile.projects?.length ? profile.projects : linked) armed.add(slug);
    }
    return [...armed].sort();
  }
}
