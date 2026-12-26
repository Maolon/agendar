import { useState, type ReactNode } from "react";
import type { BlobRef, ProjectSummary } from "../api/types";
import { useBlob } from "../hooks/useBlob";
import { mediaUrl } from "../state/delivery";
import { Icon, isProjectGlyph } from "./Icon";

interface ProjectAvatarProps {
  glyph: string | undefined;
  size?: "sm" | "md" | "lg";
  project?: ProjectSummary | undefined;
}

export function ProjectAvatar({ glyph, size = "md", project }: ProjectAvatarProps) {
  const name = isProjectGlyph(glyph) ? glyph : "radar";
  const classes = ["av"];
  if (size === "sm") classes.push("sm");
  if (size === "lg") classes.push("lg");
  const fallback = <Icon name={name} strokeWidth={size === "lg" ? 1.7 : 2} />;
  return (
    <span className={classes.join(" ")} aria-hidden="true">
      {project?.icon ? (
        <ProjectIcon
          key={`${project.slug}:${project.icon.sha256}`}
          slug={project.slug}
          icon={project.icon}
          fallback={fallback}
        />
      ) : (
        fallback
      )}
    </span>
  );
}

function ProjectIcon({ slug, icon, fallback }: { slug: string; icon: BlobRef; fallback: ReactNode }) {
  const [attempt, setAttempt] = useState(0);
  const [broken, setBroken] = useState(false);
  const view = useBlob(slug, icon, attempt, !broken);
  if (broken || view.phase === "error" || (view.phase === "ready" && !view.token)) return <>{fallback}</>;
  if (view.phase === "loading" || !view.token) return null;
  const onError = () => {
    if (attempt === 0) setAttempt(1);
    else setBroken(true);
  };
  return (
    <img
      className="av-img"
      src={mediaUrl(view.token)}
      alt=""
      draggable={false}
      decoding="sync"
      onError={onError}
    />
  );
}
