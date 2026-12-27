import { useContext, useRef, useState, type ReactNode } from "react";
import { formatAge, formatAgo, formatHostTag } from "../api/format";
import { ClientContext } from "../api/store";
import type { FeatureState, ProjectState } from "../api/types";
import { tx } from "../i18n";
import { canDrop, DROP_NOTE_MAX, dropRequests, refusedIndex } from "../state/drop";
import { canClose, canReopen, StepClose, StepReopen } from "./StepInspector";
import { retriedRequests } from "../state/requests";
import { Icon, type IconName } from "./Icon";
import { harnessLabel } from "./NowCards";
import { StepDrop } from "./StepDrop";

export const STALE_OPEN_MAX = 3;

type StaleKind = "abandoned" | "lost" | "dormant";

export type TidyChoice = "drop" | "done" | "reopen";

const TIDY_LABEL = { drop: "sa.tidy.drop", done: "sa.tidy.done", reopen: "sa.tidy.reopen" } as const;

export function tidyChoices(feature: FeatureState): TidyChoice[] {
  const choices: TidyChoice[] = [];
  if (canDrop(feature)) choices.push("drop");
  if (canClose(feature, "completed")) choices.push("done");
  if (canReopen(feature)) choices.push("reopen");
  return choices;
}

export function staleKind(feature: FeatureState): StaleKind {
  if (feature.dormant) return "dormant";
  return feature.claim?.state === "free" ? "abandoned" : "lost";
}

const KIND_ICON: Record<StaleKind, IconName> = {
  abandoned: "alert-triangle",
  lost: "pause-circle",
  dormant: "hourglass",
};

export function staleAge(project: ProjectState, feature: FeatureState, anchor: string): string {
  const session = feature.session ? project.sessions[feature.session] : undefined;
  if (staleKind(feature) === "lost") {
    const ago = formatAgo(session?.last_event_ts ?? feature.claim?.since, anchor);
    return ago ? tx("now.stale.stopped", { ago }) : tx("now.stale.lost");
  }
  const age = formatAge(feature.claim?.last_word ?? session?.last_event_ts, anchor);
  return age ? tx("now.stale.no_word", { d: age }) : tx(`now.stale.${staleKind(feature)}`);
}

interface StaleStepsProps {
  project: ProjectState;
  steps: FeatureState[];
  anchor: string;
  canMutate: boolean;
  onRefresh?: (() => void) | undefined;
  onDetails: (feature: FeatureState) => void;
  actions?: (feature: FeatureState) => ReactNode;
}

function StaleRowActions({
  project,
  step,
  canMutate,
  onRefresh,
}: {
  project: ProjectState;
  step: FeatureState;
  canMutate: boolean;
  onRefresh?: (() => void) | undefined;
}) {
  const [more, setMore] = useState(false);
  const extra = canDrop(step) || canClose(step, "superseded");
  return (
    <>
      <StepReopen project={project} feature={step} canMutate={canMutate} onRefresh={() => onRefresh?.()} />
      <StepClose
        project={project}
        feature={step}
        canMutate={canMutate}
        onRefresh={() => onRefresh?.()}
        compact
        only="completed"
      />
      {extra ? (
        <button
          type="button"
          className="step-act step-more"
          aria-expanded={more}
          aria-label={tx("now.stale.more", { x: step.title })}
          title={tx("now.stale.more", { x: step.title })}
          onClick={() => setMore(!more)}
        >
          ⋯
        </button>
      ) : null}
      {more ? (
        <span className="stale-more">
          <StepClose
            project={project}
            feature={step}
            canMutate={canMutate}
            onRefresh={() => onRefresh?.()}
            compact
            only="superseded"
          />
          {canDrop(step) ? (
            <span className="step-act-danger">
              <StepDrop project={project} feature={step} canMutate={canMutate} onRefresh={onRefresh} />
            </span>
          ) : null}
        </span>
      ) : null}
    </>
  );
}

