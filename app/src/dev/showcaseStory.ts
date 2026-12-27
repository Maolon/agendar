import type { Resource } from "../api/resources";
import type {
  Agent,
  BlobRef,
  DecisionPoint,
  DeliveryState,
  FeatureState,
  MailMessageState,
  MailThreadState,
  NeedsYouItem,
  ProjectState,
} from "../api/types";
import { seedAgentsFixture } from "./fixtureAgents";
import { settle } from "./fixtureMail";
import { feature, sha, ulid } from "./fixtures";

const HOST = "h-01h0000000000000000004desk";
const DAY = "2026-12-10";
const at = (clock: string) => `${DAY}T${clock}:00.000Z`;
const blob = (n: number, ext: string, bytes: number): BlobRef => ({ host: HOST, sha256: sha(n), ext, bytes });

const SEARCHER = ulid(804);
const SEARCH_ATTEMPT = ulid(824);
const SEARCH_DELIVERY = ulid(851);
const CONFLICT_REPORT = ulid(852);
const THREAD_CONFLICTS = ulid(860);
const THREAD_OFFLINE = ulid(870);
const THREAD_ONBOARDING = ulid(880);

const DIFF = blob(0xc1, "diff", 1_620);
const TRANSCRIPT = blob(0xc2, "txt", 540);
const REPORT = blob(0xc3, "md", 960);

const CLAUDE = (session: string): Agent => ({ session, harness: "claude_code" });
const CODEX: Agent = { session: SEARCHER, harness: "codex" };

export const SHOWCASE_BLOBS: Record<string, { mime: string; text: string }> = {
  [DIFF.sha256]: {
    mime: "text/plain",
    text: `diff --git a/src/search/index.ts b/src/search/index.ts
index 4c1f0aa..b7d92e3 100644
--- a/src/search/index.ts
+++ b/src/search/index.ts
@@ -18,9 +18,15 @@ export function openIndex(db: Database) {
   return new SearchIndex(db);
 }
 
-export function search(index: SearchIndex, query: string) {
-  return index.match(query).slice(0, 50);
+export function search(index: SearchIndex, query: string, limit = 50) {
+  const terms = tokenize(query);
+  if (terms.length === 0) return [];
+  return index
+    .match(terms)
+    .map((hit) => ({ ...hit, snippet: excerpt(hit, terms) }))
+    .sort(byRelevance)
+    .slice(0, limit);
 }
diff --git a/src/reader/SearchPanel.tsx b/src/reader/SearchPanel.tsx
index 90ab112..5e2c7f4 100644
--- a/src/reader/SearchPanel.tsx
+++ b/src/reader/SearchPanel.tsx
@@ -31,7 +31,10 @@ export function SearchPanel({ index }: Props) {
   return (
     <ul className="results">
       {hits.map((hit) => (
-        <li key={hit.id}>{hit.title}</li>
+        <li key={hit.id}>
+          <strong>{hit.title}</strong>
+          <Excerpt text={hit.snippet} />
+        </li>
       ))}
     </ul>
   );
`,
  },
  [TRANSCRIPT.sha256]: {
    mime: "text/plain",
    text: [
      "$ pnpm test search",
      "",
      " ✓ finds an article by a phrase in its text",
      " ✓ ranks a title match above a body match",
      " ✓ works with the network off",
      "",
      " Tests  3 passed (3)",
      "",
      "$ pnpm bench search",
      " 2,000 saved articles · median 38 ms · slowest 71 ms",
    ].join("\n"),
  },
  [REPORT.sha256]: {
    mime: "text/markdown",
    text: [
      "# Edit conflicts: three ways compared",
      "",
      "Two devices edit the same highlight note while offline. When both come back, one rule has to settle it.",
      "",
      "## What we measured",
      "",
      "| Rule | Edits kept | Asks the reader | Build time |",
      "| --- | ---: | --- | --- |",
      "| **Merge by paragraph** | 98% | Rarely | 2–3 h |",
      "| Latest edit wins | 71% | Never | 30–60 min |",
      "| Ask the reader | 100% | Every time | 1–2 h |",
      "",
      "## Recommendation",
      "",
      "Merge by paragraph. Readers rarely edit the same paragraph twice, so both edits survive without a question.",
      "",
      "## What is left open",
      "",
      "If both devices change the same paragraph, the newer edit is shown and the older one is kept in history.",
    ].join("\n"),
  },
};

const REVIEW: DeliveryState = {
  id: SEARCH_DELIVERY,
  node: "library/search",
  attempt: SEARCH_ATTEMPT,
  name: "Search across saved articles",
  demos: [
    {
      kind: "diff",
      body: {
        blob: DIFF,
        commit: "b7d92e35f0c14a2d8e6b9071c3fa5528de41709b",
        files_total: 6,
        hunks_total: 11,
        added_total: 184,
        removed_total: 23,
        shown: [
          { path: "src/search/index.ts", hunk: 1, why: "Results are ranked and carry an excerpt of the matching text." },
          { path: "src/reader/SearchPanel.tsx", hunk: 1, why: "The panel shows where in the article the words were found." },
        ],
        omitted: [
          { path: "src/search/tokenize.ts", added: 61, removed: 0 },
          { path: "src/search/search.test.ts", added: 88, removed: 0 },
        ],
      },
    },
    { kind: "cli_transcript", body: { blob: TRANSCRIPT } },
  ],
  criteria: [],
  disclosure: {
    proven: ["Finds any phrase in 2,000 saved articles in under 100 ms", "Works with the network off"],
    not_proven_yet: ["Speed on an older phone"],
    faked_for_now: [],
  },
  review: "pending",
  review_history: [],
  review_frontier: [],
  review_conflict: false,
  revision: sha(0xc4),
};

