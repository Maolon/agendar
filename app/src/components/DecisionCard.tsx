import { tx, type MessageKey } from "../i18n";
import { shortcut } from "../state/shortcut";
import { useState, type CSSProperties, type ReactNode } from "react";
import { formatEtaFinish, formatRemaining, OWN_ANSWER_MAX, OWN_OPTION, ownOption } from "../api/format";
import type {
  Criterion,
  DecisionCard as DecisionCardDto,
  Listening,
  Mode,
  ProjectSlug,
  ProjectSummary,
  ReportState,
  UtcTime,
} from "../api/types";
import { Countdown } from "./Countdown";
import { Facts } from "./Facts";
import { Icon } from "./Icon";
import { NeedSnooze } from "./NeedSnooze";
import { OptionCard } from "./OptionCard";
import { BlobImage, ImageCompare, OptionPicture } from "./OptionImages";
import { MediaViewer, type ViewerItem } from "./MediaViewer";
import { ProjectAvatar } from "./ProjectAvatar";
import { AttachedReport } from "./Reports";
import { Receipt } from "./Receipt";
import { isVideoBlob, VideoPlayer } from "./VideoPlayer";
import { PresenceSurface } from "../motion";

export interface PrimaryAction {
  label: string;
  onClick: () => void;
  disabled: boolean;
  kbd: "enter" | "mod-enter" | null;
  hint?: string;
}

export interface ConfirmState {
  label: string;
  onConfirm: () => void;
  onCancel: () => void;
}

const LISTENING_TEXT: Record<Listening, MessageKey> = {
  waiting: "dc.listen.waiting",
  connected: "dc.listen.connected",
  away: "dc.listen.away",
};

interface DecisionCardProps {
  project: ProjectSlug;
  needId?: string;
  glyph: string | undefined;
  projectSummary?: ProjectSummary | undefined;
  slice: string;
  card: DecisionCardDto;
  mode: Mode;
  anchor: UtcTime;
  since: UtcTime;
  defaultAt: UtcTime | undefined;
  stalledAgents: number;
  listening?: Listening;
  selected: string | undefined;
  explicit: boolean;
  onSelect: (optionId: string) => void;
  ownText?: string;
  onOwnText?: (text: string) => void;
  doneWhen: Criterion[];
  onDoneWhen: (criteria: Criterion[] | null) => void;
  receiptTag: string;
  receiptSaved: boolean;
  unblockLabels: string[];
  reportInfo?: ReportState | undefined;
  assumption?: ReactNode;
  onSeeGraph?: () => void;
  primary: PrimaryAction;
  confirm: ConfirmState | null;
  pending: boolean;
  canMutate: boolean;
  disabledReason?: string;
  error?: { message: string; hint?: string } | null;
}

function bots(count: number) {
  const shown = Math.min(count, 3);
  if (shown === 0) return null;
  return (
    <span className="bots" aria-hidden="true">
      {Array.from({ length: shown }, (_, index) => (
        <span key={index}>
          <Icon name="bot" />
        </span>
      ))}
    </span>
  );
}

