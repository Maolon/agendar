import type { MailThreadState, ProjectMailTag, ProjectState } from "../api/types";

export const MAX_MAIL_TAGS = 4;
export const MAX_MAIL_TAG_CHARS = 24;
export const RESERVED_MAIL_TAGS: readonly string[] = ["open", "waiting", "resolved", "all", "untagged", "tag"];

export const STANDARD_TRIAGE_TAGS = ["feature", "bug", "question", "polish", "plan"] as const;

const TRIAGE_ALIASES: Readonly<Record<string, string>> = {
  "feature-request": "feature",
  "feature-requests": "feature",
  feat: "feature",
  "bug-report": "bug",
  "bug-reports": "bug",
  bugfix: "bug",
};

export function isTriageTag(tag: string): boolean {
  return (STANDARD_TRIAGE_TAGS as readonly string[]).includes(tag);
}

const SLUG = /^[a-z0-9]+(-[a-z0-9]+)*$/;

export function normalizeTag(raw: string): string | null {
  const slug = normalizeTagSlug(raw);
  return slug === null ? null : (TRIAGE_ALIASES[slug] ?? slug);
}

export function normalizeTagSlug(raw: string): string | null {
  const folded = Array.from(raw, (char) => {
    const code = char.codePointAt(0)!;
    if (code === 0x3000) return " ";
    if (code >= 0xff01 && code <= 0xff5e) return String.fromCodePoint(code - 0xff01 + 0x21);
    return char;
  }).join("");
  let rest = folded.trim().toLowerCase();
  for (;;) {
    if (rest.startsWith("#")) rest = rest.slice(1).trimStart();
    else if (rest.startsWith("tag:")) rest = rest.slice(4).trimStart();
    else break;
  }
  const slug = rest
    .replace(/[\s_./]/gu, "-")
    .replace(/-+/g, "-")
    .replace(/^-+|-+$/g, "");
  if (!slug || slug.length > MAX_MAIL_TAG_CHARS || !SLUG.test(slug)) return null;
  if (RESERVED_MAIL_TAGS.includes(slug)) return null;
  return slug;
}

export function orderTags(tags: readonly string[]): string[] {
  const triage = STANDARD_TRIAGE_TAGS.filter((tag) => tags.includes(tag));
  return [...triage, ...tags.filter((tag) => !isTriageTag(tag))];
}

export function withStandardTriageTags(tags: readonly ProjectMailTag[]): ProjectMailTag[] {
  const triage = STANDARD_TRIAGE_TAGS.map(
    (tag) => tags.find((entry) => entry.tag === tag) ?? { tag, threads: 0, open_threads: 0, last_used_at: UNUSED },
  );
  return [...triage, ...sortTags(tags.filter((entry) => !isTriageTag(entry.tag)))];
}

const UNUSED = "1970-01-01T00:00:00.000Z";

export function threadTags(thread: MailThreadState): string[] {
  return thread.tags ?? [];
}

export function matchesTag(thread: MailThreadState, tag: string | undefined): boolean {
  return !tag || threadTags(thread).includes(tag);
}

export function projectTags(project: ProjectState | undefined): ProjectMailTag[] {
  if (!project) return [];
  if (project.mail_tags) return project.mail_tags;
  return countTags([project]);
}

export function countTags(projects: ProjectState[]): ProjectMailTag[] {
  const counts = new Map<string, ProjectMailTag>();
  for (const project of projects) {
    for (const thread of Object.values(project.mail ?? {})) {
      const at = thread.tagged_at ?? thread.updated_at;
      for (const tag of threadTags(thread)) {
        const entry = counts.get(tag) ?? { tag, threads: 0, open_threads: 0, last_used_at: at };
        entry.threads += 1;
        if (thread.status === "open") entry.open_threads += 1;
        if (Date.parse(at) > Date.parse(entry.last_used_at)) entry.last_used_at = at;
        counts.set(tag, entry);
      }
    }
  }
  return sortTags([...counts.values()]);
}

export function unionTags(projects: ProjectState[]): ProjectMailTag[] {
  const merged = new Map<string, ProjectMailTag>();
  for (const project of projects) {
    for (const entry of projectTags(project)) {
      const known = merged.get(entry.tag);
      if (!known) {
        merged.set(entry.tag, { ...entry });
        continue;
      }
      known.threads += entry.threads;
      known.open_threads += entry.open_threads;
      if (Date.parse(entry.last_used_at) > Date.parse(known.last_used_at)) known.last_used_at = entry.last_used_at;
    }
  }
  return sortTags([...merged.values()]);
}

function sortTags(tags: ProjectMailTag[]): ProjectMailTag[] {
  return [...tags].sort((a, b) => b.threads - a.threads || (a.tag < b.tag ? -1 : a.tag > b.tag ? 1 : 0));
}

export function filterTags(tags: ProjectMailTag[], query: string, limit = Number.POSITIVE_INFINITY): ProjectMailTag[] {
  const needle = query.trim().toLowerCase().replace(/^tag:/, "");
  if (!needle) return tags.slice(0, limit);
  const prefix = tags.filter((entry) => entry.tag.startsWith(needle));
  const inner = tags.filter((entry) => !entry.tag.startsWith(needle) && entry.tag.includes(needle));
  return [...prefix, ...inner].slice(0, limit);
}
