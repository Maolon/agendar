import type { Correction } from "../api/types";
import { correctionReason } from "../state/claim";

export function CorrectionMark({ correction }: { correction: Correction }) {
  const reason = correctionReason(correction);
  return (
    <span
      className="corr-mark"
      data-rule={correction.rule}
      role="img"
      aria-label={reason}
      title={reason}
      tabIndex={0}
    />
  );
}