export function DecisionCard({
  project,
  needId,
  glyph,
  projectSummary,
  slice,
  card,
  mode,
  anchor,
  since,
  defaultAt,
  stalledAgents,
  listening,
  selected,
  onSelect,
  ownText = "",
  onOwnText,
  doneWhen,
  onDoneWhen,
  receiptTag,
  receiptSaved,
  unblockLabels,
  reportInfo,
  assumption,
  onSeeGraph,
  primary,
  confirm,
  pending,
  canMutate,
  disabledReason,
  error,
}: DecisionCardProps) {
  const own = selected === OWN_OPTION;
  const selectedOption = own
    ? ownOption(card, ownText)
    : card.options.find((option) => option.id === selected);
  const recommended = card.recommended.option === selected;
  const columns = Math.max(1, Math.min(card.options.length, 4));
  const pictured = card.options.some((option) => option.image);
  const [viewing, setViewing] = useState<number | null>(null);
  const etaLine =
    selectedOption?.eta && defaultAt && card.on_timeout.kind === "proceed_as_assumption"
      ? tx("dc.eta", {
          done: formatEtaFinish(selectedOption.eta, anchor),
          wait: formatRemaining(defaultAt, anchor),
        })
      : "";

  return (
    <>
      <div className="crumb">
        <ProjectAvatar glyph={glyph} size="sm" project={projectSummary} />
        <span>{project}</span>
        <span className="sep">›</span>
        <Icon name="flag" className="c3" />
        <span>{slice}</span>
        {needId ? <NeedSnooze id={needId} /> : null}
      </div>
      <h1 className="h">{card.question}</h1>
      {mode === "assume" ? (
        <p className="lede">
          {tx("dc.assumed")}
        </p>
      ) : null}
      <div className="strip">
        <div className="l">
          {bots(stalledAgents)}
          <span>
            {stalledAgents > 0 ? (
              <>
                <b>{stalledAgents}</b> {stalledAgents === 1 ? tx("dc.agents_waiting.one") : tx("dc.agents_waiting.other")}
              </>
            ) : (
              tx("dc.waiting_on_you")
            )}
          </span>
          {listening ? <span className={`listen ${listening}`}>{tx(LISTENING_TEXT[listening])}</span> : null}
        </div>
        <Countdown
          since={since}
          defaultAt={defaultAt}
          now={anchor}
          onTimeout={card.on_timeout}
          chosenLabel={card.options.find((option) => option.id === card.recommended.option)?.label}
        />
      </div>
      {card.report ? <AttachedReport project={project} blob={card.report} info={reportInfo} /> : null}
      {card.media?.length ? <CardMediaStrip project={project} media={card.media} /> : null}
      <div
        className="opts"
        style={{ "--opt-cols": String(columns) } as CSSProperties}
        role="group"
        aria-label={tx("dc.options")}
      >
        {card.options.map((option, index) => {
          const optionCard = (
            <OptionCard
              key={option.id}
              option={option}
              index={index}
              selected={option.id === selected}
              recommended={option.id === card.recommended.option}
              anchor={anchor}
              onSelect={onSelect}
            />
          );
          if (!pictured) return optionCard;
          return (
            <div className="opt-col" key={option.id}>
              <OptionPicture
                project={project}
                option={option}
                selected={option.id === selected}
                onOpen={() => setViewing(index)}
              />
              {optionCard}
            </div>
          );
        })}
      </div>
      {onOwnText ? (
        <div className={`own-answer${own ? " sel" : ""}`}>
          <button
            type="button"
            className="own-pick"
            aria-pressed={own}
            onClick={() => onSelect(OWN_OPTION)}
          >
            <Icon name="message-square" />
            {tx("dc.own")}
          </button>
          {own ? (
            <textarea
              autoFocus
              aria-label={tx("dc.own_label")}
              placeholder={tx("dc.own_placeholder")}
              maxLength={OWN_ANSWER_MAX}
              rows={3}
              value={ownText}
              onChange={(event) => onOwnText(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
                  event.preventDefault();
                  if (!primary.disabled) primary.onClick();
                }
              }}
            />
          ) : null}
        </div>
      ) : null}
      {viewing !== null ? (
        <ImageCompare
          project={project}
          options={card.options}
          start={viewing}
          selected={selected}
          recommended={card.recommended.option}
          onSelect={onSelect}
          onClose={() => setViewing(null)}
        />
      ) : null}
      <div className="recommendation">
        <Icon name="star" />
        <span>
          {tx("dc.recommended")} <b>{card.options.find((option) => option.id === card.recommended.option)?.label ?? "—"}</b>
          {" · "}
          {tx("dc.confidence", { level: tx(`dc.level.${card.recommended.confidence}`) })} — {card.recommended.because}
        </span>
      </div>
      {assumption}
      {unblockLabels.length || etaLine || card.already_checked.length ? (
        <div className="dc-details">
          {unblockLabels.length ? (
            <div className="unblocks">
              <Icon name="git-branch" />
              <span>
                {tx("dc.unblocks")} <b>{unblockLabels[0]}</b>
                {unblockLabels.length > 1 ? tx("dc.then", { rest: unblockLabels.slice(1).join(tx("dc.and")) }) : ""}
              </span>
              {onSeeGraph ? (
                <button type="button" className="link" onClick={onSeeGraph}>
                  {tx("dc.see_graph")}
                </button>
              ) : null}
            </div>
          ) : null}
          {etaLine ? (
            <div className="eta">
              <Icon name="clock" />
              <span>{etaLine}</span>
            </div>
          ) : null}
          <Facts facts={card.already_checked} />
        </div>
      ) : null}
      {selectedOption ? (
        <Receipt
          preview={{
            chose: own ? { ...selectedOption, label: ownText.trim() || tx("dc.own_label") } : selectedOption,
            ruled_out: card.options.filter((option) => option.id !== selectedOption.id),
            done_when: doneWhen,
            ...(selectedOption.eta ? { expected_eta: selectedOption.eta } : {}),
          }}
          anchor={anchor}
          tag={receiptTag}
          editable={!receiptSaved && canMutate && !pending}
          onDoneWhen={onDoneWhen}
        />
      ) : (
        <p className="muted-note">{tx("dc.pick_first")}</p>
      )}
      {error ? (
        <div className="alert" role="alert">
          <Icon name="alert-triangle" />
          <span className="body">
            <span>{error.message}</span>
            {error.hint ? <span className="hint">{error.hint}</span> : null}
          </span>
        </div>
      ) : null}
      {confirm ? (
        <div className="acts dc-acts confirming">
          <button type="button" className="btn" onClick={confirm.onCancel} disabled={pending}>
            {tx("action.cancel")}
          </button>
          <button type="button" className="btn primary" onClick={confirm.onConfirm} disabled={pending} data-confirm-action>
            {tx("dc.confirm", { label: confirm.label })}
          </button>
        </div>
      ) : (
        <div className="acts dc-acts">
          {disabledReason ? <span className="hint">{disabledReason}</span> : null}
          {!disabledReason && primary.hint ? <span className="hint">{primary.hint}</span> : null}
          <button
            type="button"
            className="btn primary"
            onClick={primary.onClick}
            disabled={primary.disabled || pending || !canMutate}
            aria-describedby={!canMutate ? "mutation-disabled" : undefined}
            data-primary-action
          >
            {pending ? tx("dc.saving") : primary.label}
            {primary.kbd && !pending ? (
              <kbd>{shortcut(primary.kbd === "enter" ? "enter" : "mod+enter")}</kbd>
            ) : null}
          </button>
        </div>
      )}
      {!canMutate ? (
        <p className="muted-note" id="mutation-disabled">
          {tx("dl.disabled")}
        </p>
      ) : null}
      <span className="sr-only">
        {recommended
          ? tx("dc.recommended_sr", { level: tx(`dc.level.${card.recommended.confidence}`) })
          : ""}
      </span>
    </>
  );
}

