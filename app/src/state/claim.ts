import { tx, type MessageKey } from "../i18n";
import type {
  Correction,
  CorrectionRule,
  DeliveryState,
  FeatureState,
  NeedsYouItem,
  ProjectState,
  UtcTime,
} from "../api/types";

const DAY = 24 * 60 * 60_000;

export function isInfoNeed(need: NeedsYouItem): boolean {
  return (
    need.kind === "rescue" &&
    (need.id.startsWith("rescue:lost:") || need.id.startsWith("rescue:lost-step:") || need.id.startsWith("rescue:silent:"))
  );
}

export function asksWhoContinues(need: NeedsYouItem): boolean {
  return need.kind === "rescue" && !isInfoNeed(need) && !need.id.startsWith("rescue:cycle:");
}

export function isFoldedNeed(need: NeedsYouItem): boolean {
  return need.closed_step?.folded === true;
}

export function isActiveNeed(need: NeedsYouItem): boolean {
  return !isInfoNeed(need) && !isFoldedNeed(need);
}

function ms(value: string | undefined): number {
  return value ? Date.parse(value) : Number.NaN;
}

const REASON: Record<CorrectionRule, MessageKey> = {
  accepted: "corr.accepted",
  sent_back: "corr.sent_back",
  lost: "corr.lost",
  silent: "corr.silent",
  closed_after_accept: "corr.closed_after_accept",
};

export function correctionReason(correction: Correction): string {
  return tx(REASON[correction.rule]);
}

export function heldBy(project: ProjectState | undefined, need: NeedsYouItem): FeatureState[] {
  if (!project || need.kind !== "decide") return [];
  return Object.values(project.features).filter(
    (feature) => feature.claim?.state === "held" && feature.claim.waiting_on === need.source && feature.node !== need.node,
  );
}

export function hostQuietSince(project: ProjectState, feature: FeatureState, now: UtcTime): UtcTime | undefined {
  if (feature.claim?.state !== "held" || !feature.session) return undefined;
  const host = project.sessions[feature.session]?.host;
  const heard = host ? project.summary.host_as_of[host] : undefined;
  if (!heard) return undefined;
  return ms(now) - ms(heard) >= DAY ? heard : undefined;
}

export interface CorrectedStep {
  feature: FeatureState;
  correction: Correction;
  details: NeedsYouItem | undefined;
  sendBack: DeliveryState | undefined;
}

function acceptedDelivery(project: ProjectState, feature: FeatureState): DeliveryState | undefined {
  return Object.values(project.deliveries)
    .filter(
      (delivery) =>
        delivery.attempt === feature.attempt && !delivery.superseded_by && delivery.review === "accepted",
    )
    .sort((a, b) => b.id.localeCompare(a.id))[0];
}

export function correctedSteps(project: ProjectState, needs: NeedsYouItem[]): CorrectedStep[] {
  return Object.values(project.features)
    .filter((feature): feature is FeatureState & { correction: Correction } => Boolean(feature.correction))
    .map((feature) => ({
      feature,
      correction: feature.correction,
      details: needs.find(
        (need) => need.kind === "rescue" && need.project === project.summary.slug && need.node === feature.node,
      ),
      sendBack:
        feature.correction.rule === "accepted" || feature.correction.rule === "closed_after_accept"
          ? acceptedDelivery(project, feature)
          : undefined,
    }))
    .sort((a, b) => ms(b.correction.since) - ms(a.correction.since));
}
