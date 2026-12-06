Issue-Source: trace-sweep-divergence
Issue-Trace: cloudformation-changeset-lifecycle
Issue-Step: task#8
Issue-Severity: LOW
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudformation-changeset-lifecycle
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation|GetHookResult|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: c20ea590b5d8cafac06d56e7f4aa636cefcfb9cf

# GetHookResult's validation-error message strips the ^ and $ anchors from the modeled hookResultId pattern

> _Note: this issue was identified against the code base at commit `c20ea590b5d8cafac06d56e7f4aa636cefcfb9cf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetHookResult

## Description
One net-new root cause in the CloudFormation emulator, grounded in a wire divergence the replay report marked neither stub-blocked nor owned by an open issue.

Cause 1 of 1: the constraint-violation message GetHookResult produces for a malformed HookResultId renders the modeled regular expression without its anchors, so the 'Member must satisfy regular expression pattern:' clause quotes a different pattern than the one the service models.

AWS: Smithy: GetHookResult input member HookResultId targets HookInvocationId with @length min 36 / max 36 and @pattern "^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$" (the operation models exactly one error, HookResultNotFoundException, so an input that violates the member constraint is refused by the service-common ValidationError path, HTTP 400). The recorded response is HTTP 400 with Error.Type 'Sender', Error.Code 'ValidationError' and the standard AWS constraint-violation sentence: '<n> validation error detected: Value '<value>' at '<memberName>' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>'. The fixed text of that template is '<n> validation error detected: Value ', "' at '", "' failed to satisfy constraint: Member must satisfy regular expression pattern: "; the variable parts are the violation count, the rejected value taken from the request, the member's wire name (hookResultId) and the pattern, which AWS reproduces EXACTLY as modeled — anchors included.

Emulator: the status (400), Error.Type, Error.Code and the whole fixed text are correct, but the pattern it interpolates has been stripped of the leading '^' and the trailing '$': it emits '... Member must satisfy regular expression pattern: [a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}' where AWS emits '... Member must satisfy regular expression pattern: ^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$'. This is a message-construction defect, not a per-run value difference: no part of the diverging substring comes from the request, the clock or a request id.

Why: the quoted pattern is the only machine-readable part of a ValidationError that tells a client WHICH rule it broke, and callers (SDK test suites, CLI golden outputs, and clients that compile the returned pattern to pre-validate or to build a user-facing hint) depend on it being the service's pattern verbatim. An unanchored copy of the pattern is also semantically weaker — it matches any string merely CONTAINING a UUID — so a client that re-uses the returned expression accepts input the service rejects, and every exact-message comparison against AWS fails even though the request was correctly refused.

Fix: GetHookResult's input validation — the constraint-violation message builder that formats the modeled @pattern into the 'Member must satisfy regular expression pattern:' clause must interpolate the pattern as modeled rather than trimming regex anchors. The same builder is shared by every pattern-constrained member, so the trim is likely in the shared validation/message-formatting helper rather than in the operation handler; the prior (now fixed) issue 20261025T074044Z-cloudformation-2-net-new-causes-the-200-parameter.md touched this operation's not-found taxonomy at services/service-com-amazonaws-cloudformation-cloudformation/src/ops/get_hook_result.rs and does NOT cover this message defect.

Traces: cloudformation-changeset-lifecycle#task#8.

## Evidence
Replayed wire corpus simparity-wire-aws-v1 against the emulator (emulator_up=true, 3313 steps, 1166 passed).

Cause 1 — fixture cloudformation-changeset-lifecycle, step task#8, operation GetHookResult, verdict mismatch, expected status 400 / actual status 400:
  $.ErrorResponse.Error.Message: value_mismatch
  Expected: "1 validation error detected: Value 'SIM2REAL-0000-0000-0000-000000000000' at 'hookResultId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$"
  Actual:   "1 validation error detected: Value 'SIM2REAL-0000-0000-0000-000000000000' at 'hookResultId' failed to satisfy constraint: Member must satisfy regular expression pattern: [a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}"
  The only difference is the missing leading '^' and trailing '$'. HTTP status, Error.Type and Error.Code all matched, and no other member of the response diverged.

Smithy model consulted: services/service-com-amazonaws-cloudformation-cloudformation/smithy-model/com-amazonaws-cloudformation-cloudformation.json — GetHookResult.HookResultId -> HookInvocationId, length {min 36, max 36}, pattern "^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$".

## Steps to Reproduce
1. git clone the repo, build and boot the emulator, then replay the wire corpus simparity-wire-aws-v1 and re-run fixture cloudformation-changeset-lifecycle, step task#8.
2. Manual repro: call GetHookResult with a HookResultId that is 36 characters long but does not match the modeled pattern (e.g. 'SIM2REAL-0000-0000-0000-000000000000', which has uppercase characters).
3. The call is correctly refused with HTTP 400, Error.Type 'Sender', Error.Code 'ValidationError'. Read Error.Message and compare the pattern it quotes with the member's modeled @pattern: the emulator's copy is missing the leading '^' and trailing '$'.
4. Repeat with any other pattern-constrained member (e.g. GetHookResult's TypeVersionId-style '^[A-Za-z0-9-]+$' members) to confirm whether the anchor stripping is in the shared constraint-message builder rather than specific to hookResultId.
