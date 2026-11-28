Issue-Source: trace-sweep-divergence
Issue-Trace: ssm-jit-access-request-invalid-target-error
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ssm-jit-access-request-invalid-target-error
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm|StartAccessRequest|4xx->4xx|$.message
Issue-Commit: b61d91764c5b64113b88eda248364bbad90afe06

# SSM StartAccessRequest answers the account-enablement refusal where AWS refuses the target value's shape

> _Carried over from `20261121T150519Z-ssm-refusal-bodies-diverge-two-omit-message-entirely.md` (its Cause 4 of 4), whose other three causes are fixed and whose report now lives under `issues/things-that-now-work/`. This cause is filed on its own because the one value it needs — the expression a clause of this refusal quotes — is in the RECORDED response and in no other place a fixer working from this checkout can read: every rendering of that step available here truncates the message at `^(?:`, and a clause quoting any other expression would publish a requirement AWS does not state, which is the defect class this report is about. A fixer who can read the recorded body for this step can close it in one change._

## Operation
StartAccessRequest

## Description
AWS: Smithy (ssm): `StartAccessRequest` input `{Reason: String1to256 (required), Targets: Targets @length 0..5 (required), Tags}`; `Target` is `{Key: TargetKey, Values: TargetValues @length 0..50 of TargetValue}`, and `TargetValue` carries no constraint at all in this checkout's model
(`smithy_query(query="shape",shape="Targets,Target,TargetValues,TargetValue",model_path="services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json")`).
Errors include `ValidationException` (client, httpError 400) and `AccessDeniedException`.

Recorded behaviour: a request whose `Targets` entry carries a node value outside the expression AWS constrains a just-in-time target value with is refused HTTP 400 `ValidationException` with a lowercase `message` of AWS's standard validation form —
`1 validation error detected: Value at 'targets.<index>.member.values' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy regular expression pattern: <expression>]`.
The fixed text is that whole frame; the variable parts are the member path (with the collection index the request carried) and the expression. The clause is reached BEFORE the account-level feature gate, so the shape refusal wins whether or not the account is enrolled.

Emulator: HTTP 400 `ValidationException` (status and class right) with `message` = `Just-In-Time Node Access service is not enabled in this account.` — the account-gate sentence
(`services/service-com-amazonaws-ssm-amazonssm/src/state/just_in_time_node_access.rs`, `NOT_ENABLED_MESSAGE`, returned by `src/ops/start_access_request.rs`), for a request AWS never gets as far as the gate with. The whole divergence is `$.message`.

Why it matters: a client validating its target syntax against the service is told the FEATURE is off rather than that its value is malformed, so it fixes the wrong thing; and once the account is enrolled the malformed target is accepted instead of refused.

## What is already in place, and what is missing
The clause's frame, its member path and its grouping are already this crate's: a violation at a list element is stated at the collection member with the element shape's whole set nested inside `Member must satisfy constraint: [ … ]`
(`src/service/refusal.rs`, `src/service/refusal/stated_constraints.rs`, pinned by `tests/all/constraint_set_refusal_wording.rs`). Two things are needed:

1. **The expression.** It is not in this checkout's model, so it is reference data about the live service, belonging in `stated_constraints.rs` beside the other expressions this service publishes that the model omits (`SESSION_TARGET_PATTERN` is the same case, recovered from a recording). It has to be READ from the recorded response for `ssm-jit-access-request-invalid-target-error#task#1`; it begins `^(?:`, and every rendering reachable from this checkout stops there.
2. **A stated element set that also ENFORCES.** `STATED_ELEMENTS` currently only supplies the nested requirement TEXT for a violation the framework's walk already found, and `restating_the_stated_sets` only reaches TOP-LEVEL members (`declared_of` reads the operation's input schema, and a member schema carries nothing of its target shape's members). The elements of `targets.<n>.member.values` are a NESTED collection whose element shape the model constrains not at all, so no violation exists to restate: a row has to become a SOURCE of violations too — for each submitted value whose folded path matches the row (`folded`, `service_common::validation::submitted_renderings` already collects nested paths), emit a violation at that element path, which the existing grouping then states at the collection member. That generalisation is the fix, keyed on no operation's recorded input.

## Evidence
Fixture `ssm-jit-access-request-invalid-target-error`, step `task#1`, StartAccessRequest [mismatch, 400 -> 400]: expected `$.message` = `1 validation error detected: Value at 'targets.1.member.values' failed to satisfy constraint: Member must satisfy constraint: [Member must satisfy regular expression pattern: ^(?:` (truncated there by every rendering available from this checkout); actual `$.message` = `Just-In-Time Node Access service is not enabled in this account.`

The three sibling fixtures of this workflow (`ssm-access-request-service-not-enabled-errors#task#1`, `ssm-jit-access-request-service-not-enabled-error#task#1`, `ssm-jit-access-request-workflow#task#1`) carry WELL-FORMED target values and are served the account-gate sentence, which the emulator already answers correctly — so the fix must refuse only the values outside the expression and leave those three as they are.

## Steps to Reproduce
1. Clone the repo, boot the emulator built from it, and replay the wire corpus (trace set `simparity-wire-aws-v1`).
2. Fixture `ssm-jit-access-request-invalid-target-error`, step `task#1`: call `ssm.StartAccessRequest` with a valid `Reason` and a `Targets` entry whose `Values` hold a node value outside the just-in-time target expression, against an account with no access-request approval policy.
3. Observe the account-gate sentence instead of the `targets.<index>.member.values` validation clause.
