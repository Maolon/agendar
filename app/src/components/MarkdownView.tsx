import { Fragment, useEffect, useMemo, useState, type ReactNode } from "react";
import type { ProjectState, ReportAsset, Snapshot } from "../api/types";
import { tx } from "../i18n";
import { DEEP_LINK_ICON, DEEP_LINK_PATTERN, deepLinkLabel, parseDeepLink, useOpenDeepLink, type AppDeepLink } from "../state/deepLinks";
import {
  blockMetaMap,
  CELL_SEP,
  indexBlocks,
  scalarLength,
  type BlockMeta,
  type LocatedMark,
} from "../state/annotations";
import { inlineText, parseInline, parseMarkdown, type MdBlock, type MdInline, type MdListItem } from "../state/markdown";
import { Icon } from "./Icon";
import { MermaidDiagram } from "./MermaidDiagram";
import { BlobImage } from "./OptionImages";
import { isVideoBlob, VideoPlayer } from "./VideoPlayer";

export interface ReportAssetScope {
  project: string;
  assets: ReportAsset[];
  onOpenAsset?: ((asset: ReportAsset) => void) | undefined;
}

export interface LinkScope {
  snapshot?: Snapshot | undefined;
  active?: ProjectState | undefined;
}

interface MarkdownViewProps {
  text: string;
  className?: string | undefined;
  renderText?: ((text: string) => ReactNode) | undefined;
  links?: LinkScope | undefined;
  headingOffset?: number | undefined;
  annotatable?: boolean | undefined;
  onBlockAnnotate?: ((meta: BlockMeta) => void) | undefined;
  marksByBlock?: ReadonlyMap<string, LocatedMark[]> | undefined;
  onSelectMark?: ((id: string) => void) | undefined;
  reportAssets?: ReportAssetScope | undefined;
}

interface Annot {
  meta: ReadonlyMap<string, BlockMeta>;
  marks: ReadonlyMap<string, LocatedMark[]>;
  onBlockAnnotate?: ((meta: BlockMeta) => void) | undefined;
  onSelectMark?: ((id: string) => void) | undefined;
}

interface Ctx {
  renderText: (text: string) => ReactNode;
  links: LinkScope;
  headingOffset: number;
  annot?: Annot | undefined;
  reportAssets?: { project: string; byName: ReadonlyMap<string, ReportAsset>; onOpenAsset?: ((asset: ReportAsset) => void) | undefined } | undefined;
}

interface Cursor {
  at: number;
  marks: LocatedMark[];
}

const NO_MARKS: ReadonlyMap<string, LocatedMark[]> = new Map();

export function MarkdownView({
  text,
  className,
  renderText,
  links,
  headingOffset = 2,
  annotatable,
  onBlockAnnotate,
  marksByBlock,
  onSelectMark,
  reportAssets,
}: MarkdownViewProps) {
  const blocks = useMemo(() => parseMarkdown(text), [text]);
  const spans = Boolean(annotatable || marksByBlock);
  const meta = useMemo(() => (spans ? blockMetaMap(indexBlocks(blocks)) : undefined), [spans, blocks]);
  const assetIndex = useMemo(() => {
    if (!reportAssets?.assets.length) return undefined;
    const byName = new Map<string, ReportAsset>();
    for (const asset of reportAssets.assets) byName.set(asset.name, asset);
    return { project: reportAssets.project, byName, onOpenAsset: reportAssets.onOpenAsset };
  }, [reportAssets]);
  const scope = links ?? {};
  const ctx: Ctx = {
    renderText: renderText ?? ((run) => <DeepLinkText text={run} links={scope} />),
    links: scope,
    headingOffset,
    annot: meta
      ? {
          meta,
          marks: marksByBlock ?? NO_MARKS,
          onBlockAnnotate: annotatable ? onBlockAnnotate : undefined,
          onSelectMark,
        }
      : undefined,
    reportAssets: assetIndex,
  };
  const classes = ["md", annotatable ? "md-annot" : "", className ?? ""].filter(Boolean).join(" ");
  return <div className={classes}>{renderBlocks(blocks, ctx, "")}</div>;
}

