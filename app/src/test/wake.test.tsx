import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { ApiError } from "../api/client";
import { ClientContext } from "../api/store";
import type {
  ProjectState,
  ProjectWakeState,
  RequestWakeRequest,
  SetWakeConfigRequest,
  WakeRequestState,
} from "../api/types";
import type { InboxSelection } from "../state/ui";
import { WakeAction } from "../components/WakeAction";
import { WakeSettings } from "../components/WakeSettings";
import { agentLive, defaultWakeOption, projectWakeMode, projectWakeModes, relevantWake, wakeOptions, wakeView } from "../state/wake";
import { MailboxView } from "../views/MailboxView";
import { EVALUATED_AT, FakeClient, makeProject, makeSnapshot } from "./fixtures";

const LOCAL = "h-01h0000000000000000000000";
const MINI = "h-01h0000000000000000000mini";

const ONE_HOST: ProjectWakeState = {
  hosts: [
    {
      host: LOCAL,
      primary: true,
      updated_at: EVALUATED_AT,
      profiles: [{ id: "claude", label: "Claude Code", harness: "claude_code" }],
    },
  ],
};

const TWO_HOSTS: ProjectWakeState = {
  hosts: [
    {
      host: MINI,
      updated_at: EVALUATED_AT,
      profiles: [
        { id: "codex", label: "Codex headless", harness: "codex" },
        { id: "pi", label: "pi in Herdr", harness: "pi" },
      ],
    },
    {
      host: LOCAL,
      primary: true,
      updated_at: EVALUATED_AT,
      profiles: [{ id: "claude", label: "Claude Code", harness: "claude_code" }],
    },
  ],
};

function quietProject(slug: string, wake?: ProjectWakeState): ProjectState {
  const base = makeProject(slug);
  return makeProject(slug, {
    summary: { ...base.summary, active_agents: 0, stalled_agents: 0, feature_counts: {} },
    features: {},
    ...(wake ? { wake: structuredClone(wake) } : {}),
  });
}

function clientWith(project: ProjectState): FakeClient {
  const snapshot = makeSnapshot();
  snapshot.state.projects[project.summary.slug] = project;
  snapshot.local.host = LOCAL;
  return new FakeClient(snapshot);
}

function Harness({ client, slug, threadId }: { client: FakeClient; slug: string; threadId?: string }) {
  const [, setTick] = useState(0);
  const project = client.snapshot.state.projects[slug]!;
  const thread = threadId ? project.mail?.[threadId] : undefined;
  return (
    <ClientContext.Provider value={client}>
      <WakeAction
        project={project}
        snapshot={client.snapshot}
        {...(thread ? { thread } : {})}
        anchor={client.snapshot.state.evaluated_at}
        canMutate
        onRefresh={() => setTick((tick) => tick + 1)}
      />
    </ClientContext.Provider>
  );
}

function wakeCalls(client: FakeClient): RequestWakeRequest[] {
  return client.calls.filter((call) => call.command === "request_wake").map((call) => call.request as RequestWakeRequest);
}

function setLatest(client: FakeClient, slug: string, patch: Partial<WakeRequestState>): void {
  const wake = client.snapshot.state.projects[slug]!.wake!;
  const latest = { ...wake.latest!, ...patch };
  wake.latest = latest;
  wake.requests = { ...(wake.requests ?? {}), [latest.id]: latest };
}

function post(client: FakeClient, slug: string, body: string): string {
  const result = client.mailbox.post(client.snapshot.state.projects[slug], { project: slug, body });
  if ("refused" in result) throw new Error(result.refused.message);
  return result.thread_id;
}

