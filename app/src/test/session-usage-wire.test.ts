import { describe, expect, it } from "vitest";
import type { SessionTokenUsage } from "../api/types";
import { flattenSessionUsage } from "../state/agentsAnalytics";

const wire = JSON.parse(`[
  {"session":"01M9100000000000000000001R","harnesses":["claude_code"],"requests":239,
   "input":100,"cache_write":20,"cache_read":9000,"output":50,
   "price":{"mix":{"input":0.4,"cache_write":0.1,"cache_read":1.8,"output":1.0,"total":3.3},
            "models_by_alias":0,"models_no_price":0,"tokens_no_price":0},
   "models":[
     {"harness":"claude_code","model":"claude-opus-5-5","requests":200,"input":80,"cache_write":20,"cache_read":8000,"output":40,
      "price":{"input":0.32,"cache_write":0.1,"cache_read":1.6,"output":0.8,"total":2.82},"priced_as":"claude-opus-5-5"},
     {"harness":"claude_code","model":"claude-fable-5-2","requests":39,"input":20,"cache_write":0,"cache_read":1000,"output":10,"reasoning":4,
      "price":{"input":0.08,"cache_write":0,"cache_read":0.2,"output":0.2,"total":0.48},"priced_as":"claude-fable-5-2","price_approx":true}]},
  {"session":null,"harnesses":["pi"],"requests":69,"input":5,"cache_write":0,"cache_read":10,"output":2,
   "models":[{"harness":"pi","model":"glm-5.4","requests":69,"input":5,"cache_write":0,"cache_read":10,"output":2}]},
  {"session":null,"folded_sessions":12,"harnesses":["agy"],"requests":7,"input":1,"cache_write":0,"cache_read":3,"output":1,
   "models":[{"harness":"agy","model":"gemini-4-neon","requests":7,"input":1,"cache_write":0,"cache_read":3,"output":1}]}
]`) as SessionTokenUsage[];

describe("token_sessions wire shape", () => {
  it("flattens each session's models into (session, harness, model) rows", () => {
    const rows = flattenSessionUsage(wire);
    expect(rows).toHaveLength(4);
    const opus = rows.find((r) => r.model === "claude-opus-5-5")!;
    expect(opus).toMatchObject({ session: "01M9100000000000000000001R", harness: "claude_code", requests: 200, cache_read: 8000 });
    expect(opus.price?.total).toBeCloseTo(2.82);
    const fable = rows.find((r) => r.model === "claude-fable-5-2")!;
    expect(fable).toMatchObject({ reasoning: 4, price_approx: true });
  });

  it("keeps the session's totals and leaves no-session and fold rows without a session", () => {
    const rows = flattenSessionUsage(wire);
    const of = (id?: string) => rows.filter((r) => r.session === id);
    expect(of("01M9100000000000000000001R").reduce((n, r) => n + r.requests, 0)).toBe(239);
    expect(of(undefined).map((r) => r.model).sort()).toEqual(["gemini-4-neon", "glm-5.4"]);
    expect(rows.find((r) => r.model === "glm-5.4")?.price).toBeUndefined();
  });
});