function cursorOf(ctx: Ctx, path: string): Cursor | undefined {
  return ctx.annot ? { at: 0, marks: ctx.annot.marks.get(path) ?? [] } : undefined;
}

function AddButton({ ctx, path }: { ctx: Ctx; path: string }) {
  const meta = ctx.annot?.meta.get(path);
  const onAnnotate = ctx.annot?.onBlockAnnotate;
  if (!meta || !onAnnotate || !meta.text.trim()) return null;
  return (
    <button
      type="button"
      className="md-add"
      data-md-chrome=""
      aria-label={tx("an.add_block")}
      title={tx("an.add_block")}
      onClick={() => onAnnotate(meta)}
    >
      <Icon name="plus" size={12} />
    </button>
  );
}

function renderBlocks(blocks: MdBlock[], ctx: Ctx, parent: string): ReactNode[] {
  return blocks.map((block, key) => {
    const path = parent ? `${parent}.${key}` : String(key);
    const at = { "data-md-block": path, "data-md-line": block.line };
    switch (block.kind) {
      case "p":
        return (
          <p key={key} {...at}>
            <AddButton ctx={ctx} path={path} />
            {renderInline(parseInline(block.text), ctx, cursorOf(ctx, path))}
          </p>
        );
      case "h": {
        const Tag = `h${Math.min(block.level + ctx.headingOffset, 6)}` as "h3";
        return (
          <Tag key={key} className={`md-h md-h${block.level}`} {...at}>
            <AddButton ctx={ctx} path={path} />
            {renderInline(parseInline(block.text), ctx, cursorOf(ctx, path))}
          </Tag>
        );
      }
      case "ul":
      case "ol": {
        const tasks = block.items.some((item) => item.checked !== undefined);
        const items = block.items.map((item, index) => (
          <ListItem key={index} item={item} ctx={ctx} path={`${path}.${index}`} />
        ));
        const className = tasks ? "md-tasks" : undefined;
        return block.kind === "ul" ? (
          <ul key={key} className={className} {...at}>
            {items}
          </ul>
        ) : (
          <ol key={key} className={className} start={block.start === 1 ? undefined : block.start} {...at}>
            {items}
          </ol>
        );
      }
      case "quote":
        return (
          <blockquote key={key} {...at}>
            {renderBlocks(block.blocks, ctx, path)}
          </blockquote>
        );
      case "code":
        return <CodeBlock key={key} lang={block.lang} text={block.text} ctx={ctx} path={path} line={block.line} />;
      case "hr":
        return <hr key={key} {...at} />;
      case "table": {
        const row = (cells: string[], rowPath: string, line: number, head: boolean) => {
          const cursor = cursorOf(ctx, rowPath);
          return (
            <tr data-md-block={rowPath} data-md-line={line}>
              {cells.map((cell, column) => {
                if (cursor && column > 0) cursor.at += CELL_SEP.length;
                const Cell = head ? "th" : "td";
                return (
                  <Cell
                    key={column}
                    scope={head ? "col" : undefined}
                    data-align={block.alignments[column] ?? undefined}
                  >
                    {column === 0 ? <AddButton ctx={ctx} path={rowPath} /> : null}
                    {renderInline(parseInline(cell), ctx, cursor)}
                  </Cell>
                );
              })}
            </tr>
          );
        };
        return (
          <div key={key} className="md-table-wrap" tabIndex={0} {...at}>
            <table className="md-table">
              <thead>{row(block.headers, `${path}.h`, block.line, true)}</thead>
              <tbody>
                {block.rows.map((cells, index) => (
                  <Fragment key={index}>
                    {row(cells, `${path}.r${index}`, block.rowLines[index] ?? block.line, false)}
                  </Fragment>
                ))}
              </tbody>
            </table>
          </div>
        );
      }
    }
  });
}

