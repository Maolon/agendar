import { tx } from "../i18n";
import { useEffect, useRef, useState } from "react";
import { isApiError, type AgendarClient } from "../api/client";
import { newRequestId } from "../api/format";
import type {
  InstallLocalRequest,
  InstallPlan,
  NotificationPermission,
  Preferences,
} from "../api/types";

export type LoadState<T> =
  | { status: "loading" }
  | { status: "ready"; value: T }
  | { status: "error"; message: string; hint?: string };

export type ActionState =
  | { status: "idle" }
  | { status: "pending" }
  | { status: "done"; detail?: string }
  | { status: "error"; message: string; hint?: string };

export interface Failure {
  message: string;
  hint?: string;
}

const INTERNAL_HINT =
  /fix the input and retry without deleting logs|rebuild|agendar_cli_path|bundle:cli/i;

export function setupHint(hint: string | undefined): string | undefined {
  const text = hint?.trim();
  if (!text || INTERNAL_HINT.test(text)) return undefined;
  return text;
}

export function failureOf(cause: unknown): Failure {
  if (isApiError(cause)) {
    const hint = setupHint(cause.hint);
    return hint ? { message: cause.message, hint } : { message: cause.message };
  }
  return { message: cause instanceof Error ? cause.message : tx("setup.failed") };
}

const ABSOLUTE_PATH = /^(\/|[A-Za-z]:[\\/]|\\\\)/;
const TOP_OF_DISK = /^(\/+|[A-Za-z]:[\\/]*)$/;

export function vaultPathProblem(value: string): string | null {
  const path = value.trim();
  if (path === "") return tx("setup.path.empty");
  if (path.startsWith("~")) return tx("setup.path.tilde");
  if (!ABSOLUTE_PATH.test(path)) return tx("setup.path.relative");
  if (TOP_OF_DISK.test(path)) return tx("setup.path.root");
  return null;
}

export type InstallTool = "path_link" | "hooks" | "observe_hooks";

function toolFields(tool: InstallTool): Pick<InstallLocalRequest, "kind" | "harness"> {
  return tool === "path_link" ? { kind: tool } : { kind: tool, harness: "claude_code" };
}

export type Detection = "detected" | "connected" | "absent" | "unverified";

export function installDetection(plan: LoadState<InstallPlan>, installedNow: boolean): Detection {
  if (installedNow) return "connected";
  if (plan.status !== "ready") return "unverified";
  if (plan.value.already_installed === true) return "detected";
  if (plan.value.already_installed === false) return "absent";
  return "unverified";
}

export function consentDetection(consent: boolean | undefined, savedNow: boolean): Detection {
  if (savedNow) return "connected";
  if (consent === true) return "detected";
  if (consent === false) return "absent";
  return "unverified";
}

export function systemPermissionNote(permission: NotificationPermission | "unverified"): string {
  switch (permission) {
    case "granted":
      return tx("setup.perm.granted");
    case "denied":
      return tx("setup.perm.denied");
    case "unknown":
      return tx("setup.perm.unknown");
    case "unverified":
      return tx("setup.perm.unverified");
  }
}

export interface ToolConnection {
  plan: LoadState<InstallPlan>;
  checked: boolean;
  setChecked: (checked: boolean) => void;
  action: ActionState;
  detection: Detection;
  connected: boolean;
  canInstall: boolean;
  install: () => Promise<void>;
  retry: () => void;
}

export function useInstallTool(
  client: AgendarClient,
  tool: InstallTool,
  enabled: boolean,
): ToolConnection {
  const [plan, setPlan] = useState<LoadState<InstallPlan>>({ status: "loading" });
  const [attempt, setAttempt] = useState(0);
  const [rejectedAttempt, setRejectedAttempt] = useState<number | null>(null);
  const [checked, setChecked] = useState(false);
  const [action, setAction] = useState<ActionState>({ status: "idle" });

  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    client
      .installLocal({ request_id: newRequestId(), ...toolFields(tool), dry_run: true, consent: false })
      .then((data) => {
        if (!cancelled) setPlan({ status: "ready", value: data.plan });
      })
      .catch((cause: unknown) => {
        if (!cancelled) setPlan({ status: "error", ...failureOf(cause) });
      });
    return () => {
      cancelled = true;
    };
  }, [client, tool, enabled, attempt]);

  const digest = plan.status === "ready" ? plan.value.plan_digest : undefined;
  const detection = installDetection(plan, action.status === "done");
  const connected = detection === "detected" || detection === "connected";
  const planCurrent = rejectedAttempt === null || attempt !== rejectedAttempt;
  const canInstall =
    checked &&
    detection === "absent" &&
    digest !== undefined &&
    planCurrent &&
    action.status !== "pending";
  const inFlight = useRef(false);

  function reloadPlan(): void {
    setPlan({ status: "loading" });
    setAttempt((value) => value + 1);
  }

  async function install(): Promise<void> {
    const reviewed = digest;
    if (!canInstall || reviewed === undefined || inFlight.current) return;
    inFlight.current = true;
    setAction({ status: "pending" });
    try {
      const data = await client.installLocal({
        request_id: newRequestId(),
        ...toolFields(tool),
        dry_run: false,
        consent: true,
        expected_plan_digest: reviewed,
      });
      if (!data.installed) throw new Error(tx("setup.not_confirmed"));
      setRejectedAttempt(null);
      setAction({
        status: "done",
        detail: data.plan.destination ?? data.plan.settings_path,
      });
    } catch (cause) {
      const failure = failureOf(cause);
      if (isApiError(cause) && cause.code === "E_STALE_ANSWER") {
        setAction({ status: "error", ...failure });
        setRejectedAttempt(attempt);
        reloadPlan();
      } else {
        setAction({ status: "error", ...failure });
      }
    } finally {
      inFlight.current = false;
    }
  }

  function retry(): void {
    setRejectedAttempt(null);
    setAction({ status: "idle" });
    reloadPlan();
  }

  return { plan, checked, setChecked, action, detection, connected, canInstall, install, retry };
}

