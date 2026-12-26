import { tx, type MessageKey } from "../i18n";
import { scalarLength } from "../api/format";
import type {
  BlobRef,
  CriterionId,
  DeliveryState,
  Demo,
  Disclosure,
  ProjectState,
  Provenance,
} from "../api/types";

export interface CheckProposal {
  criterion: CriterionId;
  argv: string[];
  cwd: string;
  timeout_s: number;
}

const MAX_TIMEOUT_S = 120;

function readProposal(value: unknown): CheckProposal | null {
  if (!value || typeof value !== "object") return null;
  const record = value as Record<string, unknown>;
  const criterion = record.criterion;
  const argv = record.argv;
  const cwd = record.cwd;
  if (typeof criterion !== "string" || !criterion) return null;
  if (typeof cwd !== "string" || !cwd.trim()) return null;
  if (!Array.isArray(argv) || argv.length === 0) return null;
  if (!argv.every((item): item is string => typeof item === "string" && item.length > 0)) {
    return null;
  }
  const timeout = record.timeout_s;
  if (
    typeof timeout !== "number" ||
    !Number.isInteger(timeout) ||
    timeout < 1 ||
    timeout > MAX_TIMEOUT_S
  ) {
    return null;
  }
  return { criterion, argv, cwd, timeout_s: timeout };
}

export function checkProposals(delivery: DeliveryState): CheckProposal[] {
  const proposals: CheckProposal[] = [];
  const seen = new Set<string>();
  const push = (candidate: unknown): void => {
    const proposal = readProposal(candidate);
    if (!proposal) return;
    const key = proposalKey(proposal);
    if (seen.has(key)) return;
    seen.add(key);
    proposals.push(proposal);
  };
  for (const demo of delivery.demos) push(demo.body?.check);
  for (const row of delivery.check_proposals ?? []) push(row);
  return proposals;
}

export function proposalKey(proposal: CheckProposal): string {
  return [proposal.criterion, proposal.cwd, ...proposal.argv, String(proposal.timeout_s)].join("\u0000");
}

export function profileFor(proposal: CheckProposal): Record<string, unknown> {
  return {
    id: proposalKey(proposal),
    criterion: proposal.criterion,
    argv: proposal.argv,
    cwd: proposal.cwd,
    timeout_s: proposal.timeout_s,
  };
}

export function argvLine(argv: string[]): string {
  return argv.map(quoteArgument).join(" ");
}

const BARE_ARGUMENT = /^[A-Za-z0-9_@%+=:,./-]+$/;

function quoteArgument(argument: string): string {
  return BARE_ARGUMENT.test(argument) ? argument : JSON.stringify(argument);
}

const PROVENANCE_LABEL: Record<Provenance, MessageKey> = {
  seen: "dl.prov.seen",
  agent_says: "dl.prov.agent",
  not_proven_yet: "dl.prov.unproven",
};

export function provenanceLabel(provenance: Provenance): string {
  return tx(PROVENANCE_LABEL[provenance] ?? PROVENANCE_LABEL.not_proven_yet);
}

export function provenanceIcon(provenance: Provenance): "eye" | "message-square" | "help-circle" {
  if (provenance === "seen") return "eye";
  if (provenance === "agent_says") return "message-square";
  return "help-circle";
}

export function deliveryProvenance(delivery: DeliveryState): Provenance {
  if (!delivery.criteria.length) return "not_proven_yet";
  const seen = delivery.criteria.filter((entry) => entry.provenance === "seen").length;
  if (seen === delivery.criteria.length) return "seen";
  return seen > 0 ? "agent_says" : "not_proven_yet";
}

const REVIEW_LABEL: Record<DeliveryState["review"], MessageKey> = {
  pending: "dl.rev.pending",
  accepted: "dl.rev.accepted",
  sent_back: "dl.rev.sent_back",
};

export function reviewLabel(review: DeliveryState["review"]): string {
  const key = REVIEW_LABEL[review];
  return key ? tx(key) : tx("dl.rev.none");
}