function CardMediaStrip({ project, media }: { project: string; media: NonNullable<DecisionCardDto["media"]> }) {
  const [viewing, setViewing] = useState<number | null>(null);
  const viewerItems: ViewerItem[] = media.map((item, index) =>
    isVideoBlob(item.blob)
      ? {
          kind: "video",
          blob: item.blob,
          poster: item.poster,
          title: item.caption ?? `Video ${index + 1}`,
          durationMs: item.duration_ms,
        }
      : {
          kind: "image",
          blob: item.blob,
          title: item.caption ?? `Image ${index + 1}`,
        },
  );
  return (
    <div className="ag-card-media" aria-label="Attached media">
      {media.map((item, index) => (
        <div key={`${item.blob.sha256}:${index}`} className="ag-card-media-item">
          {isVideoBlob(item.blob) ? (
            <VideoPlayer
              project={project}
              blob={item.blob}
              poster={item.poster}
              caption={item.caption}
              durationMs={item.duration_ms}
              lazy={false}
              onExpand={() => setViewing(index)}
            />
          ) : (
            <button
              type="button"
              className="ag-card-media-img"
              onClick={() => setViewing(index)}
            >
              <BlobImage project={project} blob={item.blob} alt={item.caption ?? `Media ${index + 1}`} lazy={false} />
              {item.caption ? <span className="ag-video-cap">{item.caption}</span> : null}
            </button>
          )}
        </div>
      ))}
      <PresenceSurface open={viewing !== null && viewerItems.length > 0} preset="modal" panelSelector=".mv-body" portal>
        {viewing !== null && viewerItems.length > 0 ? (
          <MediaViewer project={project} items={viewerItems} start={viewing} onClose={() => setViewing(null)} />
        ) : null}
      </PresenceSurface>
    </div>
  );
}