Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-add-layer-version-permission-action-length-bound
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-add-layer-version-permission-action-length-bound lambda-delete-function-url-config-qualifier-length-bounds lambda-list-aliases-function-version-length-bounds lam-invoke-event-payload-too-large
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|AddLayerVersionPermission|4xx->4xx|$.message
Issue-Key: lambda|DeleteFunctionUrlConfig|4xx->4xx|$.message
Issue-Key: lambda|ListAliases|4xx->4xx|$.message
Issue-Key: lambda|Invoke|4xx->4xx|$.Message
Issue-Commit: 17c151c2253ccb487dc73341435f0cc41f65da3f

# lambda refusal messages diverge from AWS: per-member validation clause order and the Event payload-limit text (4 causes)

> _Note: this issue was identified against the code base at commit `17c151c2253ccb487dc73341435f0cc41f65da3f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddLayerVersionPermission

## Description
4 net-new causes in the lambda service, all of them the TEXT of a refusal the emulator otherwise gets right (status and error identity match in every one). Causes 1-3 are the same defect in the shared request-validation message builder; cause 4 is the Invoke payload-size refusal. All four must be closed.

READ THIS BEFORE EDITING THE CLAUSE ORDER (causes 1-3). Two open issues describe clause ordering in the same builder from the OPPOSITE direction: 20261202T014717Z-lambda-two-violation-validationexception-renders-the-pattern-clause.md (wire, 4 causes: Invoke.durableExecutionName, CreateFunction.loggingConfig.logGroup, AddPermission.statementId, GetLayerVersionByArn.arn) and 20261201T231516Z-lambda-2-causes-a-two-violation-validationexception-lists.md (behavioral: AddPermission.SourceAccount, DeleteResourcePolicy.RevisionId, PutResourcePolicy.Policy). Neither carries the replay key of any step below, so none of these four is exercised by them. In this replay the four wire steps named by that first issue now PASS with the length clause first, while the three members below diverge because AWS puts the PATTERN clause first for them. So the order is NOT a single global rule to flip: a global flip in either direction trades one set of members for the other. The requirement is a per-member rendering order that reproduces AWS's order for each member.

Cause 1 of 4: AddLayerVersionPermission, member 'action' (fixture lambda-add-layer-version-permission-action-length-bound, step task#2).
  AWS:      A value that violates both of 'action''s constraints is refused HTTP 400 ValidationException whose message carries BOTH clauses joined by '; ', the PATTERN clause FIRST and the max-length clause second. Template: "<n> validation errors detected: Value '<rejected value>' at '<memberName>' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>; Value '<rejected value>' at '<memberName>' failed to satisfy constraint: Member must have length less than or equal to <max>". Fixed text: "validation errors detected: ", "Value '", "' at '", "' failed to satisfy constraint: Member must satisfy regular expression pattern: ", "' failed to satisfy constraint: Member must have length less than or equal to ". Variable slots, filled from the request and the model: the rejected value, the lowerCamel member name, the pattern (rendered with its anchors stripped) and the bound. Smithy: AddLayerVersionPermission.Action -> com.amazonaws.lambda#LayerPermissionAllowedAction @length(min 0, max 22) @pattern ^lambda:GetLayerVersion$; modeled error InvalidParameterValueException (400). The per-member clause ORDER itself is recorded behavior only — the model does not state it.
  Emulator: same status 400, same error identity, same count "2 validation errors detected" and the same two clause texts, but rendered in the opposite order: the max-length clause first and the pattern clause second.
  Why:      The refusal message is part of the contract. A client, SDK integration test or operator diffing the refusal against AWS sees a different message for the same input, and any consumer that reads the clauses positionally (first violation reported to the user) reports the wrong violation.
  Fix:      The lambda service's shared request-validation message builder — the order in which one member's accumulated constraint violations are rendered into the "N validation errors detected" sentence, which must be per-member rather than a fixed global order.
  Traces:   lambda-add-layer-version-permission-action-length-bound#task#2.

Cause 2 of 4: DeleteFunctionUrlConfig, member 'qualifier' (fixture lambda-delete-function-url-config-qualifier-length-bounds, step task#7).
  AWS:      An empty Qualifier query parameter violates both the @pattern and the @length(min 1) bound, and is refused HTTP 400 ValidationException with the PATTERN clause first and the min-length clause second: "<n> validation errors detected: Value '<rejected value>' at 'qualifier' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>; Value '<rejected value>' at 'qualifier' failed to satisfy constraint: Member must have length greater than or equal to <min>". Same fixed text as cause 1 with the min-length clause wording; the pattern is rendered with its outer anchors stripped. Smithy: DeleteFunctionUrlConfig.Qualifier (httpQuery 'Qualifier') -> com.amazonaws.lambda#FunctionUrlQualifier @length(min 1, max 128) @pattern ^((?!^\d+$)^[0-9a-zA-Z-_]+$)$. Clause order: recorded behavior only.
  Emulator: min-length clause first, pattern clause second; status, error identity, count and clause wording otherwise correct.
  Why:      As cause 1. Also shows the inversion reaches members bound to the HTTP query string, not only JSON body members.
  Fix:      Same shared validation message builder in the lambda service.
  Traces:   lambda-delete-function-url-config-qualifier-length-bounds#task#7.

Cause 3 of 4: ListAliases, member 'functionVersion' (fixture lambda-list-aliases-function-version-length-bounds, step task#9).
  AWS:      An empty FunctionVersion query parameter is refused HTTP 400 ValidationException with the PATTERN clause first and the min-length clause second, same two-clause template as cause 2. Smithy: ListAliases.FunctionVersion (httpQuery 'FunctionVersion') -> com.amazonaws.lambda#VersionWithLatestPublished @length(min 1, max 1024) @pattern ^(\$LATEST(\.PUBLISHED)?|[0-9]+)$ (anchors stripped in the rendered message); modeled error InvalidParameterValueException (400). Clause order: recorded behavior only.
  Emulator: min-length clause first, pattern clause second.
  Why:      As cause 1.
  Fix:      Same shared validation message builder in the lambda service.
  Traces:   lambda-list-aliases-function-version-length-bounds#task#9.

Cause 4 of 4: Invoke, oversized payload on an Event invocation (fixture lam-invoke-event-payload-too-large, step task#7).
  AWS:      An Invoke whose payload exceeds the asynchronous-invocation payload cap is refused HTTP 413 with a message that names the ACTUAL payload size, the INVOCATION TYPE that imposed the cap, and the cap: "<payload size in bytes> byte payload is too large for the <InvocationType> invocation type (limit <limit> bytes)". Fixed text: " byte payload is too large for the ", " invocation type (limit ", " bytes)". Variable slots: the request's actual payload size, the request's InvocationType (here the Event type), and the limit that type carries. Smithy: Invoke.Payload is the @httpPayload blob; modeled error RequestTooLargeException httpError 413 (the refusal body uses the capital-M 'Message' member). The exact sentence is recorded behavior only — the model states the 413 error but not its text.
  Emulator: answers 413 with the generic request-size sentence 'Request must be smaller than 1048576 bytes for the InvokeFunction operation' — it names the operation and the cap but neither the actual payload size nor the invocation type that imposed the cap, and it is a different template from AWS's.
  Why:      A client that surfaces or matches on the refusal text cannot tell which invocation type's cap was hit nor how far over the request was, and a test asserting AWS's sentence fails. The asynchronous cap is specific to the Event invocation type, so collapsing it into a generic per-operation request-size message loses the reason for the refusal.
  Fix:      The Invoke handler's payload-size check / its RequestTooLargeException message construction in the lambda service — it must emit the invocation-type-specific template rather than the shared request-size message.
  Traces:   lam-invoke-event-payload-too-large#task#7.

In all four causes the requirement is the TEMPLATE — its fixed text and which parts are slots filled from the request, the model and the service's limits — not the particular values a single recording happens to carry.

## Evidence
Cause 1 — AddLayerVersionPermission, Action='lambda:GetLayerVersions' (23 chars, fails both @pattern ^lambda:GetLayerVersion$ and @length max 22); fixture lambda-add-layer-version-permission-action-length-bound, step task#2. Both sides HTTP 400.
  expected $.message: "2 validation errors detected: Value 'lambda:GetLayerVersions' at 'action' failed to satisfy constraint: Member must satisfy regular expression pattern: lambda:GetLayerVersion; Value 'lambda:GetLayerVersions' at 'action' failed to satisfy constraint: Member must have length less than or equal to 22"
  actual   $.message: "2 validation errors detected: Value 'lambda:GetLayerVersions' at 'action' failed to satisfy constraint: Member must have length less than or equal to 22; Value 'lambda:GetLayerVersions' at 'action' failed to satisfy constraint: Member must satisfy regular expression pattern: lambda:GetLayerVersion"
  Fixed text vs slots: everything outside the quoted value, the member name 'action', the pattern 'lambda:GetLayerVersion' and the bound 22 is fixed; the value and the member name come from the request, the pattern and bound from the model.

Cause 2 — DeleteFunctionUrlConfig, Qualifier='' ; fixture lambda-delete-function-url-config-qualifier-length-bounds, step task#7. Both sides HTTP 400.
  expected $.message: "2 validation errors detected: Value '' at 'qualifier' failed to satisfy constraint: Member must satisfy regular expression pattern: ((?!^\\d+$)^[0-9a-zA-Z-_]+$); Value '' at 'qualifier' failed to satisfy constraint: Member must have length greater than or equal to 1"
  actual   $.message: the same two clauses with the min-length clause first and the pattern clause second.

Cause 3 — ListAliases, FunctionVersion='' ; fixture lambda-list-aliases-function-version-length-bounds, step task#9. Both sides HTTP 400.
  expected $.message: "2 validation errors detected: Value '' at 'functionVersion' failed to satisfy constraint: Member must satisfy regular expression pattern: (\\$LATEST(\\.PUBLISHED)?|[0-9]+); Value '' at 'functionVersion' failed to satisfy constraint: Member must have length greater than or equal to 1"
  actual   $.message: the min-length clause first, the pattern clause second.

Cross-check on causes 1-3: in this same replay the four two-violation steps named by open issue 20261202T014717Z (Invoke.durableExecutionName, CreateFunction.loggingConfig.logGroup, AddPermission.statementId, GetLayerVersionByArn.arn — all empty-string inputs) did NOT diverge, i.e. the emulator's current length-clause-first order matches AWS there. The three members above are the ones where AWS emits the pattern clause first. That is the evidence that the order must be per-member, not globally flipped.

Cause 4 — Invoke with InvocationType Event and a payload one byte over the asynchronous cap; fixture lam-invoke-event-payload-too-large, step task#7. Both sides HTTP 413, same error identity (body member 'Message').
  expected $.Message: "1048577 byte payload is too large for the Event invocation type (limit 1048576 bytes)"
  actual   $.Message: "Request must be smaller than 1048576 bytes for the InvokeFunction operation"
  Fixed text vs slots: "<size> byte payload is too large for the <InvocationType> invocation type (limit <limit> bytes)" — 1048577 is the request's actual payload size, Event is the request's InvocationType, 1048576 is that type's cap; the recorded numbers fill the template and are not themselves the requirement.

## Steps to Reproduce
1. Replay fixture lambda-add-layer-version-permission-action-length-bound and inspect step task#2: AddLayerVersionPermission with Action='lambda:GetLayerVersions' (over the 22-char bound AND off the ^lambda:GetLayerVersion$ pattern). Read $.message of the 400 response — the max-length clause precedes the pattern clause; AWS puts the pattern clause first.
2. Replay fixture lambda-delete-function-url-config-qualifier-length-bounds, step task#7: DeleteFunctionUrlConfig with an empty Qualifier query parameter, and read $.message — min-length clause first instead of the pattern clause.
3. Replay fixture lambda-list-aliases-function-version-length-bounds, step task#9: ListAliases with an empty FunctionVersion query parameter, and read $.message — same inversion.
4. Confirm the order is per-member, not global: re-replay the four steps named by open issue 20261202T014717Z (invoke-durable-execution-name-empty-rejected#task#1, lambda-create-function-log-group-length-bounds#task#3, lambda-lower-length-and-range-bounds-rejected#task#1 and #task#3) and check they still pass with the LENGTH clause first after any edit to the message builder.
5. Replay fixture lam-invoke-event-payload-too-large, step task#7: Invoke with InvocationType=Event and a payload one byte over the asynchronous cap, and read $.Message of the 413 — the generic per-operation request-size sentence is served instead of the invocation-type template naming the actual payload size.
6. Re-replay all four bindings (issue_trace/issue_step plus the three trace_ids) to confirm the fix.