describe("wake derivations", () => {
  it("mirrors the runner's live check and the core's designated host", () => {
    expect(agentLive(makeProject("busy"))).toBe(true);
    expect(agentLive(quietProject("quiet"))).toBe(false);
    const seen = quietProject("seen");
    seen.observed_agents = [
      { host: LOCAL, observer_key: "k", harness: "codex", state: "waiting", since: EVALUATED_AT, updated_at: EVALUATED_AT },
    ];
    expect(agentLive(seen)).toBe(false);
    seen.observed_agents[0]!.state = "working";
    expect(agentLive(seen)).toBe(true);
    seen.observed_agents[0]!.state = "permission";
    expect(agentLive(seen)).toBe(true);

    const project = quietProject("quiet", TWO_HOSTS);
    expect(wakeOptions(project).map((option) => `${option.host}:${option.profile.id}`)).toEqual([
      `${LOCAL}:claude`,
      `${MINI}:codex`,
      `${MINI}:pi`,
    ]);
    expect(defaultWakeOption(project)?.profile.id).toBe("claude");
  });

  it("keeps a finished wake on screen for a while, an in-flight one until it expires", () => {
    const project = quietProject("quiet", ONE_HOST);
    const base: WakeRequestState = {
      id: "01J0000000000000000000W001",
      trigger: { type: "manual" },
      status: "started",
      requested_at: "2026-02-10T14:50:00.000Z",
      updated_at: "2026-02-10T14:55:00.000Z",
    };
    project.wake!.latest = base;
    expect(relevantWake(project, EVALUATED_AT)?.status).toBe("started");
    project.wake!.latest = { ...base, updated_at: "2026-02-10T14:00:00.000Z" };
    expect(relevantWake(project, EVALUATED_AT)).toBeUndefined();
    project.wake!.latest = { ...base, status: "claimed", requested_at: "2026-02-10T14:30:00.000Z" };
    expect(relevantWake(project, EVALUATED_AT)?.status).toBe("claimed");
    project.wake!.latest = { ...base, status: "requested", requested_at: "2026-02-10T13:30:00.000Z" };
    expect(relevantWake(project, EVALUATED_AT)).toBeUndefined();
  });

  it("asks inside a Thread only while it waits on an agent", () => {
    const project = quietProject("quiet", ONE_HOST);
    const client = clientWith(project);
    const id = post(client, "quiet", "Anyone there?");
    const thread = client.snapshot.state.projects.quiet!.mail![id]!;
    expect(wakeView(client.snapshot.state.projects.quiet!, EVALUATED_AT, thread)?.offer).toBe(true);
    expect(wakeView(client.snapshot.state.projects.quiet!, EVALUATED_AT, { ...thread, status: "resolved" })).toBeNull();
  });
});

