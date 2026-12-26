import { seedResources } from "./fixtureResources";

import { seedAgentsFixture } from "./fixtureAgents";
import type {
  AnswerDecisionData,
  ApiEnvelope,
  ChangedEvent,
  CheckResult,
  DecisionState,
  DeliveryState,
  FeatureState,
  NeedsYouItem,
  PolicySet,
  PrepareAnswerData,
  ProjectState,
  Receipt,
  Reversibility,
  RuleState,
  Snapshot,
  StorageUsage,
  Theme,
  UsageNumbers,
  UsageTally,
} from "../api/types";
import type { Transport } from "../api/client";
import { buildFixtureGraph, buildFixtureSnapshot, FIXTURE_STARTED_SESSION } from "./fixtures";
import { buildShowcaseSnapshot } from "./showcase";
import { seedShowcaseAgents, SHOWCASE_BLOBS } from "./showcaseStory";
import { RECEIPT_FREE_EXCERPT } from "./diffExcerpt";
import { FixtureMailbox, isRefusal, reportAnnotations, type MailResult } from "./fixtureMail";
import type {
  MailEditRequest,
  MailMarkReadRequest,
  MailMergeTagsRequest,
  MailHandoffActionRequest,
  MailPostRequest,
  MailReactRequest,
  MailSetStatusRequest,
  MailArchiveRequest,
  MailDeleteRequest,
  MailSetTagsRequest,
} from "../api/types";
import type { PluginAttachment, RequestWakeRequest, SetPluginAttachmentRequest, SetWakeConfigRequest, SkinId } from "../api/types";
import { FixtureWake } from "./fixtureWake";

const RISK: Record<Reversibility, number> = { easy: 0, costly: 1, irreversible: 2 };
const RISK_NAME: Reversibility[] = ["easy", "costly", "irreversible"];

function cardRisk(card: DecisionState["card"]): Reversibility {
  let worst = RISK[card.reversibility];
  for (const option of card.options) worst = Math.max(worst, RISK[option.reversibility]);
  if (card.external) worst = Math.max(worst, RISK.irreversible);
  return RISK_NAME[worst] ?? "easy";
}

function ok<T>(data: T): ApiEnvelope<T> {
  return { v: 1, ok: true, data };
}

function notImplemented(command: string): ApiEnvelope<never> {
  return {
    v: 1,
    ok: false,
    error: {
      code: "E_NOT_IMPLEMENTED",
      message: `Capability ${command} is not implemented in this version.`,
      hint: "Use the main decision, rescue and brief views.",
      retryable: false,
    },
  };
}

const NO_FILES: UsageTally = { count: 0, bytes: 0, local_bytes: 0 };
const fixturePluginAttachments: PluginAttachment[] = [];

function usageNumbers(
  eventBytes: number,
  parts: { delivery: UsageTally; other?: UsageTally; superseded?: UsageTally; unreferenced?: UsageTally },
  archived: boolean,
): UsageNumbers {
  const other = parts.other ?? NO_FILES;
  const unreferenced = parts.unreferenced ?? NO_FILES;
  const attachments: UsageTally = {
    count: parts.delivery.count + other.count + unreferenced.count,
    bytes: parts.delivery.bytes + other.bytes + unreferenced.bytes,
    local_bytes: parts.delivery.local_bytes + other.local_bytes + unreferenced.local_bytes,
  };
  return {
    total_bytes: eventBytes + attachments.bytes,
    total_local_bytes: eventBytes + attachments.local_bytes,
    event_bytes: eventBytes,
    event_local_bytes: eventBytes,
    attachments,
    categories: { delivery: parts.delivery, report: other, unreferenced },
    reclaimable: archived ? parts.delivery : NO_FILES,
    superseded: parts.superseded ?? NO_FILES,
    unreferenced,
  };
}

function fixtureUsage(snapshot: Snapshot): StorageUsage {
  const projects = Object.values(snapshot.state.projects).map((project, index) => {
    const deliveries = Object.keys(project.deliveries).length + 2;
    const delivery: UsageTally = {
      count: deliveries * 4,
      bytes: deliveries * 612_000 + index * 37_000,
      local_bytes: index === 0 ? deliveries * 250_000 : deliveries * 612_000 + index * 37_000,
    };
    const archived = project.summary.archived;
    return {
      project: project.summary.slug,
      title: project.summary.title,
      archived,
      ...usageNumbers(
        210_000 + index * 86_000,
        {
          delivery,
          other: { count: 3, bytes: 96_000, local_bytes: 96_000 },
          superseded: index === 0 && !archived ? { count: 21, bytes: 3_100_000, local_bytes: 900_000 } : NO_FILES,
          unreferenced: index === 1 ? { count: 2, bytes: 48_000, local_bytes: 48_000 } : NO_FILES,
        },
        archived,
      ),
    };
  });
  projects.push({
    project: "launch-2025",
    title: "Launch site 2025",
    archived: true,
    ...usageNumbers(
      1_240_000,
      {
        delivery: { count: 64, bytes: 41_800_000, local_bytes: 41_800_000 },
        other: { count: 9, bytes: 730_000, local_bytes: 730_000 },
      },
      true,
    ),
  });
  projects.sort((a, b) => b.total_bytes - a.total_bytes || a.project.localeCompare(b.project));
  const add = (a: UsageTally, b: UsageTally): UsageTally => ({
    count: a.count + b.count,
    bytes: a.bytes + b.bytes,
    local_bytes: a.local_bytes + b.local_bytes,
  });
  const total = projects.reduce<UsageNumbers>(
    (sum, project) => ({
      total_bytes: sum.total_bytes + project.total_bytes,
      total_local_bytes: sum.total_local_bytes + project.total_local_bytes,
      event_bytes: sum.event_bytes + project.event_bytes,
      event_local_bytes: sum.event_local_bytes + project.event_local_bytes,
      attachments: add(sum.attachments, project.attachments),
      categories: {},
      reclaimable: add(sum.reclaimable, project.reclaimable),
      superseded: add(sum.superseded, project.superseded),
      unreferenced: add(sum.unreferenced, project.unreferenced),
    }),
    usageNumbers(0, { delivery: NO_FILES }, false),
  );
  return { evaluated_at: new Date().toISOString(), superseded_after_days: 30, total, projects };
}

