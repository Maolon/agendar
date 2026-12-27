import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import type { ActivityItem, DecisionPoint } from "../api/types";
import { ClientContext } from "../api/store";
import { DecisionPoints, TrayPoints } from "../components/DecisionPoints";
import { highlights } from "../state/highlights";
import { FakeClient, makeProject, ulid } from "./fixtures";

function sample() {
  const project = makeProject("alpha");
  const step = project.features["core/one"]!;
  const point: DecisionPoint = {
    id: ulid(23), revision: ulid(23), node: step.node, attempt: ulid(22),
    agent: {session: ulid(21), harness: "codex"}, ts: "2026-12-13T14:00:00.000Z",
    report: { choice: "Hide archives", next: "Write tests", reason: "Fewer duplicates",
      consequence: "Users need a filter", user_visible: true, scope_change: false, costly: false },
    held: false, applied: false, pending: null, outcome: null, detail: null,
  };
  project.points = {[point.id]: point};
  Object.assign(step, {session: point.agent.session, attempt: point.attempt, progress: "doing"});
  return {project, point};
}

it("opens the same point, sends discussion to the owner, previews abort and waits for confirmation", async () => {
  const user = userEvent.setup();
  const client = new FakeClient();
  const open = vi.fn();
  const request = vi.spyOn(client, "requestPoint");
  const mail = vi.spyOn(client, "mailPost");
  const {project, point} = sample();
  const view = (focus?: string) => <ClientContext.Provider value={client}>
    <TrayPoints project={project} onOpen={open} />
    <DecisionPoints project={project} canMutate focus={focus} target={null} onRefresh={undefined} />
  </ClientContext.Provider>;
  const {rerender} = render(view());
  await user.click(screen.getAllByRole("button", {name: /Hide archives/})[0]!);
  expect(open).toHaveBeenCalledWith("alpha", point.id);
  rerender(view(point.id));
  await user.type(screen.getByRole("textbox"), "Can we label them?");
  await user.click(screen.getByRole("button", {name: "Send"}));
  expect(mail).toHaveBeenCalledWith(expect.objectContaining({
    node: point.node, target_session: point.agent.session, subject: expect.stringContaining(point.id),
    body: "Can we label them?",
  }));
  await user.click(screen.getByRole("button", {name:"Abort"}));
  expect(request).not.toHaveBeenCalled();
  await user.click(screen.getByRole("button", {name:"Request Abort"}));
  expect(request).toHaveBeenCalledWith(expect.objectContaining({action:"abort", owner:point.agent.session, revision:point.id}));
  await waitFor(() => expect(screen.getByRole("status")).toHaveTextContent("waiting for agent confirmation"));
  expect(screen.queryByText("Aborted")).toBeNull();
  Object.assign(point, {applied:true, held:true, outcome:"changed", revision:ulid(31)});
  rerender(view(point.id));
  expect(screen.getByRole("button",{name:"Revert"})).toBeEnabled();
  expect(screen.queryByRole("button",{name:"Abort"})).toBeNull();
});

it("keeps failures through routine updates and clears only a matching retry on that attempt", () => {
  const {project, point} = sample();
  const pulse: ActivityItem = {ts:point.ts,actor:"Codex",actor_kind:"agent",node:point.node,attempt:point.attempt,
    text:"Working",count:1,icon:"radio"};
  const failed: ActivityItem = {...pulse,evidence:[{kind:"check",label:"Unit",passed:false}]};
  const passed: ActivityItem = {...pulse,evidence:[{kind:"check",label:"Unit",passed:true}]};
  const rows = highlights([pulse,{...passed,attempt:ulid(77)},failed], project);
  expect(rows).toHaveLength(2);
  expect(rows[0]!.failed[0]!.label).toEqual("Unit");
  expect(rows[0]!.history).toHaveLength(2);
  expect(highlights([passed,failed],project)[0]!.failed).toHaveLength(0);
});

it("keeps urgent choices separate and groups each delivery with only its own review", () => {
  const {project,point} = sample();
  point.held=true;
  const line: ActivityItem = {ts:point.ts, actor:"Codex", actor_kind:"agent", node:point.node,
    attempt:point.attempt,text:"Delivered",count:1,icon:"radio"};
  const demo = {...line,delivery:ulid(52)};
  const rows = highlights([{...demo,review_verdict:"accept",actor_kind:"human"},demo,line,{...line,point:point.id}],project);
  expect(rows.map((row) => row.history.length)).toEqual([1,2,1]);
  expect(rows[0]!.head.point).toBe(point.id);
});

it("keeps a replaced attempt in history without suggesting it can still be stopped", () => {
  const {project, point} = sample();
  const step = project.features[point.node]!;
  step.attempt = ulid(71);
  const event: ActivityItem = {ts:point.ts, actor:"Codex", actor_kind:"agent", node:point.node,
    attempt:point.attempt, text:"Choice", count:1, icon:"radio", point:point.id};
  expect(highlights([event], project)[0]!.rank).toBe(3);
  render(<ClientContext.Provider value={new FakeClient()}>
    <DecisionPoints project={project} canMutate focus={point.id} target={null} onRefresh={undefined} />
  </ClientContext.Provider>);
  expect(screen.getByText(/No confirmed outcome/)).toBeInTheDocument();
  expect(screen.queryByRole("button", {name:"Pause step"})).toBeNull();
});