export interface NotificationChoice {
  checked: boolean;
  setChecked: (checked: boolean) => void;
  action: ActionState;
  detection: Detection;
  connected: boolean;
  permissionNote: string;
  canSave: boolean;
  save: () => Promise<void>;
  refresh: () => void;
}

export interface NotificationOptions {
  revision: string | undefined;
  consent: boolean | undefined;
  permission: NotificationPermission | "unverified";
  onSaved?: (preferences: Preferences) => void;
  onStale?: () => void;
}

export function useNotificationChoice(
  client: AgendarClient,
  options: NotificationOptions,
): NotificationChoice {
  const [checked, setChecked] = useState(false);
  const [action, setAction] = useState<ActionState>({ status: "idle" });
  const [rejectedRevision, setRejectedRevision] = useState<string | null>(null);
  const revision = options.revision;
  const detection = consentDetection(options.consent, action.status === "done");
  const connected = detection === "detected" || detection === "connected";
  const revisionCurrent = revision !== undefined && revision !== rejectedRevision;
  const canSave =
    checked && detection === "absent" && revisionCurrent && action.status !== "pending";
  const inFlight = useRef(false);

  function refresh(): void {
    options.onStale?.();
  }

  async function save(): Promise<void> {
    if (!canSave || revision === undefined || inFlight.current) return;
    inFlight.current = true;
    setAction({ status: "pending" });
    try {
      const data = await client.setPreferences({
        request_id: newRequestId(),
        expected_revision: revision,
        notifications: true,
      });
      setRejectedRevision(null);
      options.onSaved?.(data.preferences);
      setAction({ status: "done" });
    } catch (cause) {
      const failure = failureOf(cause);
      if (isApiError(cause) && cause.code === "E_STALE_ANSWER") {
        setRejectedRevision(revision);
        setAction({
          status: "error",
          message: tx("setup.notif.stale"),
          hint: tx("setup.notif.stale_hint"),
        });
        options.onStale?.();
      } else {
        setAction({ status: "error", ...failure });
      }
    } finally {
      inFlight.current = false;
    }
  }

  return {
    checked,
    setChecked,
    action,
    detection,
    connected,
    permissionNote: systemPermissionNote(options.permission),
    canSave,
    save,
    refresh,
  };
}

export interface SetupSummary {
  commandLine: Detection;
  notifications: Detection;
}

const SUMMARY_LABELS = [
  ["commandLine", "setup.label.cli"],
  ["notifications", "setup.label.notif"],
] as const;

export function labelsWhere(summary: SetupSummary, status: Detection): string[] {
  return SUMMARY_LABELS.filter(([key]) => summary[key] === status).map(([, label]) => tx(label));
}

export function commandLineStatus(detection: Detection): string {
  if (detection === "detected") return tx("setup.cli.detected");
  if (detection === "connected") return tx("setup.cli.connected");
  if (detection === "unverified") return tx("setup.cli.unverified");
  return tx("setup.cli.absent");
}

export function notificationStatus(detection: Detection): string {
  if (detection === "detected") {
    return tx("setup.notif.detected");
  }
  if (detection === "connected") {
    return tx("setup.notif.connected");
  }
  if (detection === "unverified") return tx("setup.notif.unverified");
  return tx("setup.notif.absent");
}

export function openedMessage(summary: SetupSummary): string {
  const missing = labelsWhere(summary, "absent");
  const unverified = labelsWhere(summary, "unverified");
  const connected = labelsWhere(summary, "connected");
  if (missing.length === 0 && unverified.length === 0 && connected.length === 0) {
    return tx("setup.opened.all");
  }
  const parts = [tx("setup.opened")];
  if (connected.length > 0) parts.push(tx("setup.connected_list", { list: connected.join(", ") }));
  if (summary.notifications === "detected" || summary.notifications === "connected") {
    parts.push(tx("setup.consent_stored"));
  }
  if (missing.length > 0) parts.push(tx("setup.not_set_list", { list: missing.join(", ") }));
  if (unverified.length > 0) parts.push(tx("setup.unverified_list", { list: unverified.join(", ") }));
  return parts.join(" ");
}