function findDecision(
  snapshot: Snapshot,
  askId: string,
): { project: ProjectState; ask: DecisionState; need?: NeedsYouItem } | undefined {
  for (const project of Object.values(snapshot.state.projects)) {
    const ask = project.decisions[askId];
    if (!ask) continue;
    const need = snapshot.needs.find((item) => item.source === askId);
    return need ? { project, ask, need } : { project, ask };
  }
  return undefined;
}

function releaseAfter(project: ProjectState, node: string): string[] {
  return Object.values(project.features)
    .filter((item) => item.depends_on.includes(node))
    .map((item) => item.node);
}

function digest(n: number): string {
  return n.toString(16).padStart(2, "0").repeat(32);
}

function ulid(n: number): string {
  return `01J${String(Math.floor(n)).padStart(23, "0")}`;
}

let revisionCounter = 0xb0;

function nextRevision(): string {
  revisionCounter = (revisionCounter + 1) % 256;
  return digest(revisionCounter);
}

const REPORT_TEXT: Record<string, { mime: string; text?: string }> = {
  ...SHOWCASE_BLOBS,
  [digest(0x8d)]: { mime: "text/plain", text: RECEIPT_FREE_EXCERPT },
  [digest(0x8e)]: {
    mime: "text/plain",
    text: [
      "$ cargo test -p agendar-core --test checks receipt_free",
      "   Compiling agendar-core v0.1.0",
      "    Finished `test` profile [unoptimized] target(s) in 11.84s",
      "     Running tests/checks.rs",
      "",
      "running 2 tests",
      "test a_receipt_free_delivery_lists_no_criteria ... ok",
      "test a_receipt_free_delivery_reaches_review ... ok",
      "",
      "test result: ok. 2 passed; 0 failed; 0 ignored",
    ].join("\n"),
  },
  [digest(0x8f)]: {
    mime: "text/plain",
    text: [
      "$ cargo test -p agendar-core --test checks receipt_free",
      "    Finished `test` profile [unoptimized] target(s) in 10.02s",
      "     Running tests/checks.rs",
      "",
      "running 2 tests",
      "test a_receipt_free_delivery_reaches_review ... ok",
      "test a_receipt_free_delivery_lists_no_criteria ... FAILED",
      "",
      "test result: FAILED. 1 passed; 1 failed; 0 ignored",
    ].join("\n"),
  },
  [digest(0x81)]: {
    mime: "text/plain",
    text: [
      '$ shelf search --author "Mark Twain"',
      "1  The Adventures of Huckleberry Finn",
      "2  The Prince and the Pauper",
      "3  A Connecticut Yankee in King Arthur's Court",
      "",
      "4 books · 38ms · alias table hit",
    ].join("\n"),
  },
  [digest(0x83)]: {
    mime: "text/html",
    text: [
      "<h1>Alias search v2</h1>",
      "<p>Pen names resolve to the real author before the query runs.</p>",
      '<p class="unproven">Speed on a 100k-book library is not proven yet.</p>',
    ].join("\n"),
  },
};

function findDelivery(
  snapshot: Snapshot,
  deliveryId: string,
): { project: ProjectState; delivery: DeliveryState } | undefined {
  for (const project of Object.values(snapshot.state.projects)) {
    const delivery = project.deliveries[deliveryId];
    if (delivery) return { project, delivery };
  }
  return undefined;
}

