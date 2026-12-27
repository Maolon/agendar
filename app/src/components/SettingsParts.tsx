import type { ReactNode } from "react";
import type { LucideIcon } from "lucide-react";

export const ICON_SIZE = 16;

export function Group({ id, title, aside, children }: { id: string; title: string; aside?: ReactNode; children: ReactNode }) {
  return (
    <section className="sgroup" aria-labelledby={id}>
      <div className="sgroup-h">
        <h3 id={id}>{title}</h3>
        {aside}
      </div>
      <div className="sgroup-card">{children}</div>
    </section>
  );
}

export function Row({
  icon: Glyph,
  label,
  hint,
  children,
  below,
}: {
  icon: LucideIcon;
  label: ReactNode;
  hint?: ReactNode;
  children?: ReactNode;
  below?: ReactNode;
}) {
  return (
    <div className="srow2">
      <div className="srow-line">
        <span className="srow-ic" aria-hidden="true">
          <Glyph size={ICON_SIZE} strokeWidth={1.9} />
        </span>
        <div className="srow-main">
          <div className="srow-label">{label}</div>
          {hint ? <div className="srow-hint">{hint}</div> : null}
        </div>
        {children ? <div className="srow-ctl">{children}</div> : null}
      </div>
      {below ? <div className="srow-below">{below}</div> : null}
    </div>
  );
}

export function Switch({
  checked,
  label,
  disabled,
  onChange,
}: {
  checked: boolean;
  label: string;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      className="sswitch"
      disabled={disabled}
      onClick={() => onChange(!checked)}
    >
      <span className="sswitch-knob" aria-hidden="true" />
    </button>
  );
}