describe("WakeAction", () => {
  it("stays hidden when no computer is armed for the project", () => {
    const client = clientWith(quietProject("quiet"));
    const { container } = render(<Harness client={client} slug="quiet" />);
    expect(container).toBeEmptyDOMElement();
    expect(screen.queryByRole("button", { name: /Wake agent/ })).not.toBeInTheDocument();
  });

  it("stays hidden while an agent is live on the project", () => {
    const busy = makeProject("busy", { wake: structuredClone(ONE_HOST) });
    const client = clientWith(busy);
    const { container } = render(<Harness client={client} slug="busy" />);
    expect(container).toBeEmptyDOMElement();
  });

  it("offers one calm button with no live agent and an armed computer, and asks for the wake", async () => {
    const user = userEvent.setup();
    const client = clientWith(quietProject("quiet", ONE_HOST));
    const id = post(client, "quiet", "Please look at the build");
    render(<Harness client={client} slug="quiet" threadId={id} />);

    const button = screen.getByRole("button", { name: "Wake agent" });
    expect(button).toHaveAttribute("title", "Wakes This computer · Claude Code");
    expect(screen.queryByRole("button", { name: "Choose a computer and profile" })).not.toBeInTheDocument();
    await user.click(button);

    await waitFor(() => expect(wakeCalls(client)).toHaveLength(1));
    expect(wakeCalls(client)[0]).toEqual({ project: "quiet", thread_id: id });
    expect(await screen.findByRole("status")).toHaveTextContent("Wake requested…");
    expect(screen.queryByRole("button", { name: "Wake agent" })).not.toBeInTheDocument();
    expect(client.snapshot.state.projects.quiet!.wake!.latest).toMatchObject({
      status: "requested",
      trigger: { type: "thread", thread_id: id },
    });
  });

  it("picks a computer and profile from the menu when several are armed", async () => {
    const user = userEvent.setup();
    const client = clientWith(quietProject("quiet", TWO_HOSTS));
    render(<Harness client={client} slug="quiet" />);

    await user.click(screen.getByRole("button", { name: "Choose a computer and profile" }));
    const menu = screen.getByRole("menu");
    const items = within(menu).getAllByRole("menuitem");
    expect(items.map((item) => item.textContent)).toEqual([
      "This computerClaude Code",
      "host · miniCodex headless",
      "host · minipi in Herdr",
    ]);
    await user.click(items[2]!);

    await waitFor(() => expect(wakeCalls(client)).toHaveLength(1));
    expect(wakeCalls(client)[0]).toEqual({ project: "quiet", target_host: MINI, profile: "pi" });
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(await screen.findByRole("status")).toHaveTextContent("Wake requested…");
    expect(screen.getByRole("status")).toHaveTextContent("host · mini · pi in Herdr");
  });

  it("follows the wake requested → claimed → started, and says when it was skipped", async () => {
    const user = userEvent.setup();
    const client = clientWith(quietProject("quiet", ONE_HOST));
    const { rerender } = render(<Harness client={client} slug="quiet" />);
    await user.click(screen.getByRole("button", { name: "Wake agent" }));
    expect(await screen.findByRole("status")).toHaveTextContent("Wake requested…");

    setLatest(client, "quiet", { status: "claimed", host: LOCAL });
    rerender(<Harness client={client} slug="quiet" />);
    expect(screen.getByRole("status")).toHaveTextContent("Starting agent…");
    expect(screen.getByRole("status")).toHaveTextContent("This computer");

    setLatest(client, "quiet", { status: "started", profile: "claude" });
    rerender(<Harness client={client} slug="quiet" />);
    expect(screen.getByRole("status")).toHaveTextContent("Agent started");
    expect(screen.getByRole("status")).toHaveTextContent("This computer · Claude Code");

    setLatest(client, "quiet", { status: "skipped", detail: "cooldown" });
    rerender(<Harness client={client} slug="quiet" />);
    expect(screen.getByRole("status")).toHaveTextContent("Skipped (agent already live / cooldown)");
    expect(screen.getByRole("status")).toHaveTextContent("cooldown");
    expect(screen.getByRole("group", { name: "Cold wake" })).toHaveAttribute("data-status", "skipped");
  });

  it("shows a failure with its reason and retries the same target", async () => {
    const user = userEvent.setup();
    const client = clientWith(quietProject("quiet", TWO_HOSTS));
    client.snapshot.state.projects.quiet!.wake!.latest = {
      id: "01J0000000000000000000W009",
      trigger: { type: "manual" },
      target_host: MINI,
      profile: "codex",
      host: MINI,
      status: "failed",
      detail: "spawn_failed",
      requested_at: "2026-02-10T14:58:00.000Z",
      updated_at: "2026-02-10T14:59:00.000Z",
    };
    render(<Harness client={client} slug="quiet" />);

    const status = screen.getByRole("status");
    expect(status).toHaveTextContent("Wake failed");
    expect(status).toHaveTextContent("spawn_failed");
    expect(status).toHaveTextContent("host · mini · Codex headless");
    await user.click(screen.getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(wakeCalls(client)).toHaveLength(1));
    expect(wakeCalls(client)[0]).toEqual({ project: "quiet", target_host: MINI, profile: "codex" });
    expect(await screen.findByRole("status")).toHaveTextContent("Wake requested…");
  });

  it("says why a request was refused", async () => {
    const user = userEvent.setup();
    const client = clientWith(quietProject("quiet", ONE_HOST));
    client.wakeError = new ApiError({
      code: "E_CONTEXT",
      message: "No armed computer offers that wake target.",
      hint: "",
      retryable: false,
    });
    render(<Harness client={client} slug="quiet" />);
    await user.click(screen.getByRole("button", { name: "Wake agent" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("No armed computer offers that wake target.");
    expect(screen.getByRole("button", { name: "Wake agent" })).toBeEnabled();
  });
});

describe("wake in Threads", () => {
  function Channel({ client, initial }: { client: FakeClient; initial: InboxSelection }) {
    const [selection, setSelection] = useState(initial);
    const [, setTick] = useState(0);
    return (
      <ClientContext.Provider value={client}>
        <MailboxView
          snapshot={client.snapshot}
          selection={selection}
          canMutate
          embedded
          onNavigate={setSelection}
          onOpenProject={vi.fn()}
          onOpenStep={vi.fn()}
          onRefresh={() => setTick((tick) => tick + 1)}
        />
      </ClientContext.Provider>
    );
  }

  it("offers a wake with the channel's message box, above the stream, when nobody is live", async () => {
    const client = clientWith(quietProject("quiet", ONE_HOST));
    post(client, "quiet", "Is anyone on this?");
    render(<Channel client={client} initial={{ kind: "inbox", project: "quiet" }} />);
    const foot = document.querySelector<HTMLElement>(".chan-foot")!;
    const wake = within(foot).getByRole("button", { name: "Wake agent" });
    expect(wake).toBeInTheDocument();
    expect(foot.parentElement?.firstElementChild).toBe(foot);
    const box = within(foot).getByRole("textbox", { name: "Message #quiet…" });
    const row = document.querySelector<HTMLElement>(".chan-stream .chan-msgs > li")!;
    expect(wake.compareDocumentPosition(box) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(box.compareDocumentPosition(row) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("offers a Thread-scoped wake in the drawer while the Thread has no reply", async () => {
    const user = userEvent.setup();
    const client = clientWith(quietProject("quiet", ONE_HOST));
    const id = post(client, "quiet", "Is anyone on this?");
    render(<Channel client={client} initial={{ kind: "inbox", project: "quiet", threadId: id }} />);
    const drawer = screen.getByRole("complementary", { name: "Thread" });
    expect(document.querySelector(".chan-foot .wake")).toBeNull();
    await user.click(within(drawer).getByRole("button", { name: "Wake agent" }));
    await waitFor(() => expect(wakeCalls(client)).toEqual([{ project: "quiet", thread_id: id }]));
    expect(await within(drawer).findByRole("status")).toHaveTextContent("Wake requested…");
  });

  it("shows nothing in the channel of a project with a live agent", () => {
    const client = clientWith(makeProject("busy", { wake: structuredClone(ONE_HOST) }));
    render(<Channel client={client} initial={{ kind: "inbox", project: "busy" }} />);
    expect(screen.queryByRole("button", { name: "Wake agent" })).not.toBeInTheDocument();
  });
});

describe("WakeSettings", () => {
  function renderSettings(client = new FakeClient()) {
    render(
      <ClientContext.Provider value={client}>
        <WakeSettings snapshot={client.snapshot} />
      </ClientContext.Provider>,
    );
    return client;
  }

  function wakeOn(profile = false): FakeClient {
    const client = new FakeClient();
    client.wake.config = {
      ...client.wake.config,
      enabled: true,
      ...(profile ? { profiles: { claude: { label: "Claude Code", harness: "claude_code", driver: "herdr" } } } : {}),
    };
    return client;
  }

  function lastSaved(client: FakeClient): SetWakeConfigRequest["config"] {
    const calls = client.calls.filter((call) => call.command === "set_wake_config");
    return (calls[calls.length - 1]!.request as SetWakeConfigRequest).config;
  }

  it("loads this computer's wake.json and opts in honestly", async () => {
    const user = userEvent.setup();
    const client = renderSettings();
    expect(screen.getByText("Reading wake.json…")).toBeInTheDocument();
    const toggle = await screen.findByRole("switch", { name: "Enable cold wake on this computer" });
    expect(client.calls.some((call) => call.command === "get_wake_config")).toBe(true);
    expect(toggle).toHaveAttribute("aria-checked", "false");
    expect(screen.getByText(/the Vault only sees profile names, never commands/)).toBeInTheDocument();
    expect(screen.getByText(/wake\.json$/)).toBeInTheDocument();

    await user.click(toggle);
    await waitFor(() => expect(lastSaved(client)).toMatchObject({ v: 1, enabled: true }));
    expect(await screen.findByRole("status")).toHaveTextContent("Saved.");
    expect(screen.getByRole("switch", { name: "Enable cold wake on this computer" })).toHaveAttribute("aria-checked", "true");
  });

  it("stays calm before Wake is set up: the switch and one line, no project table, nothing red", async () => {
    const user = userEvent.setup();
    const client = renderSettings();
    const toggle = await screen.findByRole("switch", { name: "Enable cold wake on this computer" });
    expect(toggle).toHaveAttribute("aria-checked", "false");
    expect(document.querySelector('[data-wake-state="off"]')).toHaveTextContent(/^Off\. Turn it on/);
    expect(screen.queryAllByRole("checkbox")).toHaveLength(0);
    expect(document.querySelector(".wk-projects")).toBeNull();
    expect(screen.queryByRole("combobox", { name: "Dispatcher" })).toBeNull();
    expect(screen.queryByRole("switch", { name: "Warm wake live Herdr sessions" })).toBeNull();
    expect(screen.queryByLabelText("Max wakes per hour")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(document.querySelector(".err")).toBeNull();

    await user.click(toggle);
    await waitFor(() => expect(lastSaved(client)).toMatchObject({ enabled: true }));
    expect(await screen.findByText(/^Add a profile first\./)).toBeInTheDocument();
    expect(document.querySelector(".wk-projects")).toBeNull();
    expect(screen.queryAllByRole("checkbox")).toHaveLength(0);
    expect(screen.getByRole("button", { name: "Add profile" })).toBeInTheDocument();
    expect(document.querySelector('[data-wake-state="off"]')).toBeNull();
  });

  it("shows the per-project table once Wake is on and a profile exists", async () => {
    renderSettings(wakeOn(true));
    expect(await screen.findByRole("checkbox", { name: "Primary · alpha" })).toBeInTheDocument();
    expect(document.querySelector(".wk-projects")).not.toBeNull();
    expect(screen.queryByText(/^Add a profile first\./)).toBeNull();
    expect(screen.getByRole("combobox", { name: "Dispatcher" })).toBeInTheDocument();
  });

  it("marks projects primary and opts them into auto-wake", async () => {
    const user = userEvent.setup();
    const client = renderSettings(wakeOn(true));
    const auto = await screen.findByRole("checkbox", { name: "Auto-wake Threads · alpha" });
    expect(auto).toBeDisabled();
    await user.click(screen.getByRole("checkbox", { name: "Primary · alpha" }));
    await waitFor(() => expect(lastSaved(client).primary_for_projects).toEqual(["alpha"]));
    await waitFor(() => expect(screen.getByRole("checkbox", { name: "Auto-wake Threads · alpha" })).toBeEnabled());
    await user.click(screen.getByRole("checkbox", { name: "Auto-wake Threads · alpha" }));
    await waitFor(() => expect(lastSaved(client).auto_wake_projects).toEqual(["alpha"]));

    await user.click(screen.getByRole("checkbox", { name: "Primary · alpha" }));
    await waitFor(() => expect(lastSaved(client).primary_for_projects).toBeUndefined());
    expect(lastSaved(client).auto_wake_projects).toBeUndefined();
  });

  it("adds, edits and removes profiles", async () => {
    const user = userEvent.setup();
    const client = renderSettings(wakeOn());
    await user.click(await screen.findByRole("button", { name: "Add profile" }));
    const form = screen.getByRole("form", { name: "Profiles" });

    await user.type(within(form).getByLabelText("Id"), "Bad Id");
    await user.type(within(form).getByLabelText("Label"), "Codex");
    await user.click(within(form).getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/An id is 1 to 32/);
    expect(client.calls.some((call) => call.command === "set_wake_config")).toBe(false);

    await user.clear(within(form).getByLabelText("Id"));
    await user.type(within(form).getByLabelText("Id"), "codex");
    await user.selectOptions(within(form).getByLabelText("Harness"), "codex");
    await user.selectOptions(within(form).getByLabelText("Driver"), "cli_headless");
    await user.type(within(form).getByLabelText(/Extra arguments/), "--model{Enter}fast");
    await user.click(within(form).getByLabelText("May auto-wake for waiting Threads"));
    await user.click(within(form).getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(lastSaved(client).profiles).toEqual({
        codex: { label: "Codex", harness: "codex", driver: "cli_headless", extra_args: ["--model", "fast"], auto_wake_threads: true },
      }),
    );
    expect(screen.queryByRole("form", { name: "Profiles" })).not.toBeInTheDocument();
    expect(screen.getByText("Codex")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Edit Codex" }));
    const edit = screen.getByRole("form", { name: "Profiles" });
    await user.clear(within(edit).getByLabelText("Label"));
    await user.type(within(edit).getByLabelText("Label"), "Codex fast");
    await user.click(within(edit).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(lastSaved(client).profiles?.codex?.label).toBe("Codex fast"));

    await user.click(await screen.findByRole("button", { name: "Remove Codex fast" }));
    await waitFor(() => expect(lastSaved(client).profiles).toBeUndefined());
    expect(screen.getByText(/No profiles/)).toBeInTheDocument();
  });

  it("saves limits and lists the agents it woke", async () => {
    const user = userEvent.setup();
    const client = wakeOn();
    client.wake.children = [
      { project: "alpha", profile: "claude", wake: "01J0000000000000000000W001", pid: 4242, process_start: 1, started_at: EVALUATED_AT },
    ];
    renderSettings(client);
    expect(await screen.findByText("alpha · claude · pid 4242")).toBeInTheDocument();

    const cooldown = screen.getByLabelText("Cooldown (s)");
    expect(cooldown).toHaveValue(60);
    await user.clear(cooldown);
    await user.type(cooldown, "300");
    await user.click(screen.getByRole("button", { name: "Save limits" }));
    await waitFor(() => expect(lastSaved(client).limits).toMatchObject({ cooldown_s: 300, debounce_s: 15 }));
  });

  it("turns warm Herdr wakes on and off and keeps the field out of wake.json when off", async () => {
    const user = userEvent.setup();
    const client = renderSettings(wakeOn());
    const warm = await screen.findByRole("switch", { name: "Warm wake live Herdr sessions" });
    expect(warm).toHaveAttribute("aria-checked", "false");
    expect(screen.getByText(/only when it is idle/)).toBeInTheDocument();
    await user.click(warm);
    await waitFor(() => expect(lastSaved(client).warm_wake_herdr).toBe(true));
    expect(client.wake.config.warm_wake_herdr).toBe(true);
    expect(screen.getByRole("switch", { name: "Warm wake live Herdr sessions" })).toHaveAttribute("aria-checked", "true");
    await user.click(screen.getByRole("switch", { name: "Warm wake live Herdr sessions" }));
    await waitFor(() => expect(lastSaved(client)).not.toHaveProperty("warm_wake_herdr"));
  });

  it("picks a dispatcher among the profiles, follows its rename and clears it on removal", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    client.wake.config = {
      ...client.wake.config,
      enabled: true,
      profiles: {
        claude: { label: "Claude Code", harness: "claude_code", driver: "herdr" },
        disp: { label: "Router agent", harness: "claude_code", driver: "cli_headless" },
      },
    };
    renderSettings(client);
    const select = await screen.findByRole("combobox", { name: "Dispatcher" });
    expect(select).toHaveValue("");
    expect(within(select).getByRole("option", { name: "None (cold wake only)" })).toBeInTheDocument();
    await user.selectOptions(select, "disp");
    await waitFor(() => expect(lastSaved(client).dispatcher_profile).toBe("disp"));
    const row = document.querySelector('[data-profile="disp"]') as HTMLElement;
    expect(within(row).getByText("Dispatcher")).toBeInTheDocument();
    expect(within(document.querySelector('[data-profile="claude"]') as HTMLElement).queryByText("Dispatcher")).toBeNull();

    await user.selectOptions(screen.getByRole("combobox", { name: "Dispatcher" }), "");
    await waitFor(() => expect(lastSaved(client)).not.toHaveProperty("dispatcher_profile"));
    await user.selectOptions(screen.getByRole("combobox", { name: "Dispatcher" }), "disp");
    await waitFor(() => expect(lastSaved(client).dispatcher_profile).toBe("disp"));

    await user.click(screen.getByRole("button", { name: "Edit Router agent" }));
    const edit = screen.getByRole("form", { name: "Profiles" });
    await user.clear(within(edit).getByLabelText("Id"));
    await user.type(within(edit).getByLabelText("Id"), "router");
    await user.click(within(edit).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(lastSaved(client).dispatcher_profile).toBe("router"));
    expect(lastSaved(client).profiles).not.toHaveProperty("disp");
    expect(screen.getByRole("combobox", { name: "Dispatcher" })).toHaveValue("router");

    await user.click(await screen.findByRole("button", { name: "Remove Router agent" }));
    await waitFor(() => expect(lastSaved(client).profiles).not.toHaveProperty("router"));
    expect(lastSaved(client)).not.toHaveProperty("dispatcher_profile");
    expect(lastSaved(client).profiles).toHaveProperty("claude");
    expect(screen.getByRole("combobox", { name: "Dispatcher" })).toHaveValue("");
  });

  it("drops a dispatcher that names no profile instead of sending it to the host", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    client.wake.config = {
      ...client.wake.config,
      profiles: { claude: { label: "Claude Code", harness: "claude_code", driver: "herdr" } },
      dispatcher_profile: "ghost",
    };
    renderSettings(client);
    await user.click(await screen.findByRole("switch", { name: "Enable cold wake on this computer" }));
    await waitFor(() => expect(lastSaved(client)).toMatchObject({ enabled: true }));
    expect(lastSaved(client)).not.toHaveProperty("dispatcher_profile");
    expect(client.wake.write({ config: { ...client.wake.config, dispatcher_profile: "ghost" } }, [])).toMatchObject({
      refused: { field: "/dispatcher_profile" },
    });
  });

  function projectRow(slug: string): HTMLElement {
    const box = screen.getByRole("checkbox", { name: `Primary · ${slug}` });
    return box.closest("li") as HTMLElement;
  }

  it("badges each project with how it wakes instead of a blanket Armed", async () => {
    const user = userEvent.setup();
    const client = new FakeClient();
    client.wake.config = {
      ...client.wake.config,
      enabled: true,
      warm_wake_herdr: true,
      primary_for_projects: ["beta"],
      auto_wake_projects: ["beta"],
      dispatcher_profile: "claude",
      profiles: {
        claude: { label: "Claude Code", harness: "claude_code", driver: "herdr" },
        auto: { label: "Auto", harness: "claude_code", driver: "herdr", projects: ["beta"], auto_wake_threads: true },
      },
    };
    renderSettings(client);
    await screen.findByRole("checkbox", { name: "Primary · alpha" });
    expect(screen.queryByText("Armed")).toBeNull();

    const alpha = projectRow("alpha");
    expect(alpha).toHaveAttribute("data-wake-mode", "warm_only");
    const warm = within(alpha).getByText("Warm only");
    expect(warm).toHaveClass("sbadge", "wk-warm");
    expect(warm).not.toHaveClass("ok");
    expect(warm).toHaveAttribute("title", expect.stringMatching(/live Herdr terminal/));

    const beta = projectRow("beta");
    expect(beta).toHaveAttribute("data-wake-mode", "cold_and_warm");
    expect(within(beta).getByText("Cold + Warm")).toHaveClass("sbadge", "ok");
    expect(within(beta).queryByRole("button", { name: /Enable cold auto/ })).toBeNull();

    const gamma = projectRow("gamma");
    expect(gamma).toHaveAttribute("data-wake-mode", "disabled");
    expect(gamma.querySelector(".sbadge")).toBeNull();
    expect(within(gamma).queryByRole("button", { name: /Enable cold auto/ })).toBeNull();

    expect(screen.getByRole("checkbox", { name: "Auto-wake Threads · alpha" })).toBeDisabled();

    await user.click(within(alpha).getByRole("button", { name: "Enable cold auto · alpha" }));
    await waitFor(() => expect(lastSaved(client).primary_for_projects).toEqual(["alpha", "beta"]));
    expect(lastSaved(client).auto_wake_projects).toEqual(["alpha", "beta"]);
    await waitFor(() => expect(projectRow("alpha")).toHaveAttribute("data-wake-mode", "cold_and_warm"));
    expect(within(projectRow("alpha")).getByText("Cold + Warm")).toHaveClass("ok");
    expect(within(projectRow("alpha")).queryByRole("button", { name: /Enable cold auto/ })).toBeNull();

    await user.click(screen.getByRole("switch", { name: "Warm wake live Herdr sessions" }));
    await waitFor(() => expect(projectRow("alpha")).toHaveAttribute("data-wake-mode", "cold_only"));
    expect(within(projectRow("alpha")).getByText("Cold auto")).toHaveClass("sbadge", "ok");
    expect(within(projectRow("beta")).getByText("Cold auto")).toBeInTheDocument();
  });

  it("derives the modes for an older host and says what cold auto still needs", async () => {
    const client = new FakeClient();
    client.wake.config = {
      ...client.wake.config,
      enabled: true,
      primary_for_projects: ["alpha"],
      auto_wake_projects: ["alpha"],
      profiles: { claude: { label: "Claude Code", harness: "claude_code", driver: "herdr" } },
    };
    const read = client.wake.read.bind(client.wake);
    client.wake.read = (linked) => {
      const { project_modes: _dropped, ...older } = read(linked);
      return older;
    };
    renderSettings(client);
    await screen.findByRole("checkbox", { name: "Primary · alpha" });
    const alpha = projectRow("alpha");
    expect(alpha).toHaveAttribute("data-wake-mode", "manual_only");
    const manual = within(alpha).getByText("Manual only");
    expect(manual).toHaveAttribute("class", "sbadge");
    expect(manual).toHaveAttribute("title", expect.stringMatching(/press Wake agent/));
    expect(within(alpha).getByText(/Cold auto needs a profile that may auto-wake/)).toBeInTheDocument();
    expect(within(alpha).queryByRole("button", { name: /Enable cold auto/ })).toBeNull();
    expect(within(projectRow("beta")).queryByText(/Cold auto needs/)).toBeNull();
  });

  it("keeps out-of-range limits from reaching the host, and shows the host's refusal", async () => {
    const user = userEvent.setup();
    const client = renderSettings(wakeOn());
    const hourly = await screen.findByLabelText("Max wakes per hour");
    expect(hourly).toHaveAttribute("max", "60");
    await user.clear(hourly);
    await user.type(hourly, "99");
    await user.click(screen.getByRole("button", { name: "Save limits" }));
    expect(client.calls.some((call) => call.command === "set_wake_config")).toBe(false);

    client.wakeError = new ApiError({
      code: "E_VALIDATION",
      message: "Invalid wake configuration.",
      hint: "",
      retryable: false,
    });
    await user.click(screen.getByRole("switch", { name: "Enable cold wake on this computer" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Invalid wake configuration.");
    expect(screen.getByRole("switch", { name: "Enable cold wake on this computer" })).toHaveAttribute("aria-checked", "true");
    expect(client.wake.config.enabled).toBe(true);
  });
});

describe("projectWakeMode", () => {
  const base = { v: 1, enabled: true, limits: { debounce_s: 15, cooldown_s: 60, max_concurrent_per_project: 1, max_wakes_per_hour: 6 } };
  const linked = new Set(["alpha", "beta", "gamma"]);
  const profiles = {
    claude: { label: "Claude Code", harness: "claude_code" as const, driver: "herdr" as const },
    auto: { label: "Auto", harness: "claude_code" as const, driver: "herdr" as const, projects: ["alpha"], auto_wake_threads: true },
  };

  it("mirrors the core: cold needs primary, opt-in and an automatic profile; warm and manual are told apart", () => {
    const config = { ...base, profiles, primary_for_projects: ["alpha", "beta", "delta"], auto_wake_projects: ["alpha", "beta"] };
    expect(projectWakeModes(config, linked, ["alpha", "beta", "gamma"])).toEqual({
      alpha: "cold_only",
      beta: "manual_only",
      delta: "disabled",
      gamma: "manual_only",
    });
    const warm = { ...config, warm_wake_herdr: true };
    expect(projectWakeMode(warm, "alpha", linked)).toBe("cold_and_warm");
    expect(projectWakeMode(warm, "beta", linked)).toBe("warm_only");
    expect(projectWakeMode({ ...warm, dispatcher_profile: "claude" }, "beta", linked)).toBe("cold_and_warm");
    expect(projectWakeMode({ ...warm, enabled: false }, "alpha", linked)).toBe("disabled");
    expect(projectWakeMode({ ...base }, "alpha", linked)).toBe("disabled");
  });
});