function ListItem({ item, ctx, path }: { item: MdListItem; ctx: Ctx; path: string }) {
  const body = (
    <>
      {item.text ? (
        <span className="md-li">{renderInline(parseInline(item.text), ctx, cursorOf(ctx, path))}</span>
      ) : null}
      {item.children.length ? renderBlocks(item.children, ctx, path) : null}
    </>
  );
  const at = { "data-md-block": path, "data-md-line": item.line };
  if (item.checked === undefined) {
    return (
      <li {...at}>
        <AddButton ctx={ctx} path={path} />
        {body}
      </li>
    );
  }
  return (
    <li className="md-task" data-checked={item.checked} {...at}>
      <AddButton ctx={ctx} path={path} />
      <input
        type="checkbox"
        className="md-check"
        checked={item.checked}
        disabled
        readOnly
        aria-label={tx(item.checked ? "md.task_done" : "md.task_open")}
      />
      <div className="md-task-b">{body}</div>
    </li>
  );
}

function OffsetRun({
  text,
  cursor,
  ctx,
  render,
}: {
  text: string;
  cursor: Cursor;
  ctx: Ctx;
  render: (text: string) => ReactNode;
}) {
  const base = cursor.at;
  const length = scalarLength(text);
  cursor.at += length;
  const end = base + length;
  const marks = cursor.marks.filter((mark) => mark.end > mark.start && mark.start < end && mark.end > base);
  if (!marks.length) {
    return (
      <span data-o={base} data-l={length}>
        {render(text)}
      </span>
    );
  }
  const bounds = [
    ...new Set([base, end, ...marks.flatMap((mark) => [mark.start, mark.end]).filter((at) => at > base && at < end)]),
  ].sort((a, b) => a - b);
  const chars = [...text];
  const parts: ReactNode[] = [];
  for (let index = 0; index + 1 < bounds.length; index += 1) {
    const from = bounds[index]!;
    const to = bounds[index + 1]!;
    let node: ReactNode = render(chars.slice(from - base, to - base).join(""));
    const covering = marks
      .filter((mark) => mark.start <= from && mark.end >= to)
      .sort((a, b) => a.start - b.start || b.end - a.end);
    for (const mark of [...covering].reverse()) node = <MarkEl mark={mark} ctx={ctx}>{node}</MarkEl>;
    parts.push(<Fragment key={from}>{node}</Fragment>);
    for (const mark of marks) if (mark.end === to) parts.push(<Pin key={`pin-${mark.id}`} mark={mark} ctx={ctx} />);
  }
  return (
    <span data-o={base} data-l={length}>
      {parts}
    </span>
  );
}

function MarkEl({ mark, ctx, children }: { mark: LocatedMark; ctx: Ctx; children: ReactNode }) {
  const onSelect = ctx.annot?.onSelectMark;
  return (
    <mark
      className="an-mark"
      data-status={mark.status}
      data-draft={mark.draft ? "" : undefined}
      data-active={mark.active ? "" : undefined}
      data-flash={mark.flash ? "" : undefined}
      data-mark-id={mark.id}
      onClick={
        onSelect
          ? () => {
              if (window.getSelection()?.isCollapsed === false) return;
              onSelect(mark.id);
            }
          : undefined
      }
    >
      {children}
    </mark>
  );
}

function Pin({ mark, ctx }: { mark: LocatedMark; ctx: Ctx }) {
  const onSelect = ctx.annot?.onSelectMark;
  const common = {
    className: "an-pin",
    "data-md-chrome": "",
    "data-pin-id": mark.id,
    "data-status": mark.status,
    "data-active": mark.active ? "" : undefined,
  };
  if (!onSelect) {
    return (
      <span {...common} aria-hidden="true">
        {mark.label}
      </span>
    );
  }
  return (
    <button type="button" {...common} aria-label={tx("an.pin", { n: mark.label })} onClick={() => onSelect(mark.id)}>
      {mark.label}
    </button>
  );
}

function skip(cursor: Cursor | undefined, text: string, node: ReactNode, key: number): ReactNode {
  if (!cursor) return node;
  const base = cursor.at;
  const length = scalarLength(text);
  cursor.at += length;
  return (
    <span key={key} data-o={base} data-l={length}>
      {node}
    </span>
  );
}

