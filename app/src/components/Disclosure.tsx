import { useEffect, useState, type ReactNode, type Ref } from "react";
import { tx, type MessageKey } from "../i18n";
import type { Disclosure } from "../api/types";
import type { DisclosureDelta } from "../state/redelivery";
import { Icon, type IconName } from "./Icon";

interface DisclosureProps {
  disclosure: Disclosure;
  delta?: DisclosureDelta | undefined;
}

type Kind = keyof Disclosure;

const GROUPS: Record<Kind, { title: MessageKey; icon: IconName; className: string }> = {
  not_proven_yet: { title: "dl.prov.unproven", icon: "help-circle", className: "dg unproven" },
  faked_for_now: { title: "dc2.faked", icon: "drama", className: "dg faked" },
  proven: { title: "dc2.proven", icon: "badge-check", className: "dg proven" },
};

function Group({
  kind,
  disclosure,
  delta,
  clamped = false,
  extra,
}: DisclosureProps & { kind: Kind; clamped?: boolean; extra?: ReactNode }) {
  const group = GROUPS[kind];
  const claims = disclosure[kind] ?? [];
  const change = delta?.[kind];
  const removed = change?.removed ?? [];
  return (
    <div className={group.className} data-disclosed={kind}>
      <div className="dg-h">
        <h4>
          <Icon name={group.icon} />
          {tx(group.title)}
        </h4>
        <span className="dg-n">{claims.length}</span>
        {extra}
      </div>
      {claims.length ? (
        <ul>
          {claims.map((claim, index) => (
            <li key={`${kind}-${index}`} title={clamped ? claim : undefined}>
              {claim}
              {change?.added.includes(index) ? <span className="rd-new">{tx("rd.new")}</span> : null}
            </li>
          ))}
        </ul>
      ) : (
        <p className="dg-none">{tx("dc2.none")}</p>
      )}
      {removed.length ? (
        <ul className="rd-removed" aria-label={tx("rd.removed")}>
          {removed.map((claim, index) => (
            <li key={`${kind}-removed-${index}`}>
              <del>{claim}</del>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

export function DisclosureCaveats({
  disclosure,
  delta,
  innerRef,
  flash = false,
}: DisclosureProps & {
  innerRef?: Ref<HTMLElement>;
  flash?: boolean;
}) {
  return (
    <section
      className="cav"
      ref={innerRef}
      data-flash={flash ? "" : undefined}
      aria-label={`${tx("dl.prov.unproven")} · ${tx("dc2.faked")}`}
    >
      <Group kind="not_proven_yet" disclosure={disclosure} delta={delta} />
      <Group kind="faked_for_now" disclosure={disclosure} delta={delta} />
    </section>
  );
}

export const SHORT_WINDOW = "(max-height: 899px)";

function useShortWindow(): boolean {
  const [short, setShort] = useState(
    () => typeof window.matchMedia === "function" && Boolean(window.matchMedia(SHORT_WINDOW)?.matches),
  );
  useEffect(() => {
    if (typeof window.matchMedia !== "function") return;
    const query = window.matchMedia(SHORT_WINDOW);
    if (!query) return;
    const update = () => setShort(Boolean(query.matches));
    update();
    query.addEventListener?.("change", update);
    return () => query.removeEventListener?.("change", update);
  }, []);
  return short;
}

function brief(claims: string[]): boolean {
  return claims.length <= 2 && claims.join("").length <= 180;
}

export function DisclosureProven({
  disclosure,
  delta,
  collapsible = false,
}: DisclosureProps & { collapsible?: boolean }) {
  const short = useShortWindow();
  const [open, setOpen] = useState<boolean | null>(null);
  const claims = disclosure.proven ?? [];
  const foldable = collapsible && claims.length > 0 && !brief(claims);
  const clamped = foldable && !(open ?? !short);
  return (
    <section className="pv" data-clamp={clamped ? "" : undefined}>
      <Group
        kind="proven"
        disclosure={disclosure}
        delta={delta}
        clamped={clamped}
        extra={
          foldable ? (
            <button
              type="button"
              className="link pv-toggle"
              aria-expanded={!clamped}
              onClick={() => setOpen(clamped)}
            >
              {clamped ? tx("dl.proven_all") : tx("dl.proven_less")}
            </button>
          ) : null
        }
      />
    </section>
  );
}

export function DisclosureView({ disclosure, delta }: DisclosureProps) {
  return (
    <div className="dgs">
      <DisclosureCaveats disclosure={disclosure} delta={delta} />
      <DisclosureProven disclosure={disclosure} delta={delta} />
    </div>
  );
}
