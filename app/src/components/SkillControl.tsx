import { useEffect, useState, type ReactNode } from "react";
import { Check, RefreshCw, TriangleAlert } from "lucide-react";
import type { AgendarClient } from "../api/client";
import type { SkillEntry, SkillReport } from "../api/types";
import { useT } from "../i18n";
import { failureOf } from "../state/setup";

export type BadgeTone = "ok" | "warn" | "err" | "muted";

export interface SkillStatus {
  report: SkillReport | null | undefined;
  busy: boolean;
  problem: string | null;
  others: SkillEntry[];
  installed: boolean;
  canInstall: boolean;
  tone: BadgeTone;
  badge: string;
  actionLabel: string;
  install: () => Promise<void>;
}

export function StatusBadge({ tone, children }: { tone: BadgeTone; children: ReactNode }) {
  const Glyph =
    tone === "ok" ? Check : tone === "warn" ? RefreshCw : tone === "err" ? TriangleAlert : null;
  return (
    <span className={`sbadge ${tone}`}>
      {Glyph ? <Glyph size={12} strokeWidth={2.2} aria-hidden="true" /> : null}
      {children}
    </span>
  );
}

export function useSkillStatus(client: AgendarClient, active = true): SkillStatus {
  const t = useT();
  const [report, setReport] = useState<SkillReport | null | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    if (!active) return;
    let cancelled = false;
    client
      .skill({ action: "status" })
      .then((data) => {
        if (!cancelled) setReport(data.skill);
      })
      .catch(() => {
        if (!cancelled) setReport(null);
      });
    return () => {
      cancelled = true;
    };
  }, [client, active]);

  async function install(): Promise<void> {
    setBusy(true);
    setProblem(null);
    try {
      const result = await client.skill({ action: "install" });
      const failed = result.skill.agents
        .filter((entry) => entry.error)
        .map((entry) => `${entry.agent}: ${entry.error}`);
      if (failed.length > 0) {
        setProblem(failed.join("; "));
      }
      setReport((await client.skill({ action: "status" })).skill);
    } catch (cause) {
      setProblem(failureOf(cause).message);
    } finally {
      setBusy(false);
    }
  }

  const present = report?.agents.filter((entry) => entry.state !== "no_agent") ?? [];
  const others = present.filter((entry) => entry.state === "other_install");
  const missing = present.some(
    (entry) => entry.state === "absent" || entry.state === "copy_stale",
  );
  const stale = report?.local.state === "stale";
  const linked = present.some((entry) => entry.state === "linked" || entry.state === "copy");
  const installed = Boolean(report?.local.state === "current" && linked && !missing);
  const canInstall = Boolean(
    report && present.length > 0 && (missing || report.local.state !== "current"),
  );
  const [tone, badge]: readonly [BadgeTone, string] =
    report === undefined
      ? ["muted", ""]
      : report === null
        ? ["err", t("agents.cli.unknown")]
        : installed
          ? ["ok", t("agents.cli.installed")]
          : stale
            ? ["warn", t("state.stale")]
            : ["muted", t("agents.cli.missing")];
  const actionLabel = stale ? t("agents.skill.update") : t("action.install");

  return {
    report,
    busy,
    problem,
    others,
    installed,
    canInstall,
    tone,
    badge,
    actionLabel,
    install,
  };
}

export function SkillNote({ skill }: { skill: SkillStatus }) {
  const t = useT();
  if (skill.problem) {
    return (
      <p className="srow-note err" role="alert">
        {skill.problem}
      </p>
    );
  }
  if (skill.others.length > 0) {
    return (
      <p className="srow-note" role="status">
        {t("agents.skill.other", { path: skill.others.map((entry) => entry.path).join(", ") })}
      </p>
    );
  }
  return null;
}

export function SkillInstallButton({ skill }: { skill: SkillStatus }) {
  const t = useT();
  if (!skill.canInstall) return null;
  return (
    <button
      type="button"
      className="btn sm"
      aria-label={`${skill.actionLabel} ${t("agents.skill")}`}
      disabled={skill.busy}
      onClick={() => void skill.install()}
    >
      {skill.actionLabel}
    </button>
  );
}