export function firstDemo(delivery: DeliveryState): Demo | undefined {
  return delivery.demos[0];
}

const THUMB_ORDER: readonly Demo["kind"][] = ["screenshot", "diff", "cli_transcript"];

export function thumbnailDemo(delivery: DeliveryState): Demo | undefined {
  for (const kind of THUMB_ORDER) {
    const demo = delivery.demos.find((item) => item.kind === kind);
    if (demo) return demo;
  }
  return firstDemo(delivery);
}

export interface DeliveryStatus {
  icon: "check" | "undo-2" | "eye" | "message-square" | "help-circle";
  tone: "cgreen" | "c2";
  text: string;
}

export function deliveryStatus(delivery: DeliveryState): DeliveryStatus {
  if (delivery.review === "accepted") {
    const provenance = deliveryProvenance(delivery);
    const text =
      provenance === "seen"
        ? tx("dl.status.accepted_seen")
        : provenance === "agent_says"
          ? tx("dl.status.accepted_agent")
          : tx("dl.rev.accepted");
    return { icon: "check", tone: "cgreen", text };
  }
  if (delivery.review === "sent_back") {
    return { icon: "undo-2", tone: "c2", text: tx("dl.rev.sent_back") };
  }
  const provenance = deliveryProvenance(delivery);
  return {
    icon: provenanceIcon(provenance),
    tone: "c2",
    text: `${provenanceLabel(provenance)} · ${reviewLabel(delivery.review)}`,
  };
}

export function newestFirst(deliveries: DeliveryState[]): DeliveryState[] {
  return [...deliveries].sort((a, b) => (a.id < b.id ? 1 : a.id > b.id ? -1 : 0));
}

export function demoBlob(demo: Demo): BlobRef | undefined {
  const blob = demo.body?.blob;
  if (!blob || typeof blob !== "object") return undefined;
  const record = blob as Record<string, unknown>;
  if (typeof record.sha256 !== "string" || typeof record.ext !== "string") return undefined;
  return {
    host: String(record.host ?? ""),
    sha256: record.sha256,
    ext: record.ext,
    bytes: typeof record.bytes === "number" ? record.bytes : 0,
  };
}

export function demoAlt(demo: Demo): string {
  const alt = demo.body?.alt;
  return typeof alt === "string" && alt ? alt : tx("dl.screenshot");
}

export function demoUrl(demo: Demo): string | undefined {
  const url = demo.body?.url;
  return typeof url === "string" && url ? url : undefined;
}

export function isHtmlBlob(blob: BlobRef | undefined): boolean {
  if (!blob) return false;
  const ext = blob.ext.toLowerCase();
  return ext === "html" || ext === "htm";
}

export function reasonProblem(note: string): string | null {
  const trimmed = note.trim();
  if (!trimmed) return tx("dl.reason_blank");
  if (scalarLength(trimmed) > 500) return tx("dl.reason_long");
  return null;
}

export function ruleIdFrom(text: string, fallback: string): string {
  const slug = text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 48);
  return slug || `rule-${fallback}`;
}

export function mediaUrl(token: string): string {
  if (!token) return "";
  const scope = window as unknown as {
    __TAURI_INTERNALS__?: { convertFileSrc?: (path: string, protocol?: string) => string };
  };
  const convert = scope.__TAURI_INTERNALS__?.convertFileSrc;
  if (convert) return convert(token, "agendar-media");
  return `agendar-media://localhost/${encodeURIComponent(token)}`;
}

export function dependents(project: ProjectState, node: string): string[] {
  return Object.values(project.features)
    .filter((feature) => feature.depends_on.includes(node))
    .map((feature) => feature.title);
}

export interface DisclosureCounts {
  proven: number;
  unproven: number;
  faked: number;
}

export function disclosureCounts(disclosure: Disclosure | undefined): DisclosureCounts {
  return {
    proven: disclosure?.proven?.length ?? 0,
    unproven: disclosure?.not_proven_yet?.length ?? 0,
    faked: disclosure?.faked_for_now?.length ?? 0,
  };
}