function renderInline(nodes: MdInline[], ctx: Ctx, cursor?: Cursor): ReactNode[] {
  return nodes.map((node, key) => {
    switch (node.kind) {
      case "text":
        if (cursor) return <OffsetRun key={key} text={node.text} cursor={cursor} ctx={ctx} render={ctx.renderText} />;
        return <Fragment key={key}>{ctx.renderText(node.text)}</Fragment>;
      case "code":
        return (
          <code key={key} className="md-code">
            {cursor ? <OffsetRun text={node.text} cursor={cursor} ctx={ctx} render={plain} /> : node.text}
          </code>
        );
      case "strong":
        return <strong key={key}>{renderInline(node.children, ctx, cursor)}</strong>;
      case "em":
        return <em key={key}>{renderInline(node.children, ctx, cursor)}</em>;
      case "del":
        return <del key={key}>{renderInline(node.children, ctx, cursor)}</del>;
      case "link":
        return (
          <a key={key} className="md-a" href={node.href} target="_blank" rel="noopener noreferrer">
            {renderInline(node.children, ctx, cursor)}
          </a>
        );
      case "image": {
        const label = tx("md.image", { x: node.alt || node.href || "" });
        if (cursor) {
          const shown = node.href ? (
            <a className="md-a md-img" href={node.href} target="_blank" rel="noopener noreferrer" title={node.href}>
              {label}
            </a>
          ) : (
            <span className="md-img">{label}</span>
          );
          return skip(cursor, node.alt, shown, key);
        }
        return node.href ? (
          <a key={key} className="md-a md-img" href={node.href} target="_blank" rel="noopener noreferrer" title={node.href}>
            {label}
          </a>
        ) : (
          <span key={key} className="md-img">
            {label}
          </span>
        );
      }
      case "asset": {
        const asset = ctx.reportAssets?.byName.get(node.name);
        if (!asset || !ctx.reportAssets) {
          const label = tx("md.image", { x: node.alt || node.name });
          const fallback = <span className="md-img">{label}</span>;
          return cursor ? skip(cursor, node.alt, fallback, key) : <Fragment key={key}>{fallback}</Fragment>;
        }
        const { project, onOpenAsset } = ctx.reportAssets;
        const caption = node.alt || asset.caption || asset.name;
        const rendered = isVideoBlob(asset.blob) ? (
          <span className="ag-inline-asset ag-inline-video">
            <VideoPlayer
              project={project}
              blob={asset.blob}
              poster={asset.poster}
              caption={caption}
              durationMs={asset.duration_ms}
              onExpand={onOpenAsset ? () => onOpenAsset(asset) : undefined}
            />
          </span>
        ) : (
          <span className="ag-inline-asset ag-inline-image">
            <button
              type="button"
              className="ag-inline-img-btn"
              onClick={onOpenAsset ? () => onOpenAsset(asset) : undefined}
              disabled={!onOpenAsset}
            >
              <BlobImage project={project} blob={asset.blob} alt={caption} lazy />
            </button>
            {node.alt ? <span className="ag-inline-cap">{node.alt}</span> : null}
          </span>
        );
        return cursor ? skip(cursor, node.alt, rendered, key) : <Fragment key={key}>{rendered}</Fragment>;
      }
      case "app": {
        const target = parseDeepLink(node.href, ctx.links.snapshot, ctx.links.active);
        if (!target) return <Fragment key={key}>{renderInline(node.children, ctx, cursor)}</Fragment>;
        const pill = (
          <DeepLinkPill key={key} target={target} raw={node.href} label={inlineText(node.children)} links={ctx.links} />
        );
        return skip(cursor, inlineText(node.children), pill, key);
      }
    }
  });
}

const plain = (text: string): ReactNode => text;

function DeepLinkText({ text, links }: { text: string; links: LinkScope }) {
  const parts: ReactNode[] = [];
  let last = 0;
  for (const match of text.matchAll(DEEP_LINK_PATTERN)) {
    const target = parseDeepLink(match[0], links.snapshot, links.active);
    if (!target) continue;
    if (match.index > last) parts.push(text.slice(last, match.index));
    parts.push(<DeepLinkPill key={match.index} target={target} raw={match[0]} label="" links={links} />);
    last = match.index + match[0].length;
  }
  if (!parts.length) return <>{text}</>;
  if (last < text.length) parts.push(text.slice(last));
  return <>{parts}</>;
}

