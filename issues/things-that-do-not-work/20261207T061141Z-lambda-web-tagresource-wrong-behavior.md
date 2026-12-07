Issue-Severity: LOW
Issue-Gap-Class: wrong-behavior
Issue-Commit: 995c1eca1f2d052925d7d7ce52a4a15085b12588

# Audit lines interpolate the request's raw resource identifier, skipping the escaping sibling handlers apply to URI-label values

_Filed: 2026-12-07T06:11:41Z_
_Operation: TagResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `995c1eca1f2d052925d7d7ce52a4a15085b12588`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`TagResource` writes its audit record with `resource = %input.resource` — the value taken straight out of the request's `{resource}` URI label, rendered with `Display`, i.e. raw. The crate states elsewhere that a value which came straight from a request's URI label must be quoted and escaped in an audit line precisely because the record is one line of the trail, and the sibling delete handlers do exactly that with the `?` (Debug) sigil. `UntagResource`, `PutResourcePolicy` and `DeleteResourcePolicy` carry the same defect on the same kind of value.

The `resource` / `resourceArn` pattern (`^arn:[^:]+:lambda:[^:]+:\d{12}:web-function/[^/]+$`) constrains the segment to "not a slash", which admits a control character, so a caller-chosen identifier can carry a newline into the audit line and forge a second record — the exact risk the crate names in `code_package.rs` ("so a bucket or key carrying a newline cannot forge a log line"). One check, applied by four of this crate's handlers and skipped by the other four, on identical input.

## Evidence

The rule, stated and applied by sibling handlers — `services/service-com-amazonaws-lambdaweb-lambdaweb/src/ops/delete_web_function.rs:219-222`:
```
                // Quoted and escaped, not interpolated raw: the value came
                // straight from the request's URI label, and the record is one
                // line of the trail.
                function_name = ?input.function_name,
```
`src/ops/delete_web_function_endpoint.rs:262-268`: "The endpoint is quoted and escaped, not interpolated raw: the value came straight from the request's URI label." / `endpoint_name = ?input.endpoint_name,`
`src/ops/delete_web_function_revision.rs:265-271`: same sentence, `revision_id = ?input.revision_id,`
`src/state/code_package.rs:258-260`: "The caller's own values are rendered in their escaped `Debug` form, so a bucket or key carrying a newline cannot forge a log line."

The handlers that skip it, on a value from the same place:
`src/ops/tag_resource.rs:255`: `            resource = %input.resource,`
`src/ops/untag_resource.rs:222`: `            resource = %input.resource,`
`src/ops/put_resource_policy.rs:250`: `            resource_arn = %input.resource_arn,`
`src/ops/delete_resource_policy.rs:240`: `            resource_arn = %input.resource_arn,`

The member that reaches them is the URI label itself (`OPERATIONS.md:70`: "`resource` (string, len 1..256, pattern ^arn:[^:]+:lambda:[^:]+:\\d{12}:web-function/[^/]+$, @httpLabel, required)"), and the pattern's final class is `[^/]+`, which is not restricted to printable characters. No test inspects log output, so nothing pins the raw form.

## Steps to Reproduce

1. PUT /2025-03-07/web-functions with {"functionName":"logs"} -> 202.
2. POST /2025-03-07/tags/arn%3Aaws%3Alambda%3Aus-east-1%3A000000000000%3Aweb-function%2Flogs%0Aoutcome%3D%22tagged%22 with {"tags":{"k":"v"}} — the label decodes to a `resource` containing a newline, which the member's pattern admits.
3. Inspect the emulator's tracing output: `tag_resource.rs:255` writes the value unescaped, so the single audit record is split across lines, whereas the equivalent call to DELETE /2025-03-07/web-functions/<same encoded value> renders it escaped (`delete_web_function.rs:222`).
