# Shared resources: the agent protocol

Agents can declare project capacity with `agendar resource --xml` on stdin or
`agendar resource --json FILE`. Run `agendar resource` in the session to read
assigned meters.

In **Resources → Add**, select the first project and give the resource a stable, non-secret ID. For another project choose the existing pool entry. A link starts in observe mode with no grant, plan or consumption. Set authorization separately for each project and assign the reporting session. For a resetting meter record its current reading and next reset before granting a limit.

Each account, unit and window shares one measured balance per reset boundary. The pool shows the latest fresh measurement once. A missing measurement is unknown. Different IDs stay separate even if the names match. Agents only see assigned meters, so an empty list does not establish that a resource is new. Agendar does not discover accounts or poll providers.

Use `resource` (MCP tool of the same name) to list your assigned meters. No setup is needed for ordinary steps. Use one stable, non-secret alias per account, unit and window across hosts and projects. Never supply a credential, command, URL or path. Report a CLI, subscription, GPU, API or custom capacity without contacting a provider.

```sh
<prefix> --request-id gpu-1 resource --xml <<'XML'
<resource meter="lab-cu" kind="declare" reason="training" label="Colab" unit="CU" window="lifetime" access="CLI" capability="training"/>
XML
```

Equivalent JSON for `resource --json -` or the MCP `change` object:

```json
{"meter":"lab-cu","reason":"training","action":{"kind":"declare","label":"Colab","unit":"CU","window":"lifetime","access":"CLI","capability":"training"}}
```

Every later change includes `base` equal to the latest revision from board, inbox or resource. Use a distinct request id per operation. Amounts are integer thousandths of a native unit. `agendar schema resource` prints every action and text limit. For a subscription use unit `%`, separate `five_hours` and `week` meters, and report 77.5% as 77500. Action examples:

- `{"kind":"observe","remaining":77500,"at":"2026-12-20T10:00:00.000Z","reset":"2026-12-24T00:00:00.000Z","source":"provider","confidence":"measured"}` (omit reset for lifetime, and for an unused percentage window at 100000 that has not started; use estimated or partial if needed).
- `{"kind":"declare",...}` with `base` edits any field. A new unit or window clears the reading, grant and plan.
- `{"kind":"remove"}` takes a wrongly registered meter out of this project and keeps its history. Other projects keep theirs. Declaring it again on the returned revision restores it. An agent edits and removes only a meter assigned to its session, until the owner has set a grant or plan on it. The owner does both in **Resources**.
- `{"kind":"allocate","planned":35000}` or `{"kind":"release"}` within an adaptive or delegated grant.
- `{"kind":"consume","total":2500,"at":"2026-12-20T10:10:00.000Z","source":"invoice"}` records cumulative attributable actual use for this project and period. Never charge equivalent API prices, estimates or shared deltas.
- When the owner adjusts a plan, read inbox and report `{"kind":"receipt","status":"received"}`, then applied or unable with the real reason. Saved alone does not imply provider enforcement.

In observe mode only report. In propose mode ask before changing plans. For extra spend, authority or transfers, freeze affected work and use the existing ask → answer → ack loop. Offer explicit alternatives (e.g. keep 25 CU for this step over 2 hours or request 41 CU over 1 hour). Wait for a matching owner grant as well. A reply alone cannot raise a limit. Refresh after a conflict.

To attribute part of an actual total to one work attempt, include
`"scope":{"attempt":"<start event ID>","amount":1200}` in the consume action.
The amount is cumulative for that attempt in this meter period. Omit it if
attribution is uncertain. A missing start leaves elapsed time unknown.