export function createFixtureTransport(dataset: "test" | "showcase" = "test"): Transport {
  const snapshot = dataset === "showcase" ? buildShowcaseSnapshot() : buildFixtureSnapshot();
  if (typeof window !== "undefined") {
    const layoutParam = new URLSearchParams(window.location.search).get("layout");
    if (layoutParam === "studio" || layoutParam === "standard") {
      snapshot.preferences.layout = layoutParam;
    }
    const params = new URLSearchParams(window.location.search);
    const langParam = params.get("lang");
    if (langParam === "en" || langParam === "zh-Hans" || langParam === "zh-Hant") snapshot.preferences.language = langParam;
    const themeParam = params.get("theme");
    if (themeParam === "light" || themeParam === "dark") snapshot.preferences.theme = themeParam;
    const agentsParam = params.get("agents");
    const agendar = snapshot.state.projects.agendar;
    if ((agentsParam === "base" || agentsParam === "full") && agendar) {
      seedAgentsFixture(agendar, snapshot.state.evaluated_at, agentsParam === "full");
      if (agendar.stats) agendar.stats.running_elapsed_ms = 720000;
    }
    const lantern = snapshot.state.projects.lantern;
    if (dataset === "showcase" && agentsParam === "full" && lantern) {
      seedShowcaseAgents(lantern, snapshot.state.evaluated_at);
    }
  }
  if (typeof window !== "undefined") {
    const scenario = new URLSearchParams(window.location.search).get("resources");
    if (scenario) seedResources(snapshot, scenario);
  }
  const listeners = new Map<string, Set<(payload: unknown) => void>>();
  const tokens = new Map<
    string,
    { askId: string; optionId: string; label: string; expiresAt: number }
  >();
  const approvals = new Map<string, unknown>();
  const drops = new Map<string, { command: string; payload: string; data: unknown }>();
  let tokenCounter = 0;
  const mailbox = new FixtureMailbox(ulid);
  const wake = new FixtureWake(ulid);
  const linked = ["agendar"];

  function emit(event: string, payload: unknown): void {
    for (const handler of listeners.get(event) ?? []) handler(payload);
  }

  function publish(
    project: string,
    batch: ChangedEvent["batch"],
    pulses: ChangedEvent["pulses"] = [],
  ): void {
    snapshot.generation += 1;
    if (dataset === "test") snapshot.state.evaluated_at = new Date().toISOString();
    snapshot.local.received_at = snapshot.state.evaluated_at;
    emit("agendar://changed", {
      v: 1,
      epoch: snapshot.epoch,
      generation: snapshot.generation,
      event_set_digest: snapshot.state.event_set_digest,
      as_of: snapshot.state.evaluated_at,
      projects: [project],
      pulses,
      batch,
    } satisfies ChangedEvent);
  }

  function dropNeed(need: NeedsYouItem): void {
    snapshot.needs = snapshot.needs.filter((item) => item.id !== need.id);
    const project = snapshot.state.projects[need.project];
    if (!project) return;
    project.needs_you = project.needs_you.filter((item) => item.id !== need.id);
    project.summary.needs_count = project.needs_you.length;
  }

  function refuse(code: string, message: string, field?: string): ApiEnvelope<never> {
    return {
      v: 1,
      ok: false,
      error: { code, message, ...(field ? { field } : {}), hint: "Refresh the project.", retryable: false },
    };
  }

  function ownerSteps(
    command: string,
    input: Record<string, unknown>,
    verb: string,
    check: (feature: FeatureState) => [string, string] | null,
    apply: (feature: FeatureState, event: string, at: string, note: string) => void,
  ): ApiEnvelope<unknown> {
    const { request_id: requestId, ...rest } = input as { request_id?: string };
    const payload = JSON.stringify(rest);
    const replay = drops.get(String(requestId));
    if (replay) {
      return replay.command === command && replay.payload === payload
        ? ok(replay.data)
        : refuse("E_REQUEST_CONFLICT", "This request id was already used with different input.");
    }
    const project = snapshot.state.projects[String(input.project)];
    if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
    const nodes = Array.isArray(input.nodes) ? input.nodes.map(String) : [];
    if (!nodes.length) return refuse("E_VALIDATION", `Name at least one step to ${verb}.`, "/nodes");
    for (const [index, node] of nodes.entries()) {
      const feature = project.features[node];
      if (!feature) return refuse("E_NOT_FOUND", `Feature ${node} was not found.`);
      if (nodes.indexOf(node) !== index) {
        return refuse("E_VALIDATION", `${node} is listed twice.`, `/nodes/${index}`);
      }
      const refused = check(feature);
      if (refused) return refuse("E_VALIDATION", refused[1], `/nodes/${index}`);
    }
    const note = typeof input.note === "string" ? input.note.trim() : "";
    const at = new Date().toISOString();
    const eventIds = nodes.map((node, index) => {
      const feature = project.features[node]!;
      const event = ulid(Date.now() + index);
      apply(feature, event, at, note);
      delete feature.untouched;
      delete feature.claim;
      delete feature.phase;
      delete feature.eta;
      return event;
    });
    const data = { event_ids: eventIds };
    drops.set(String(requestId), { command, payload, data });
    publish(project.summary.slug, "local");
    return ok(data);
  }

  function mailResult<T>(project: string, result: MailResult<T>): ApiEnvelope<unknown> {
    if (isRefusal(result)) return refuse(result.refused.code, result.refused.message, result.refused.field);
    publish(project, "local");
    return ok(result);
  }

  async function invoke(command: string, request: unknown): Promise<unknown> {
    const input = (request ?? {}) as Record<string, unknown>;
    switch (command) {
      case "report_annotations": {
        const project = String(input.project ?? "");
        const sha256 = String(input.doc_sha256 ?? "");
        return ok(reportAnnotations(snapshot.state.projects[project], sha256));
      }
      case "mail_post": {
        const mail = input as unknown as MailPostRequest;
        const result = mailbox.post(snapshot.state.projects[mail.project], mail, snapshot.state.projects);
        if (!isRefusal(result) && mail.handoff && mail.handoff.to_project !== mail.project) publish(mail.handoff.to_project, "local");
        return mailResult(mail.project, result);
      }
      case "mail_edit": {
        const mail = input as unknown as MailEditRequest;
        return mailResult(mail.project, mailbox.edit(snapshot.state.projects[mail.project], mail));
      }
      case "mail_react": {
        const mail = input as unknown as MailReactRequest;
        return mailResult(mail.project, mailbox.react(snapshot.state.projects[mail.project], mail));
      }
      case "mail_set_status": {
        const mail = input as unknown as MailSetStatusRequest;
        return mailResult(mail.project, mailbox.setStatus(snapshot.state.projects[mail.project], mail));
      }
      case "mail_archive": {
        const mail = input as unknown as MailArchiveRequest;
        return mailResult(mail.project, mailbox.archive(snapshot.state.projects[mail.project], mail));
      }
      case "mail_delete": {
        const mail = input as unknown as MailDeleteRequest;
        return mailResult(mail.project, mailbox.remove(snapshot.state.projects[mail.project], mail));
      }
      case "mail_mark_read": {
        const mail = input as unknown as MailMarkReadRequest;
        return mailResult(mail.project, mailbox.markRead(snapshot.state.projects[mail.project], mail));
      }
      case "mail_set_tags": {
        const mail = input as unknown as MailSetTagsRequest;
        return mailResult(mail.project, mailbox.setTags(snapshot.state.projects[mail.project], mail));
      }
      case "mail_handoff_action": {
        const mail = input as unknown as MailHandoffActionRequest;
        const result = mailbox.handoffAction(snapshot.state.projects, mail);
        if (!isRefusal(result)) {
          const handoff = Object.values(snapshot.state.projects)
            .flatMap((project) => Object.values(project.mail ?? {}))
            .flatMap((thread) => thread.outgoing_handoffs ?? [])
            .find((item) => item.id === mail.handoff_id);
          const other = handoff ? (handoff.from_project === mail.project ? handoff.to_project : handoff.from_project) : undefined;
          if (other && other !== mail.project) publish(other, "local");
        }
        return mailResult(mail.project, result);
      }
      case "mail_merge_tags": {
        const mail = input as unknown as MailMergeTagsRequest;
        return mailResult(mail.project, mailbox.mergeTags(snapshot.state.projects[mail.project], mail));
      }
      case "request_wake": {
        const wakeRequest = input as unknown as RequestWakeRequest;
        return mailResult(wakeRequest.project, wake.request(snapshot.state.projects[wakeRequest.project], wakeRequest));
      }
      case "get_wake_config":
        return ok(wake.read(linked));
      case "list_standalone_plugins":
        return ok({ packs: [], warnings: [], attachments: fixturePluginAttachments });
      case "set_plugin_attachment": {
        const request = input as unknown as SetPluginAttachmentRequest;
        const index = fixturePluginAttachments.findIndex((item) => item.theme === request.theme && item.slot === request.slot);
        if (index >= 0) fixturePluginAttachments.splice(index, 1);
        if (request.plugin) fixturePluginAttachments.push({ theme: request.theme, slot: request.slot, plugin: request.plugin });
        return ok({ packs: [], warnings: [], attachments: fixturePluginAttachments });
      }
      case "remove_standalone_plugin":
        return ok({ packs: [], warnings: [], attachments: fixturePluginAttachments });
      case "list_theme_packs": {
        const injected =
          typeof window !== "undefined"
            ? (window as { __AGENDAR_DEV_PACKS__?: unknown }).__AGENDAR_DEV_PACKS__
            : undefined;
        return ok({ packs: Array.isArray(injected) ? injected : [], warnings: [] });
      }
      case "set_wake_config": {
        const result = wake.write(input as unknown as SetWakeConfigRequest, linked);
        return isRefusal(result) ? refuse(result.refused.code, result.refused.message, result.refused.field) : ok(result);
      }
      case "get_snapshot":
        return ok(snapshot);
      case "get_setup_locations":
        return ok({ locations: [] });
      case "open_report":
      case "open_release":
        return ok({ opened: true });
      case "open_url": {
        const url = typeof input.url === "string" ? input.url : "";
        if (!url.startsWith("https://")) {
          return refuse("E_VALIDATION", "Only a well-formed https URL may be opened.", "/url");
        }
        if (typeof window !== "undefined") {
          window.open(url, "_blank", "noopener,noreferrer");
        }
        return ok({ opened: true });
      }
      case "check_updates": {
        if (!snapshot.update || snapshot.preferences.update_check === false) {
          return {
            v: 1,
            ok: false,
            error: { code: "E_POLICY", message: "Update checks are turned off.", hint: "", retryable: false },
          };
        }
        const before = snapshot.update;
        snapshot.update = { ...before, checking: true };
        emit("agendar://update", { v: 1, phase: "started", update: snapshot.update });
        await new Promise((done) => setTimeout(done, 1500));
        const newer = !before.available;
        snapshot.update = {
          ...before,
          checking: false,
          latest: newer ? "0.2.0" : before.current,
          available: newer && before.channel === "release",
          checked_at: new Date().toISOString(),
        };
        emit("agendar://update", { v: 1, phase: "finished", update: snapshot.update });
        return ok({ update: snapshot.update });
      }
      case "get_bindings":
        return ok(fixtureBindings(false));
      case "set_binding":
        if (input.action === "bind_all") return ok(fixtureBindings(true));
        return ok({ binding: { harness: "cursor", kind: "mcp", state: "bound", found: true, detail: "" } });
      case "skill":
        return ok({
          skill: {
            version: "0.2.0",
            sha256: "a".repeat(64),
            local: {
              path: "~/Library/Application Support/dev.agendar.app/skills/agendar",
              state: input.action === "install" ? "current" : "stale",
            },
            agents: [
              { agent: "claude", path: "~/.claude/skills/agendar", state: "linked" },
              { agent: "agents", path: "~/.agents/skills/agendar", state: "other_install" },
              { agent: "agy", path: "~/.gemini/config/skills/agendar", state: "no_agent" },
            ],
          },
        });
      case "test_notice":
        return ok({ sent: true });
      case "get_local_config":
        return ok({
          vault: "/srv/fixture/Agendar",
          data_dir: "/srv/fixture/agendar-data",
          config_revision: "0".repeat(64),
          repos: { "/srv/fixture/code/agendar": "agendar" },
          codex_bin: null,
          cli_path: "/Applications/Agendar.app/Contents/MacOS/agendar",
          app_version: "0.1.0",
        });
      case "get_storage_usage":
        return ok(fixtureUsage(snapshot));
      case "get_project": {
        const project = snapshot.state.projects[String(input.project)];
        if (!project) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_NOT_FOUND",
              message: `Project ${String(input.project)} was not found.`,
              hint: "Pick a project from the sidebar.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        return ok({ project, graph: buildFixtureGraph(project) });
      }
      case "search": {
        const text = String(input.text ?? "").toLowerCase();
        const matches = (value: string) => value.toLowerCase().includes(text);
        const needs = snapshot.needs.filter(
          (item) => matches(item.question) || matches(item.project),
        );
        const projects = Object.values(snapshot.state.projects)
          .map((project) => project.summary)
          .filter(
            (summary) =>
              matches(summary.slug) ||
              matches(summary.title) ||
              Object.values(snapshot.state.projects[summary.slug]?.features ?? {}).some(
                (feature) => matches(feature.title),
              ),
          );
        return ok({ needs, projects });
      }
      case "prepare_answer": {
        const askId = String(input.ask_id ?? "");
        const found = findDecision(snapshot, askId);
        if (!found) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_WITHDRAWN",
              message: "Decision was withdrawn or superseded.",
              hint: "Open the current card.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (input.expected_decision_revision !== found.ask.revision) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_STALE_ANSWER",
              message: "Answer is no longer current.",
              hint: "Refresh the card before answering.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const option = found.ask.card.options.find((item) => item.id === input.option_id);
        if (!option) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "That option does not belong to this card.",
              field: "/option_id",
              hint: "Pick an option shown on the card.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        tokenCounter += 1;
        const token = `fixture-token-${tokenCounter}`;
        const expiresAt = Date.now() + 60_000;
        tokens.set(token, {
          askId,
          optionId: option.id,
          label: option.label,
          expiresAt,
        });
        const risk = cardRisk(found.ask.card);
        const data: PrepareAnswerData = {
          token,
          expires_at: new Date(expiresAt).toISOString(),
          risk,
          label: option.label,
          receipt: {
            preview: true,
            ask: askId,
            node: found.ask.node,
            source: "human",
            chose: option,
            ruled_out: found.ask.card.options.filter((item) => item.id !== option.id),
            done_when: found.ask.card.done_when,
            ...(option.eta ? { expected_eta: option.eta } : {}),
          },
          guard: risk === "easy" ? "easy" : risk === "costly" ? "choose" : "confirm",
        };
        return ok(data);
      }
      case "answer_decision": {
        const token = String(input.token ?? "");
        const prepared = tokens.get(token);
        if (!prepared || prepared.expiresAt < Date.now()) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_STALE_ANSWER",
              message: "Answer is no longer current.",
              hint: "Refresh the card before answering.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (input.echo_label !== prepared.label) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_STALE_ANSWER",
              message: "The chosen action changed.",
              field: "/echo_label",
              hint: "Pick the option again.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const found = findDecision(snapshot, prepared.askId);
        if (!found) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_WITHDRAWN",
              message: "Decision was withdrawn or superseded.",
              hint: "Open the current card.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const option = found.ask.card.options.find((item) => item.id === prepared.optionId);
        if (!option) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "That option does not belong to this card.",
              field: "/token",
              hint: "Pick an option shown on the card.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        tokens.delete(token);
        const receiptId = `01J${String(Date.now()).padStart(23, "0").slice(0, 23)}`;
        const receipt: Receipt = {
          id: receiptId,
          ask: found.ask.id,
          node: found.ask.node,
          source: "human",
          chose: option,
          ruled_out: found.ask.card.options.filter((item) => item.id !== option.id),
          done_when: found.ask.card.done_when,
          ...(option.eta ? { expected_eta: option.eta } : {}),
          created_at: new Date().toISOString(),
        };
        found.ask.lifecycle = "answered";
        found.ask.effective_receipt = receiptId;
        found.ask.answer_history = [...found.ask.answer_history, receiptId];
        found.project.receipts[receiptId] = receipt;
        for (const item of Object.values(found.project.features)) {
          if (item.waits_on.includes(`decision:${found.ask.id}`)) {
            item.gate = "open";
            item.waits_on = item.waits_on.filter((ref) => ref !== `decision:${found.ask.id}`);
          }
        }
        if (found.need) dropNeed(found.need);
        const released = releaseAfter(found.project, found.ask.node);
        const at = new Date().toISOString();
        const pulses: ChangedEvent["pulses"] = [];
        for (const node of released) {
          const feature = found.project.features[node];
          if (!feature) continue;
          const pulseId = ulid(Date.now() + pulses.length + 1);
          feature.progress = "doing";
          feature.gate = "open";
          feature.paused = false;
          feature.liveness = "live";
          feature.session = FIXTURE_STARTED_SESSION;
          feature.last_pulse = pulseId;
          pulses.push({
            id: pulseId,
            project: found.project.summary.slug,
            node,
            host: snapshot.local.host,
            event_ts: at,
          });
        }
        if (pulses.length) {
          found.project.sessions[FIXTURE_STARTED_SESSION] = {
            id: FIXTURE_STARTED_SESSION,
            host: snapshot.local.host,
            harness: "claude_code",
            last_event: pulses[0]!.id,
            last_event_ts: at,
            current_node: pulses[0]!.node,
            liveness: "live",
            stalled_on: [],
          };
          found.project.summary.active_agents += 1;
        }
        publish(found.project.summary.slug, "local", pulses);
        emit("agendar://unblock", {
          v: 1,
          answer_id: receiptId,
          project: found.project.summary.slug,
          from: `feature:${found.ask.node}`,
          released,
          phase: "answered",
        });
        const data: AnswerDecisionData = {
          event_id: receiptId,
          receipt,
          awaiting_ack: true,
          released,
        };
        return ok(data);
      }
      case "resolve_rescue": {
        const itemId = String(input.item_id ?? "");
        const need = snapshot.needs.find((item) => item.id === itemId);
        if (!need) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_WITHDRAWN",
              message: "Rescue item is no longer current.",
              hint: "Refresh the brief.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (input.expected_rescue_revision !== need.revision) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_STALE_ANSWER",
              message: "Answer is no longer current.",
              hint: "Refresh the card before acting.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (input.action !== "handoff" && input.action !== "pause") {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "Unknown rescue action.",
              field: "/action",
              hint: "Choose hand off or pause.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const project = snapshot.state.projects[need.project];
        const feature: FeatureState | undefined = need.node
          ? project?.features[need.node]
          : undefined;
        if (feature) {
          if (input.action === "pause") {
            feature.paused = true;
            feature.gate = "awaiting_decision";
          } else {
            feature.gate = "open";
            feature.liveness = "quiet";
          }
        }
        dropNeed(need);
        if (project) publish(project.summary.slug, "local");
        return ok({ event_id: `01J${String(Date.now()).padStart(23, "0").slice(0, 23)}` });
      }
      case "review_delivery": {
        const verdict = input.verdict;
        if (verdict !== "accept" && verdict !== "send_back") {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "Unknown review verdict.",
              field: "/verdict",
              hint: "Accept or send back.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const found = findDelivery(snapshot, String(input.delivery_id ?? ""));
        if (!found) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_WITHDRAWN",
              message: "Delivery is no longer current.",
              hint: "Refresh the brief.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (input.expected_delivery_revision !== found.delivery.revision) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_STALE_ANSWER",
              message: "The delivery changed since it was shown.",
              hint: "Review the refreshed evidence.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const comments = Array.isArray(input.comments) ? input.comments : [];
        if (comments.length && verdict !== "send_back") {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "Comments are only allowed when sending a delivery back.",
              field: "/comments",
              hint: "Remove the comments or send it back.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (verdict === "send_back") {
          const reason = String(input.reason ?? "").trim();
          if (!reason && !comments.length) {
            return {
              v: 1,
              ok: false,
              error: {
                code: "E_VALIDATION",
                message: "A send-back needs a reason.",
                field: "/reason",
                hint: "Write what should change.",
                retryable: false,
              },
            } satisfies ApiEnvelope<never>;
          }
        }
        const reviewEvent = ulid(Date.now());
        found.delivery.review = verdict === "accept" ? "accepted" : "sent_back";
        found.delivery.review_event = reviewEvent;
        found.delivery.revision = digest(Date.now() % 256);
        const need = snapshot.needs.find((item) => item.source === found.delivery.id);
        if (need) dropNeed(need);
        found.project.needs_you = found.project.needs_you.filter(
          (item) => item.source !== found.delivery.id,
        );
        found.project.summary.needs_count = found.project.needs_you.length;
        if (verdict === "accept") {
          for (const item of Object.values(found.project.features)) {
            if (item.depends_on.includes(found.delivery.node) && item.gate === "awaiting_upstream") {
              item.gate = "open";
            }
          }
        }
        publish(found.project.summary.slug, "local");
        return ok({ event_id: reviewEvent, released: releaseAfter(found.project, found.delivery.node) });
      }
      case "set_rule": {
        const project = snapshot.state.projects[String(input.project)];
        if (!project) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_NOT_CONFIGURED",
              message: "That project is not available.",
              hint: "Pick a project from the sidebar.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const rule = input.rule as RuleState["value"] | undefined;
        if (!rule || !rule.rule_id || !rule.text) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "A rule needs an id and text.",
              field: "/rule",
              hint: "Write the rule first.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const index = project.rules.findIndex((entry) => entry.value.rule_id === rule.rule_id);
        const expected = index >= 0 ? project.rules[index]?.revision : undefined;
        if (expected !== undefined && input.expected_revision !== expected) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_STALE_ANSWER",
              message: "The rule changed since it was shown.",
              hint: "Refresh before saving.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const next: RuleState = { value: rule, revision: digest(0x53) };
        if (index >= 0) project.rules[index] = next;
        else project.rules.push(next);
        publish(project.summary.slug, "local");
        return ok({ event_id: ulid(Date.now()) });
      }
      case "set_policy": {
        const project = snapshot.state.projects[String(input.project)];
        if (!project) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_NOT_CONFIGURED",
              message: "That project is not available.",
              hint: "Pick a project from the sidebar.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (input.expected_revision !== project.policy.revision) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_STALE_ANSWER",
              message: "The policy changed since it was shown.",
              hint: "Refresh before saving.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const policy = input.policy as PolicySet | undefined;
        if (!policy || !policy.cells || !policy.budget) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "A policy needs cells and a budget.",
              field: "/policy",
              hint: "Reload the panel and try again.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const locked: PolicySet = {
          ...policy,
          cells: {
            ...policy.cells,
            irreversible_local: "ask",
            irreversible_wide: "ask",
          },
        };
        project.policy = { value: locked, revision: nextRevision() };
        publish(project.summary.slug, "local");
        return ok({ event_id: ulid(Date.now()) });
      }
      case "update_project": {
        const project = snapshot.state.projects[String(input.project)];
        if (!project) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_NOT_CONFIGURED",
              message: "That project is not available.",
              hint: "Pick a project from the sidebar.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const expected = (input.expected_fields ?? {}) as Record<string, string>;
        for (const [field, revision] of Object.entries(expected)) {
          if (project.field_revisions[field] !== revision) {
            return {
              v: 1,
              ok: false,
              error: {
                code: "E_STALE_ANSWER",
                message: `The ${field} field changed since it was shown.`,
                hint: "Refresh before saving.",
                retryable: false,
              },
            } satisfies ApiEnvelope<never>;
          }
        }
        const patch = (input.patch ?? {}) as Record<string, unknown>;
        if (!Object.keys(patch).length) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "Nothing to update.",
              hint: "Change a field first.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (patch.goal !== undefined) {
          const goal = String(patch.goal).trim();
          if (!goal || [...goal].length > 160) {
            return {
              v: 1,
              ok: false,
              error: {
                code: "E_VALIDATION",
                message: "A goal needs 1–160 characters.",
                field: "/patch/goal",
                hint: "Shorten the goal and save again.",
                retryable: false,
              },
            } satisfies ApiEnvelope<never>;
          }
          project.summary.goal = goal;
        }
        if (patch.title !== undefined) project.summary.title = String(patch.title);
        if (patch.brief !== undefined) project.summary.brief = String(patch.brief);
        for (const field of Object.keys(patch)) project.field_revisions[field] = nextRevision();
        publish(project.summary.slug, "local");
        return ok({ event_id: ulid(Date.now()) });
      }
      case "update_feature": {
        const project = snapshot.state.projects[String(input.project)];
        const feature = project?.features[String(input.node)];
        if (!project || !feature) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_NOT_FOUND",
              message: "That step is not projected.",
              hint: "Refresh the project.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const expected = (input.expected_fields ?? {}) as Record<string, string>;
        for (const [field, revision] of Object.entries(expected)) {
          if (feature.field_revisions[field] !== revision) {
            return {
              v: 1,
              ok: false,
              error: {
                code: "E_STALE_ANSWER",
                message: `The ${field} field changed since it was shown.`,
                hint: "Refresh before saving.",
                retryable: false,
              },
            } satisfies ApiEnvelope<never>;
          }
        }
        const patch = (input.patch ?? {}) as Record<string, unknown>;
        const event = ulid(Date.now());
        if (patch.title !== undefined) {
          const title = String(patch.title).trim();
          if (!title || [...title].length > 80) {
            return {
              v: 1,
              ok: false,
              error: {
                code: "E_VALIDATION",
                message: "A feature title needs 1–80 characters.",
                field: "/patch/title",
                hint: "Shorten the title and save again.",
                retryable: false,
              },
            } satisfies ApiEnvelope<never>;
          }
          feature.title = title;
          feature.field_sources.title = event;
          feature.field_revisions.title = nextRevision();
        }
        if (patch.deadline !== undefined) {
          const update = patch.deadline as { op?: string; value?: string };
          if (update.op === "clear") {
            delete feature.deadline;
          } else if (update.op === "set" && update.value && !Number.isNaN(Date.parse(update.value))) {
            feature.deadline = new Date(update.value).toISOString();
          } else {
            return {
              v: 1,
              ok: false,
              error: {
                code: "E_VALIDATION",
                message: "A deadline update is set or clear.",
                field: "/patch/deadline",
                hint: "Use a date and time.",
                retryable: false,
              },
            } satisfies ApiEnvelope<never>;
          }
          feature.field_sources.deadline = event;
          feature.field_revisions.deadline = nextRevision();
        }
        if (patch.priority !== undefined) {
          const priority = Number(patch.priority);
          if (!Number.isInteger(priority) || priority < 0 || priority > 3) {
            return {
              v: 1,
              ok: false,
              error: {
                code: "E_VALIDATION",
                message: "Priority is 0 (highest) to 3.",
                field: "/patch/priority",
                hint: "Use a whole number from 0 to 3.",
                retryable: false,
              },
            } satisfies ApiEnvelope<never>;
          }
          feature.priority = priority;
          feature.field_sources.priority = event;
          feature.field_revisions.priority = nextRevision();
        }
        delete feature.untouched;
        publish(project.summary.slug, "local");
        return ok({ event_id: event });
      }
      case "drop_steps":
        return ownerSteps(command, input, "drop", (feature) => {
          if (feature.progress === "dropped") return ["already_dropped", `${feature.node} is already dropped.`];
          if (feature.progress === "done" || feature.progress === "verified") {
            return ["already_finished", `${feature.node} is already finished.`];
          }
          return null;
        }, (feature, event, at, note) => {
          feature.progress = "dropped";
          feature.owner_drop = { event, at, ...(note ? { note } : {}) };
        });
      case "close_steps": {
        const reason = input.reason === "completed" || input.reason === "superseded" ? input.reason : null;
        if (!reason) return refuse("E_VALIDATION", "reason is completed or superseded.", "/reason");
        const supersededBy = typeof input.superseded_by === "string" ? input.superseded_by : undefined;
        if (supersededBy && reason !== "superseded") {
          return refuse("E_VALIDATION", "superseded_by applies only to reason superseded.", "/superseded_by");
        }
        return ownerSteps(command, input, "close", (feature) => {
          if (feature.node === supersededBy) return ["supersedes_itself", `${feature.node} cannot be superseded by itself.`];
          if (feature.progress === "done" || feature.progress === "verified") {
            return ["already_finished", `${feature.node} is already finished.`];
          }
          if (feature.progress === "dropped" && reason === "superseded") {
            return ["already_dropped", `${feature.node} is already dropped.`];
          }
          return null;
        }, (feature, event, at, note) => {
          feature.progress = reason === "completed" ? "done" : "dropped";
          delete feature.owner_drop;
          feature.owner_close = {
            event,
            at,
            reason,
            ...(supersededBy ? { superseded_by: supersededBy } : {}),
            ...(note ? { note } : {}),
          };
        });
      }
      case "reopen_steps":
        return ownerSteps(command, input, "reopen", (feature) => {
          const abandoned = feature.progress === "doing" && feature.claim !== undefined && feature.claim.state !== "held";
          if (feature.progress === "dropped" || feature.owner_close || abandoned) return null;
          if (feature.progress === "done" || feature.progress === "verified") {
            return ["already_finished", `${feature.node} is already finished.`];
          }
          if (feature.progress === "doing") return ["still_held", `${feature.node} is still held by its agent.`];
          return ["not_closed", `${feature.node} is already planned.`];
        }, (feature) => {
          feature.progress = "planned";
          delete feature.owner_drop;
          delete feature.owner_close;
          delete feature.attempt;
          delete feature.session;
        });
      case "track_window": {
        const { request_id: requestId, ...rest } = input as { request_id?: string };
        const payload = JSON.stringify(rest);
        const replay = drops.get(String(requestId));
        if (replay) {
          return replay.command === command && replay.payload === payload
            ? ok(replay.data)
            : refuse("E_REQUEST_CONFLICT", "This request id was already used with different input.");
        }
        const project = snapshot.state.projects[String(input.project)];
        if (!project) return refuse("E_NOT_FOUND", "That project is not projected.");
        const node = String(input.node ?? "");
        const title = String(input.title ?? "").trim();
        if (!title || title.length > 80) return refuse("E_VALIDATION", "A step title must be 1..=80 characters.", "/title");
        if (project.features[node]) return refuse("E_VALIDATION", `Step ${node} already exists.`, "/node");
        const template = Object.values(project.features)[0];
        if (!template) return refuse("E_NOT_FOUND", "That project has no step to model a new one on.");
        const feature: FeatureState = { ...structuredClone(template), node, title, progress: "planned" };
        for (const field of ["attempt", "session", "eta", "claim", "phase", "owner_drop", "owner_close", "untouched"] as const) {
          delete (feature as unknown as Record<string, unknown>)[field];
        }
        project.features[node] = feature;
        const event = ulid(Date.now());
        const data = { event_id: event };
        drops.set(String(requestId), { command, payload, data });
        publish(project.summary.slug, "local");
        return ok(data);
      }
      case "read_report": {
        const blob = input.blob as { sha256?: string; ext?: string } | undefined;
        const sha256 = String(blob?.sha256 ?? "");
        const known = REPORT_TEXT[sha256];
        if (known) return ok({ mime: known.mime, text: known.text, sha256 });
        if (!/^[0-9a-f]{64}$/.test(sha256)) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "That blob reference is not readable.",
              hint: "Refresh the delivery.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        return ok({ mime: "image/png", media_token: sha256, sha256 });
      }
      case "approve_check": {
        if (input.consent !== true) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "Approving a check needs explicit consent.",
              field: "/consent",
              hint: "Review the argv, then approve it.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const expected = String(input.expected_approval_revision ?? "");
        if (!/^[0-9a-f]{64}$/.test(expected)) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "The approval revision must be a SHA-256 precondition.",
              field: "/expected_approval_revision",
              hint: "Refresh the delivery and approve the profile again.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const approvalId = (approvals.size + 1).toString(16).padStart(64, "0");
        approvals.set(approvalId, input.profile ?? {});
        return ok({ approval_id: approvalId });
      }
      case "run_check": {
        const approvalId = String(input.approval_id ?? "");
        if (!approvals.has(approvalId)) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_UNAPPROVED",
              message: "That check has not been approved.",
              hint: "Approve the exact argv and cwd first.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (String(input.expected_approval_revision ?? "") !== approvalId) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_STALE_ANSWER",
              message: "The approval changed since it was shown.",
              hint: "Approve the exact argv and cwd again.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const found = findDelivery(snapshot, String(input.delivery_id ?? ""));
        if (!found) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_WITHDRAWN",
              message: "Delivery is no longer current.",
              hint: "Refresh the brief.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        if (input.expected_delivery_revision !== found.delivery.revision) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_STALE_ANSWER",
              message: "The delivery changed since it was shown.",
              hint: "Review the refreshed evidence.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const criterion = found.delivery.criteria.find(
          (entry) => entry.criterion.id === String(input.criterion ?? ""),
        );
        if (!criterion) {
          return {
            v: 1,
            ok: false,
            error: {
              code: "E_VALIDATION",
              message: "That criterion does not belong to this delivery.",
              field: "/criterion",
              hint: "Pick a criterion shown on the card.",
              retryable: false,
            },
          } satisfies ApiEnvelope<never>;
        }
        const observationId = ulid(Date.now());
        const result: CheckResult = "passed";
        criterion.seen_result = result;
        criterion.provenance = "seen";
        criterion.observation = observationId;
        criterion.observation_history = [...criterion.observation_history, observationId];
        criterion.observation_frontier = [observationId];
        criterion.conflict = criterion.agent_result === "failed";
        publish(found.project.summary.slug, "local");
        return ok({ observation_id: observationId, result });
      }
      case "set_preferences": {
        const theme = input.theme as Theme | undefined;
        if (theme) snapshot.preferences.theme = theme;
        if (typeof input.motion === "boolean") snapshot.preferences.motion = input.motion;
        if (typeof input.language === "string") {
          snapshot.preferences.language = input.language as NonNullable<typeof snapshot.preferences.language>;
        }
        if (typeof input.notifications === "boolean") snapshot.preferences.notifications = input.notifications;
        if (typeof input.notification_sound === "boolean") {
          snapshot.preferences.notification_sound = input.notification_sound;
        }
        if (typeof input.skin === "string") {
          const skin = input.skin;
          const valid =
            skin === "calm" ||
            skin === "cozy-studio" ||
            skin === "warm-paper" ||
            /^pack:[a-z0-9][a-z0-9_-]{0,47}$/.test(skin);
          if (!valid) return refuse("E_VALIDATION", "skin must be calm, cozy-studio, warm-paper or pack:<slug>.", "/skin");
          snapshot.preferences.skin = skin as SkinId;
        }
        if (typeof input.studio_mode === "string") {
          const mode = input.studio_mode;
          if (mode !== "off" && mode !== "strip" && mode !== "room") {
            return refuse("E_VALIDATION", "studio_mode must be off, strip or room.", "/studio_mode");
          }
          snapshot.preferences.studio_mode = mode;
        }
        if (typeof input.layout === "string") {
          const layout = input.layout;
          if (layout !== "standard" && layout !== "studio") {
            return refuse("E_VALIDATION", "layout must be standard or studio.", "/layout");
          }
          snapshot.preferences.layout = layout;
        }
        if (typeof input.studio_pack === "string") {
          const pack = input.studio_pack;
          const valid =
            pack === "auto" ||
            pack === "builtin:salon" ||
            /^pack:[a-z0-9][a-z0-9_-]{0,47}$/.test(pack);
          if (!valid) {
            return refuse(
              "E_VALIDATION",
              "studio_pack must be auto, builtin:salon or pack:<slug>.",
              "/studio_pack",
            );
          }
          snapshot.preferences.studio_pack = pack as NonNullable<typeof snapshot.preferences.studio_pack>;
        }
        if (typeof input.update_check === "boolean") {
          snapshot.preferences.update_check = input.update_check;
          if (snapshot.update) snapshot.update = { ...snapshot.update, enabled: input.update_check };
        }
        snapshot.preferences.revision = snapshot.preferences.revision
          .split("")
          .reverse()
          .join("");
        return ok({ preferences: snapshot.preferences });
      }
      case "dismiss_need": {
        const itemId = String(input.item_id);
        snapshot.preferences.dismissed = [...new Set([...(snapshot.preferences.dismissed ?? []), itemId])];
        snapshot.preferences.revision = snapshot.preferences.revision.split("").reverse().join("");
        return ok({ preferences: snapshot.preferences });
      }
      case "snooze_need": {
        const itemId = String(input.item_id);
        const until = String(input.until);
        const rows = [
          ...snapshot.needs,
          ...Object.values(snapshot.state.projects).flatMap((project) => project.needs_you),
        ];
        for (const row of rows) {
          if (row.id !== itemId) continue;
          if (Date.parse(until) > Date.now()) row.snoozed_until = until;
          else delete row.snoozed_until;
        }
        return ok({ event_id: "0".repeat(26), snoozed_until: until });
      }
      case "show_main":
      case "hide_popover":
      case "set_glass_regions":
        return ok({});
      case "window_chrome":
        return ok({ overlay_titlebar: false, material: "solid" });
      default:
        return notImplemented(command);
    }
  }

  return {
    invoke,
    async listen(event, handler) {
      const set = listeners.get(event) ?? new Set<(payload: unknown) => void>();
      set.add(handler as (payload: unknown) => void);
      listeners.set(event, set);
      return () => {
        set.delete(handler as (payload: unknown) => void);
      };
    },
  };
}

function fixtureBindings(all: boolean) {
  const bindings = [
    { harness: "claude_code", kind: "hooks", state: "bound", found: true, path: "~/.claude/settings.json", detail: "", older_path: true },
    { harness: "codex", kind: "hooks", state: "stale", found: true, path: "~/.codex/hooks.json", detail: "" },
    { harness: "cursor", kind: "mcp", state: "bound", found: true, path: "~/.cursor/mcp.json", detail: "" },
    { harness: "agy", kind: "mcp", state: "unreadable", found: true, path: "~/.gemini/config/mcp_config.json", detail: "" },
    { harness: "opencode", kind: "mcp", state: all ? "bound" : "not_bound", found: true, path: "~/.config/opencode/opencode.json", detail: "" },
    { harness: "pi", kind: "mcp", state: "not_bound", found: false, path: "~/.pi/agent/mcp.json", detail: "" },
    { harness: "dsh", kind: "manual", state: "manual", found: true, detail: "" },
  ];
  return {
    cli_path: "~/.local/bin/agendar",
    bindings,
    results: all
      ? [
          { harness: "opencode", result: "bound" },
        ]
      : undefined,
  };
}
