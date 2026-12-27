import { useId, useState, type ReactNode } from "react";
import { DisclosureMotion } from "../motion";
import { Icon } from "./Icon";

interface FoldProps {
  title: string;
  children: ReactNode;
}

export function Fold({ title, children }: FoldProps) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const panelId = `${id}-panel`;
  return (
    <div className="fold">
      <button
        type="button"
        className="fold-toggle"
        aria-expanded={open}
        aria-controls={panelId}
        onClick={() => setOpen((value) => !value)}
      >
        <Icon name="chevron-right" className="fold-chevron" />
        <span>{title}</span>
      </button>
      <DisclosureMotion open={open} id={panelId} className="fold-panel m-disclosure">
        {children}
      </DisclosureMotion>
    </div>
  );
}