export function StaleSteps({ project, steps, anchor, canMutate, onRefresh, onDetails, actions }: StaleStepsProps) {
  const client = useContext(ClientContext);
  const folds = steps.length > STALE_OPEN_MAX || steps.every((step) => step.dormant === true);
  const [open, setOpen] = useState(!folds);
  const [tidy, setTidy] = useState(false);
  const [picked, setPicked] = useState<ReadonlyMap<string, TidyChoice>>(new Map());
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [refused, setRefused] = useState<{ node: string; why: string } | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const request = useRef(dropRequests());
  const closing = useRef(retriedRequests());
  const reopening = useRef(retriedRequests());
  if (!steps.length) return null;

  const slug = project.summary.slug;
  const actionable = steps.filter((step) => tidyChoices(step).length > 0);
  const chosen = actionable.filter((step) => picked.has(step.node));
  const onlyDrops = chosen.every((step) => picked.get(step.node) === "drop");
  const summary =
    steps.length === 1 ? tx("now.stale.summary.one") : tx("now.stale.summary.other", { n: steps.length });

  function toggle(step: FeatureState): void {
    setPicked((current) => {
      const next = new Map(current);
      if (next.has(step.node)) next.delete(step.node);
      else next.set(step.node, tidyChoices(step)[0]!);
      return next;
    });
    setRefused(null);
    setFailure(null);
  }

  function choose(node: string, choice: TidyChoice): void {
    setPicked((current) => new Map(current).set(node, choice));
    setRefused(null);
    setFailure(null);
  }

  function leave(): void {
    setTidy(false);
    setPicked(new Map());
    setNote("");
    setRefused(null);
    setFailure(null);
  }

  async function apply(): Promise<void> {
    if (busy || !chosen.length || !client) return;
    const of = (choice: TidyChoice) =>
      chosen.filter((step) => picked.get(step.node) === choice).map((step) => step.node);
    const trimmed = note.trim();
    const shared = trimmed ? { note: trimmed } : {};
    type Call = { nodes: string[]; run: (nodes: string[]) => Promise<unknown> };
    const all: Call[] = [
      { nodes: of("drop"), run: (nodes) => request.current(slug, nodes, note, (request) => client.dropSteps(request)) },
      {
        nodes: of("done"),
        run: (nodes) =>
          closing.current({ project: slug, nodes, reason: "completed" as const, ...shared }, (request) => client.closeSteps(request)),
      },
      { nodes: of("reopen"), run: (nodes) => reopening.current({ project: slug, nodes, ...shared }, (request) => client.reopenSteps(request)) },
    ];
    const calls = all.filter((call) => call.nodes.length > 0);
    setBusy(true);
    setRefused(null);
    setFailure(null);
    const applied: string[] = [];
    try {
      for (const call of calls) {
        try {
          await call.run(call.nodes);
        } catch (cause) {
          const why = cause instanceof Error ? cause.message : tx("plan.drop_failed");
          const node = call.nodes[refusedIndex(cause) ?? -1];
          if (node) setRefused({ node, why });
          else setFailure(why);
          if (applied.length) {
            setPicked((current) => {
              const next = new Map(current);
              for (const done of applied) next.delete(done);
              return next;
            });
            onRefresh?.();
          }
          return;
        }
        applied.push(...call.nodes);
      }
      leave();
      onRefresh?.();
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="stale-panel" data-testid="stale-steps" aria-label={tx("now.stale.title")}>
      <div className="stale-h">
        <button type="button" className="stale-toggle" aria-expanded={open} onClick={() => setOpen(!open)}>
          <Icon name="chevron-right" className="stale-chev" />
          <span className="stale-name">{tx("now.stale.title")}</span>
          <span className="stale-count">{steps.length}</span>
          {open ? null : <span className="stale-sum">{summary}</span>}
        </button>
        {tidy || !client ? null : (
          <button
            type="button"
            className="link tidy-start"
            disabled={!canMutate || !actionable.length}
            onClick={() => {
              setOpen(true);
              setTidy(true);
            }}
          >
            {tx("plan.tidy")}
          </button>
        )}
      </div>
      {open ? (
        <ul className="stale-list">
          {steps.map((step) => {
            const session = step.session ? project.sessions[step.session] : undefined;
            const kind = staleKind(step);
            const why = refused?.node === step.node ? refused.why : undefined;
            return (
              <li key={step.node} data-stale={step.node} data-kind={kind} data-refused={why ? "" : undefined}>
                {tidy ? (
                  <input
                    type="checkbox"
                    aria-label={tx("now.stale.pick", { x: step.title })}
                    checked={picked.has(step.node)}
                    disabled={busy || !tidyChoices(step).length}
                    onChange={() => toggle(step)}
                  />
                ) : (
                  <span className="stale-ic" role="img" aria-label={tx(`now.stale.${kind}`)}>
                    <Icon name={KIND_ICON[kind]} />
                  </span>
                )}
                <button
                  type="button"
                  className="stale-t"
                  title={tx("now.stale.open", { x: step.title })}
                  onClick={() => onDetails(step)}
                >
                  {step.title}
                </button>
                <span className="stale-who" title={session?.host || undefined}>
                  {harnessLabel(session?.harness)}
                  {session?.host ? ` · ${formatHostTag(session.host)}` : ""}
                </span>
                <span className="stale-age">{staleAge(project, step, anchor)}</span>
                {tidy && picked.has(step.node) ? (
                  <select
                    className="tidy-choice"
                    aria-label={tx("sa.tidy_action", { x: step.title })}
                    value={picked.get(step.node)}
                    disabled={busy}
                    onChange={(event) => choose(step.node, event.target.value as TidyChoice)}
                  >
                    {tidyChoices(step).map((choice) => (
                      <option key={choice} value={choice}>
                        {tx(TIDY_LABEL[choice])}
                      </option>
                    ))}
                  </select>
                ) : null}
                {tidy ? null : (
                  <span className="stale-acts">
                    {client ? (
                      <StaleRowActions project={project} step={step} canMutate={canMutate} onRefresh={onRefresh} />
                    ) : null}
                    {actions?.(step)}
                  </span>
                )}
                {why ? (
                  <span className="tidy-refused" role="alert">
                    {why}
                  </span>
                ) : null}
              </li>
            );
          })}
        </ul>
      ) : null}
      {open && tidy ? (
        <form
          className="tidy-foot"
          onSubmit={(event) => {
            event.preventDefault();
            void apply();
          }}
        >
          <input
            type="text"
            aria-label={tx("plan.drop_note")}
            placeholder={tx("plan.drop_note")}
            value={note}
            maxLength={DROP_NOTE_MAX}
            disabled={busy}
            onChange={(event) => setNote(event.target.value)}
          />
          <button type="button" className="link" disabled={busy} onClick={leave}>
            {tx("action.cancel")}
          </button>
          <button
            type="submit"
            className={`btn sm${onlyDrops ? " danger" : ""}`}
            disabled={busy || !canMutate || !chosen.length}
          >
            {onlyDrops ? tx("plan.tidy_drop", { n: chosen.length }) : tx("sa.tidy_apply", { n: chosen.length })}
          </button>
          {failure ? (
            <span className="error" role="alert">
              {failure}
            </span>
          ) : null}
        </form>
      ) : null}
    </section>
  );
}