export function DeepLinkPill({
  target,
  raw,
  label,
  links,
}: {
  target: AppDeepLink;
  raw: string;
  label: string;
  links: LinkScope;
}) {
  const onOpen = useOpenDeepLink();
  const shown = label || deepLinkLabel(target, links.snapshot, links.active);
  const body = (
    <>
      <Icon name={DEEP_LINK_ICON[target.kind]} size={12} />
      <span className="mb-link-t">{shown}</span>
    </>
  );
  if (!onOpen) {
    return (
      <span className="mb-tag link" data-link={target.kind} title={raw}>
        {body}
      </span>
    );
  }
  return (
    <button
      type="button"
      className="mb-tag link"
      data-link={target.kind}
      aria-label={tx("mb.open_link", { label: shown })}
      title={raw}
      onClick={() => onOpen(target)}
    >
      {body}
    </button>
  );
}

function CodeBlock({ lang, text, ctx, path, line }: { lang: string; text: string; ctx: Ctx; path: string; line: number }) {
  if (lang.toLowerCase() === "mermaid") return <MermaidBlock lang={lang} text={text} ctx={ctx} path={path} line={line} />;
  const cursor = cursorOf(ctx, path);
  return (
    <div className="md-codeblock" data-md-block={path} data-md-line={line}>
      <AddButton ctx={ctx} path={path} />
      <div className="md-code-h" data-md-chrome="">
        {lang ? <span className="md-lang">{lang}</span> : null}
        <CopyButton text={text} label={tx("md.copy_code")} className="md-copy" />
      </div>
      <pre className="md-pre" data-lang={lang || undefined}>
        <code>{cursor ? <OffsetRun text={text} cursor={cursor} ctx={ctx} render={plain} /> : text}</code>
      </pre>
    </div>
  );
}

function MermaidBlock({ lang, text, ctx, path, line }: { lang: string; text: string; ctx: Ctx; path: string; line: number }) {
  const marks = ctx.annot?.marks.get(path) ?? [];
  const pins = marks.length
    ? marks.map((mark) => (
        <span
          key={mark.id}
          className="md-mermaid-pin"
          data-mark-id={mark.id}
          data-active={mark.active ? "" : undefined}
          data-flash={mark.flash ? "" : undefined}
        >
          <Pin mark={mark} ctx={ctx} />
        </span>
      ))
    : null;
  return (
    <MermaidDiagram
      source={text}
      lang={lang}
      path={path}
      line={line}
      add={<AddButton ctx={ctx} path={path} />}
      pins={pins}
      marked={marks.some((mark) => mark.active || mark.flash)}
      renderCode={() => {
        const cursor = cursorOf(ctx, path);
        return (
          <pre className="md-pre" data-lang={lang}>
            <code>{cursor ? <OffsetRun text={text} cursor={cursor} ctx={ctx} render={plain} /> : text}</code>
          </pre>
        );
      }}
      copy={<CopyButton text={text} label={tx("md.copy_code")} className="md-mermaid-copy" />}
    />
  );
}

export function CopyButton({ text, label, className }: { text: string; label: string; className?: string }) {
  const [copied, setCopied] = useState(false);
  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1500);
    return () => window.clearTimeout(timer);
  }, [copied]);
  const copy = () => {
    try {
      void navigator.clipboard
        ?.writeText(text)
        .then(() => setCopied(true))
        .catch(() => undefined);
    } catch {
    }
  };
  return (
    <button
      type="button"
      className={className ? `btn ${className}` : "btn"}
      aria-label={label}
      data-copied={copied || undefined}
      onClick={copy}
    >
      {copied ? <Icon name="check" size={12} /> : null}
      {copied ? tx("md.copied") : tx("md.copy")}
    </button>
  );
}
