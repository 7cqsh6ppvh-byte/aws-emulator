Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 4c1e7bc2cf305f6e085e38a00e686bb7a861d42f

# DescribeWorkspaceConfiguration refuses a malformed workspaceId with ValidationException, an error its own model does not declare

_Filed: 2026-12-02T05:38:08Z_
_Operation: DescribeWorkspaceConfiguration | Class: error-response_

> _Note: this issue was identified against the code base at commit `4c1e7bc2cf305f6e085e38a00e686bb7a861d42f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate's front-door module hard-codes `ValidationException` as the code for every refusal of a value carried OUTSIDE the request body, on the stated ground that it is "the one every operation of this model declares". That claim is false: `DescribeWorkspaceConfiguration` declares only `AccessDeniedException`, `InternalServerException`, `ResourceNotFoundException` and `ThrottlingException` — no 400 error at all — and the crate's own generated error enum for that operation proves it, carrying exactly those four variants and no `ValidationException`.

Because `body_door::table` serves every operation (including this one) behind the same door with the same `uri_refusal` wording, `GET /workspaces/{workspaceId}/configuration` with a `workspaceId` outside `^g-[0-9a-f]{10}$` is answered HTTP 400 with `__type: ValidationException` — an error code outside the set this operation models, so an SDK cannot unmarshal it into any typed error of `DescribeWorkspaceConfiguration` and surfaces it as unmodelled. Every other operation of this service really does declare `ValidationException`, so this is the single operation the stated invariant does not hold for, and nothing in the crate records the divergence.

## Evidence

Side 1 — the crate states the invariant and acts on it, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/service/body_door.rs:44-46:
```
/// The modelled error code this service's own refusal of a value carries (HTTP 400) — the
/// one every operation of this model declares, which an SDK unmarshals into a typed error.
const VALIDATION_EXCEPTION: &str = "ValidationException";
```
and body_door.rs:76-81, the wording it is used in:
```
fn pattern_refusal(member: &str, pattern: &str) -> Refused {
    Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: format!("The {member} should satisfy the pattern {pattern}."),
    }
}
```
It is applied to THIS operation, body_door.rs:178-183:
```
    serve(
        &mut table,
        crate::ops::describe_workspace_configuration::DescribeWorkspaceConfiguration::new(
            Arc::clone(engine),
        ),
    );
```
(`serve` wraps every operation with `.wording_uri(uri_refusal)` — body_door.rs:101-110.)

Side 2 — the model declares no `ValidationException` for this operation. `smithy_query(query="operation",operation="DescribeWorkspaceConfiguration")`:
```
"errors": [{"shape": "AccessDeniedException", ... 403}, {"shape": "InternalServerException", ... 500}, {"shape": "ResourceNotFoundException", ... 404}, {"shape": "ThrottlingException", ... 429}]
```
The crate itself agrees — the generated error channel carries no such variant, services/service-com-amazonaws-grafana-awsgrafanacontrolplane/src/ops/describe_workspace_configuration.rs:88-95:
```
#[smithy_macros::operation_error("com.amazonaws.grafana#DescribeWorkspaceConfiguration")]
#[derive(Debug)]
pub enum DescribeWorkspaceConfigurationErrorModeled {
    AccessDeniedException(AccessDeniedException),
    InternalServerException(InternalServerException),
    ResourceNotFoundException(ResourceNotFoundException),
    ThrottlingException(ThrottlingException),
}
```
and the crate's own OPERATIONS.md:90 lists the same four:
```
- **Errors:** `AccessDeniedException (HTTP 403)`, `InternalServerException (HTTP 500)`, `ResourceNotFoundException (HTTP 404)`, `ThrottlingException (HTTP 429)`
```

Test coverage: body_door.rs:378-446 (`a_value_outside_the_body_is_refused_in_the_modelled_wording`) pins the wording and asserts `chosen.code == VALIDATION_EXCEPTION` for a `workspaceId` pattern violation, but it drives `pattern_refusal`/`uri_refusal` directly with synthetic violations and never names an operation, so no test records that this operation declares no such error. tests/all/workspace_refusal_messages.rs exercises the pattern refusal through operations that DO declare `ValidationException`.

## Steps to Reproduce

1. Start the emulator with this service mounted.
2. Send `GET /workspaces/G-0123456789/configuration` (upper-case `G`, so the value is outside `WorkspaceId`'s `^g-[0-9a-f]{10}$`) signed for the `grafana` service.
3. Observe HTTP 400 with body `{"__type":"ValidationException","message":"The workspaceId should satisfy the pattern ^g-[0-9a-f]{10}$."}`, produced by src/service/body_door.rs:76-81.
4. Run `smithy_query(query="operation",operation="DescribeWorkspaceConfiguration")` (or read src/ops/describe_workspace_configuration.rs:88-95) and observe that the operation's error set is AccessDenied/InternalServer/ResourceNotFound/Throttling — `ValidationException` is not among them, contradicting body_door.rs:44-45 ("the one every operation of this model declares").
5. Contrast `GET /workspaces/G-0123456789` (DescribeWorkspace), whose model DOES declare `ValidationException`, so the same refusal is unmarshallable there and not here.