export const REVIEW_NEED: NeedsYouItem = {
  id: "review:lantern-search",
  kind: "review",
  project: "lantern",
  node: "library/search",
  source: SEARCH_DELIVERY,
  question: "Review Search across saved articles",
  since: at("14:52"),
  stalled_agents: 0,
  waiting_minutes: 8,
  weight_x2: 2,
  score_x2: 0,
  reason: "Ready for review · 8m",
  unblocks: ["release/beta"],
  revision: sha(0xc5),
};

const POINT: DecisionPoint = {
  id: ulid(855),
  node: "reader/typography",
  attempt: ulid(822),
  agent: CLAUDE(ulid(801)),
  revision: ulid(855),
  ts: at("14:41"),
  report: {
    choice: "Cap the reading column at 68 characters",
    reason: "Longer lines slowed readers down in the sample articles.",
    consequence: "Wide windows show more margin.",
    next: "Tune spacing between paragraphs",
    alternative: "Let the column fill the window",
    user_visible: true,
    scope_change: false,
    costly: false,
  },
  pending: null,
  outcome: null,
  detail: null,
  applied: false,
  held: false,
};

function message(id: number, clock: string, agent: Agent | null, body: string, rest: Partial<MailMessageState> = {}): MailMessageState {
  return {
    id: ulid(id),
    author: agent ? { role: "agent", agent } : { role: "human" },
    body,
    created_at: at(clock),
    ...rest,
  };
}

function thread(id: string, subject: string, tags: string[], messages: MailMessageState[], node?: string): MailThreadState {
  const first = messages[0]!;
  const last = messages[messages.length - 1]!;
  return {
    id,
    subject,
    ...(node ? { node } : {}),
    status: "open",
    created_at: first.created_at,
    updated_at: last.created_at,
    messages,
    needs_agent_ack: false,
    needs_human_read: false,
    tags,
    tagged_at: first.created_at,
  };
}

function threads(claude: Agent): MailThreadState[] {
  return [
    thread(
      THREAD_CONFLICTS,
      "Edit conflicts: which rule?",
      ["plan"],
      [
        message(860, "14:30", claude, "I compared three rules on 400 sample edits. The report has the numbers. Merging by paragraph keeps almost everything.", {
          artifacts: [
            {
              kind: "report",
              report_id: CONFLICT_REPORT,
              title: "Edit conflicts: three ways compared",
              summary: "Merging by paragraph keeps 98% of edits and rarely asks the reader.",
              report_kind: "proposal",
              domain: "arch",
              blob: REPORT,
            },
          ],
        }),
        message(861, "14:36", null, "Two notes on the report.", {
          artifacts: [
            {
              kind: "annotations",
              doc: REPORT,
              report_id: CONFLICT_REPORT,
              items: [
                {
                  anchor: { block: "5", line: 15, quote: "Readers rarely edit the same paragraph twice", section: ["Recommendation"] },
                  text: "How rarely? Give me the number.",
                },
                {
                  anchor: { block: "7", line: 19, quote: "the older one is kept in history", section: ["What is left open"] },
                  text: "Can a reader get it back?",
                },
              ],
            },
          ],
        }),
        message(862, "14:44", claude, "Both answered in place.\n\n```mermaid\nflowchart LR\n  A[Two offline edits] --> B{Same paragraph?}\n  B -- No --> C[Keep both]\n  B -- Yes --> D[Show the newer]\n  D --> E[Older one in history]\n```", {
          artifacts: [
            {
              kind: "annotation_replies",
              to: ulid(861),
              items: [
                { n: 1, state: "addressed", text: "8 of 400 sample edits, 2%." },
                { n: 2, state: "addressed", text: "Yes. History shows it with a Restore button." },
              ],
            },
            { kind: "decision", ask_id: ulid(811), question: "How should two devices settle an edit conflict?" },
          ],
        }),
      ],
      "sync/conflicts",
    ),
    thread(THREAD_OFFLINE, "Images are missing when I read offline", ["bug"], [
      message(870, "13:10", null, "Saved an article on the train, the photos were blank."),
      message(871, "13:22", CODEX, "Found it: only the text was saved. Images now go into the same offline copy; about 1.2 MB per article."),
      message(872, "13:25", null, "Good. Keep a limit so it does not fill the phone.", {
        reactions: [{ emoji: "👍", actor: { role: "agent", agent: CODEX }, at: at("13:26") }],
      }),
    ]),
    thread(THREAD_ONBOARDING, "First launch: start with an example article?", ["feature"], [
      message(880, "11:40", claude, "An empty library looks broken on first launch. I could ship one short article that explains highlights."),
      message(881, "11:52", null, "Yes, but let people delete it."),
      message(882, "11:58", claude, "Done. It is an ordinary article, so it deletes like any other."),
    ]),
  ];
}

