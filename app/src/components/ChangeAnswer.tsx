import { tx } from "../i18n";
import { useState } from "react";
import { OWN_OPTION } from "../api/format";
import type { DecisionState, ProjectState } from "../api/types";
import { useAnswerState, type AnswerAction } from "../state/answer";
import { Icon } from "./Icon";

export function canChangeAnswer(decision: DecisionState): boolean {
  return Boolean(decision.change);
}

interface ChangeAnswerProps {
  project: ProjectState;
  decision: DecisionState;
  canMutate: boolean;
  action: AnswerAction;
  onClose: () => void;
}

export function ChangeAnswer({ project, decision, canMutate, action, onClose }: ChangeAnswerProps) {
  const state = useAnswerState(action);
  const [pickedId, setPickedId] = useState<string | null>(null);
  const change = decision.change;
  if (!change) return null;
  const receipt = decision.effective_receipt ? project.receipts[decision.effective_receipt] : undefined;
  const ownWords = receipt?.chose.id === OWN_OPTION;
  const currentLabel = (ownWords ? receipt?.chose.consequence : receipt?.chose.label) ?? "";
  const currentId = receipt && !ownWords ? receipt.chose.id : null;
  const options = decision.card.options;
  const picked = options.find((option) => option.id === pickedId && option.id !== currentId);
  const pending = state.pending || action.isAnswered(decision);
  const armed = state.ask === decision.id && state.confirm !== null;
  const disabled = !canMutate || pending;

  function send(): void {
    if (!picked) return;
    void action.submit({
      decision,
      option: picked,
      explicit: true,
      source: "pointer",
      enabled: canMutate,
    });
  }

  function cancel(): void {
    action.cancelConfirm();
    onClose();
  }

  return (
    <div
      className="change-answer"
      data-change-answer={decision.id}
      role="group"
      aria-label={tx("chg.aria", { q: decision.card.question })}
    >
      <div className="ca-q">
        <Icon name="refresh-cw" className="c2" />
        <b>{decision.card.question}</b>
      </div>
      <ul className="ca-options">
        {options.map((option) => {
          const current = option.id === currentId;
          return (
            <li key={option.id}>
              <label data-current={current ? "true" : undefined}>
                <input
                  type="radio"
                  name={`change-${decision.id}`}
                  value={option.id}
                  checked={current ? pickedId === null : pickedId === option.id}
                  disabled={current || disabled || armed}
                  onChange={() => {
                    action.invalidate(decision.id);
                    setPickedId(option.id);
                  }}
                />
                <span>{option.label}</span>
                {current ? <span className="ca-current">{tx("chg.current")}</span> : null}
              </label>
            </li>
          );
        })}
      </ul>
      {currentId === null && currentLabel ? (
        <p className="muted-note">{tx("chg.current_own", { x: currentLabel })}</p>
      ) : null}
      <p className="ca-note" role="note" data-change-pivot={change.acked ? "true" : undefined}>
        {change.acked
          ? tx("chg.pivot", { x: currentLabel, y: picked?.label ?? tx("chg.another") })
          : tx("chg.before_ack")}
      </p>
      {armed ? (
        <div className="acts">
          <button type="button" className="btn" onClick={cancel} disabled={pending}>
            {tx("chg.cancel")}
          </button>
          <button
            type="button"
            className="btn primary"
            onClick={send}
            disabled={disabled || !picked}
            data-change-confirm
          >
            {tx("chg.confirm", { x: state.confirm?.label ?? picked?.label ?? "" })}
          </button>
        </div>
      ) : (
        <div className="acts">
          <button type="button" className="btn" onClick={cancel} disabled={pending}>
            {tx("chg.cancel")}
          </button>
          <button
            type="button"
            className="btn primary"
            onClick={send}
            disabled={disabled || !picked}
            data-change-send
          >
            {picked ? tx("chg.to", { x: picked.label }) : tx("chg.pick")}
          </button>
        </div>
      )}
      {state.error && state.ask === decision.id ? (
        <p className="setup-note" role="alert">
          {state.error.message}
          {state.error.hint ? ` ${state.error.hint}` : ""}
        </p>
      ) : null}
    </div>
  );
}
