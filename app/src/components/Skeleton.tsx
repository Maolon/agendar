type Shape = "composer" | "page" | "cards" | "messages" | "list" | "text" | "media" | "line";

const counts: Record<Shape, number> = {
  composer: 1, page: 4, cards: 6, messages: 8, list: 3, text: 2, media: 1, line: 1,
};

export function Skeleton({ shape, label, className = "" }: {
  shape: Shape;
  label?: string;
  className?: string;
}) {
  return (
    <span
      className={`skeleton ${className}`}
      data-shape={shape}
      role={label ? "status" : undefined}
      aria-hidden={label ? undefined : true}
    >
      {label ? <span className="sr-only">{label}</span> : null}
      {Array.from({ length: counts[shape] }, (_, index) => (
        <span className="skeleton-block" key={index} aria-hidden="true" />
      ))}
    </span>
  );
}