const step = (partial: Partial<FeatureState> & Pick<FeatureState, "node" | "title" | "slice">) =>
  feature({ milestone: "Beta", ...partial });

function plan(): FeatureState[] {
  return [
    step({ node: "library/import", title: "Import saved articles", slice: "Library", progress: "verified", unblocks: ["library/search"] }),
    step({
      node: "library/search",
      title: "Search saved articles",
      slice: "Library",
      progress: "doing",
      phase: "in_review",
      attempt: SEARCH_ATTEMPT,
      session: SEARCHER,
      depends_on: ["library/import"],
      unblocks: ["release/beta"],
    }),
    step({
      node: "sync/conflicts",
      title: "Edit conflicts",
      slice: "Sync",
      progress: "doing",
      gate: "awaiting_decision",
      attempt: ulid(826),
      session: ulid(801),
      depends_on: ["sync/model"],
      waits_on: [`decision:${ulid(811)}`],
      unblocks: ["sync/offline"],
    }),
    step({ node: "sync/offline", title: "Offline sync", slice: "Sync", gate: "awaiting_upstream", depends_on: ["sync/conflicts"], unblocks: ["release/beta"] }),
    step({
      node: "feeds/watch",
      title: "Watch feeds for broken links",
      slice: "Library",
      kind: "watch",
      watch_for: "a saved article that stops loading",
      watching_since: at("09:00"),
      progress: "doing",
    }),
    step({
      node: "release/beta",
      title: "Beta release",
      slice: "Release",
      gate: "awaiting_upstream",
      depends_on: ["library/search", "sync/offline", "reader/highlights"],
    }),
  ];
}

function meter(partial: Partial<Resource> & Pick<Resource, "label" | "unit" | "window">): Resource {
  return {
    access: "CLI",
    capability: "Coding",
    revision: ulid(890),
    mode: "propose",
    session: null,
    planned: null,
    limit: null,
    actual: null,
    stale: false,
    overallocated: false,
    observation: null,
    conflicts: [],
    adjustment: null,
    history: [],
    ...partial,
  };
}

const RESOURCES: Record<string, Resource> = {
  "team-week": meter({
    label: "Team subscription",
    unit: "%",
    window: "week",
    mode: "adaptive",
    planned: 40_000,
    limit: 55_000,
    actual: 22_000,
    adjustment: "applied",
    observation: { at: at("14:50"), remaining: 61_000, source: "CLI", confidence: "measured", reset: "2026-12-14T00:00:00.000Z", unassigned_delta: null },
  }),
  "image-api": meter({
    label: "Image API",
    unit: "USD",
    window: "lifetime",
    capability: "Cover art",
    planned: 20_000,
    limit: 25_000,
    actual: 7_400,
    observation: { at: at("14:20"), remaining: 32_600, source: "API", confidence: "measured", reset: null, unassigned_delta: null },
  }),
};

export function tellLantern(project: ProjectState, session: string): void {
  const claude = CLAUDE(session);
  for (const item of plan()) project.features[item.node] = item;
  Object.assign(project.features["sync/model"]!, { milestone: "Beta", unblocks: ["sync/conflicts"] });
  Object.assign(project.features["reader/typography"]!, { milestone: "Beta", unblocks: ["reader/highlights"] });
  Object.assign(project.features["reader/highlights"]!, {
    milestone: "Beta",
    depends_on: ["reader/typography"],
    gate: "awaiting_upstream",
    unblocks: ["release/beta"],
  });
  project.sessions[SEARCHER] = {
    id: SEARCHER,
    host: HOST,
    harness: "codex",
    last_event: ulid(825),
    last_event_ts: at("14:52"),
    current_node: "library/search",
    liveness: "quiet",
    stalled_on: [],
  };
  project.deliveries[SEARCH_DELIVERY] = REVIEW;
  project.needs_you.push(REVIEW_NEED);
  project.summary.needs_count = project.needs_you.length;
  project.points = { [POINT.id]: POINT };
  project.resources = RESOURCES;
  project.reports = [
    {
      id: CONFLICT_REPORT,
      node: "sync/conflicts",
      title: "Edit conflicts: three ways compared",
      summary: "Merging by paragraph keeps 98% of edits and rarely asks the reader.",
      report: REPORT,
      kind: "proposal",
      domain: "arch",
      ts: at("14:30"),
      session,
      harness: "claude_code",
    },
  ];
  project.decisions[ulid(811)]!.card.report = REPORT;
  project.mail = Object.fromEntries(threads(claude).map((item) => [item.id, item]));
  settle(project);
}

export function seedShowcaseAgents(project: ProjectState, anchor: string): void {
  seedAgentsFixture(project, anchor, true);
}
