Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 5c85a5d0d5addca26527ae2059e171ed4d5e17c0

# A workspaceId outside its @pattern is answered with a ValidationException body that omits the shape's @required reason (and fieldList)

_Filed: 2026-12-04T02:27:09Z_
_Operation: DescribeWorkspace | Class: error-response_

> _Note: this issue was identified against the code base at commit `5c85a5d0d5addca26527ae2059e171ed4d5e17c0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every refusal of a value the request carried OUTSIDE its body is worded by this crate's own front-door wording, `body_door::pattern_refusal`, which states the modelled code `ValidationException` and nothing but a `message`. The `Refused` value that wording returns carries only `code` and `message`, so the answer that reaches the wire is `{"__type":"ValidationException","message":"The workspaceId should satisfy the pattern ^g-[0-9a-f]{10}$."}` — a `ValidationException` with no `reason` member, although `ValidationException$reason` is `@required` in this service's model.

So `GET /workspaces/<malformed-id>` (DescribeWorkspace, whose model DOES declare `ValidationException`) answers a modelled error shape that is missing a member the model marks required, while every refusal the same service raises from inside a handler carries `reason: FIELD_VALIDATION_FAILED` plus a `fieldList` naming the member at fault. A client that branches on `reason` — which this crate says in two places is exactly what a client does — reads nothing from the URI-refusal half of the service and `FIELD_VALIDATION_FAILED` from the handler half, for refusals of the same kind (a request member whose value the service could not honour).

The inconsistency is stated by the crate itself: `ListWorkspaces` widens `ValidationException` onto its error enum precisely so that its refusal is "answered from the model rather than from the synthetic shape outside it", on the ground that the modelled shape "carries the `reason` the model marks `@required` and the `fieldList` naming the member at fault, both of which a client reads and neither of which the synthetic shape has" — and then the URI half answers a shape named `ValidationException` with neither of them.

## Evidence

Model — `ValidationException` (`smithy_query(query="shape",shape="ValidationException")`): `reason` is required:
```
"ValidationException": {... "members": {"message": {"target": "String", "required": true, ...}, "reason": {"target": "ValidationExceptionReason", "required": true, "doc": "<p>The reason that the operation failed.</p>"}, "fieldList": {...}}}
```

Side 1 — the crate's URI refusal states the modelled code with a message alone, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/service/body_door.rs:76-81:
```
fn pattern_refusal(member: &str, pattern: &str) -> Refused {
    Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: format!("The {member} should satisfy the pattern {pattern}."),
    }
}
```
reached for every operation through `serve` (body_door.rs:101-110, `.wording_uri(uri_refusal)`) and `uri_refusal` (body_door.rs:91-96). The value it returns can carry nothing else — vendor/smithy-server-runtime/src/pre_dispatch.rs:183-188:
```
pub struct Refused {
    /// Error code / `__type` shape name.
    pub code: String,
    /// Human-readable message, unescaped — each protocol escapes it itself.
    pub message: String,
}
```

Side 2 — the crate states that those two members are the whole point of answering from the modelled shape, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/list_workspaces.rs:89-94:
```
// `ValidationException` — a shape this SERVICE models (`@error client`, `@httpError` 400)
// that this operation's own `errors` list does not repeat — is widened in through
// `extra_errors`, so the refusal of a `nextToken` below is answered from the model rather
// than from the synthetic shape outside it: the modelled one carries the `reason` the
// model marks `@required` and the `fieldList` naming the member at fault, both of which a
// client reads and neither of which the synthetic shape has.
```
and the crate's own test suite makes it the rule, tests/all/workspace_refusal_messages/validation_exception_reason.rs:9-16:
```
//! THE RULE UNDER TEST: a request this service refuses because of the VALUES of the
//! request's own members is answered with `ValidationException` whose `@required` `reason`
//! is `FIELD_VALIDATION_FAILED` and whose `fieldList` names the members of the rule it was
//! refused on
```
asserted at validation_exception_reason.rs:111-120:
```
    let reason = answer.body["reason"].as_str().unwrap_or_default();
    assert!(
        VALIDATION_EXCEPTION_REASONS.contains(&reason),
        "case {case:?}: reason must be a modelled ValidationExceptionReason, got {reason:?}"
    );
    assert_eq!(
        reason, FIELD_VALIDATION_FAILED,
```

Test coverage: the existing test for this very refusal asserts only the status, the code, the message and that the value is not echoed — tests/all/workspace_refusal_messages.rs:313-336 — and never reads `reason`, so nothing in the crate pins its absence:
```
            assert_eq!(answer.status, 400, ...);
            assert_eq!(answer.error_code(), "ValidationException", ...);
            assert_eq!(answer.message(), expected, ...);
```
All handler-side refusals go through payloads that set `reason` (for example state.rs:1670-1681 `not_a_pagination_token`, state.rs:1269-1278 `configuration_not_json`), so the gap is confined to the URI half.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. Send `GET /workspaces/G-0123456789` (upper-case `G`, so the label is outside `WorkspaceId`'s `^g-[0-9a-f]{10}$`), signed for the `grafana` service.
3. Observe HTTP 400 with body `{"__type":"ValidationException","message":"The workspaceId should satisfy the pattern ^g-[0-9a-f]{10}$."}` — no `reason` member, although `smithy_query(query="shape",shape="ValidationException")` marks `reason` `@required`.
4. Contrast a handler-side refusal of a member value on the same resource: create a workspace, wait out `state::LIFECYCLE_TRANSITION`, then `PUT /workspaces/{id}` with `{"vpcConfiguration":{...},"removeVpcConfiguration":true}` — observe the same code and status WITH `reason: "FIELD_VALIDATION_FAILED"` and a `fieldList`, the shape the crate's own rule (tests/all/workspace_refusal_messages/validation_exception_reason.rs:9-16) states for every refusal of a request member's value.
5. Trace the first answer to src/service/body_door.rs:76-81, whose `Refused` (vendor/smithy-server-runtime/src/pre_dispatch.rs:183-188) carries only `code` and `message`.
