import type { RuleState } from "../api/types";

export interface CheckProfileHashInput {
  argv: string[];
  cwd: string;
  timeout_s: number;
}

export function canonicalJson(value: unknown): string {
  if (value === null || typeof value !== "object") return JSON.stringify(value) ?? "null";
  if (Array.isArray(value)) return `[${value.map((item) => canonicalJson(item)).join(",")}]`;
  const entries = Object.entries(value as Record<string, unknown>)
    .filter(([, item]) => item !== undefined)
    .sort(([left], [right]) => (left < right ? -1 : left > right ? 1 : 0));
  return `{${entries
    .map(([key, item]) => `${JSON.stringify(key)}:${canonicalJson(item)}`)
    .join(",")}}`;
}

function toHex(buffer: ArrayBuffer): string {
  return [...new Uint8Array(buffer)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
}

export async function sha256Hex(text: string): Promise<string> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) throw new Error("SHA-256 is not available on this host.");
  const digest = await subtle.digest("SHA-256", new TextEncoder().encode(text));
  return toHex(digest);
}

export function ruleRevision(rules: RuleState[], project: string, ruleId: string): Promise<string> {
  const existing = rules.find((entry) => entry.value.rule_id === ruleId);
  if (existing) return Promise.resolve(existing.revision);
  return sha256Hex(canonicalJson(["rule", project, ruleId, "absent"]));
}

export function checkProfileDigest(profile: CheckProfileHashInput): Promise<string> {
  return sha256Hex(
    canonicalJson(["check-profile", profile.argv, profile.cwd, profile.timeout_s]),
  );
}

export async function absentApprovalRevision(profile: CheckProfileHashInput): Promise<string> {
  const digest = await checkProfileDigest(profile);
  return sha256Hex(canonicalJson(["check-approval", "absent", digest]));
}
