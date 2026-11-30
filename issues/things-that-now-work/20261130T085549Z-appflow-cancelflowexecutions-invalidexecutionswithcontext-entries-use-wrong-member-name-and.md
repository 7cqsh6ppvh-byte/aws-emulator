Issue-Source: trace-sweep-divergence
Issue-Trace: appflow-cancel-flow-executions-refusals
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: appflow-cancel-flow-executions-refusals
Issue-Shape-Id: com.amazonaws.appflow#SandstoneConfigurationServiceLambda
Issue-Key: appflow|CancelFlowExecutions|2xx->2xx|$.invalidExecutionsWithContext[*]
Issue-Key: appflow|CancelFlowExecutions|2xx->2xx|$.invalidExecutionsWithContext[*].errorCode
Issue-Key: appflow|CancelFlowExecutions|2xx->2xx|$.invalidExecutionsWithContext[*].message
Issue-Commit: 6eab13c878ae60707112cb1f8a580b0e9909c0da

# CancelFlowExecutions invalidExecutionsWithContext entries use wrong member name and error code

> _Note: this issue was identified against the code base at commit `6eab13c878ae60707112cb1f8a580b0e9909c0da`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelFlowExecutions

## Description
AppFlow's CancelFlowExecutions returns HTTP 200 and, for every requested execution id it could not cancel, one per-execution context object. The emulator emits that per-execution context object with the WRONG member name, the WRONG error-code token, and a message whose fixed text is not AWS's. Both causes below are the same serializer defect observed on two different request shapes; both must be closed.

AWS (both causes): Smithy model com.amazonaws.appflow#CancelFlowExecutionsResponse models only `invalidExecutions` (list of ExecutionId, @length max 100); the per-execution context list `invalidExecutionsWithContext` returned on the wire is NOT in the on-disk model, so for its shape this is recorded behavior only. The recording shows HTTP 200 with each entry carrying exactly three members: `executionId`, `errorCode` and `message`. The error-code token for an execution id that does not exist is the bare `ResourceNotFound` (not the exception shape name). The message is a template: the fixed text is `No record found for ExecutionId: ` followed by the variable part, which is the executionId value taken verbatim from the request's executionIds list. Note the operation does NOT reject an id as a request-level error here: ExecutionId is modelled @pattern ^\S+$, yet an id containing whitespace is still reported per-execution inside the 200 body rather than as a ValidationException, so the emulator's choice of 200 is correct and only the entry body is wrong.

Cause 1 of 2: bulk unknown execution ids (fixture appflow-cancel-flow-executions-refusals, step task#7). The request asks to cancel 100 execution ids that do not exist for the flow.
  Emulator: HTTP 200 (status matches), but every one of the 100 `invalidExecutionsWithContext` entries is serialized as {"executionId": "<id>", "errorCode": "ResourceNotFoundException", "errorMessage": "No Flow Execution with execution id found: <id>"}. Three divergences per entry: the member is named `errorMessage` where AWS names it `message`, so AWS's `message` member is absent entirely; `errorCode` carries the exception shape name `ResourceNotFoundException` instead of AWS's bare token `ResourceNotFound`; and the message's fixed text is `No Flow Execution with execution id found: ` instead of AWS's `No record found for ExecutionId: ` (the trailing id is the correct variable part in both, taken from the request).
  Why: a client reading the documented/observed `message` member gets nothing — the reason a cancel was refused is silently unavailable, so operator tooling logs an empty failure reason for all 100 ids. A client branching on `errorCode == "ResourceNotFound"` (the token AWS emits) never matches, so a caller that distinguishes "id never existed" from "run already finished" takes the wrong branch and, typically, retries or escalates forever.
  Fix: the CancelFlowExecutions response serializer for the invalidExecutionsWithContext list — rename the member to `message`, emit the bare `ResourceNotFound` token, and use AWS's message template.

Cause 2 of 2: single malformed execution id (fixture appflow-cancel-flow-executions-refusals, step task#11). The request asks to cancel one execution id containing spaces, which matches no run.
  Emulator: HTTP 200 (status matches), and invalidExecutionsWithContext[0] again omits `message` (the asserted member comes back absent/None) and sets `errorCode` to `ResourceNotFoundException` instead of `ResourceNotFound`. AWS returns the same entry shape as cause 1, with the whitespace-bearing id echoed verbatim into the message template's variable part. This confirms the defect is in the entry serializer and not in the bulk path: it reproduces with a single id and with an id that violates ExecutionId's @pattern.
  Why: identical to cause 1 — the refusal reason is unreadable and the error-code branch never matches — and it additionally hides that an unsatisfiable id was echoed back rather than validated.
  Fix: same component as cause 1 — one shared entry-construction site in the CancelFlowExecutions handler/serializer should make both causes pass.

Traces: appflow-cancel-flow-executions-refusals#task#7 (100 entries, all three divergences visible), appflow-cancel-flow-executions-refusals#task#11 (single entry, message missing + errorCode mismatch).

Not covered by an existing issue: the open appflow issues 20261126T055149Z-appflow-connector-profile-not-found-message-text-wrong.md and 20261126T055149Z-appflow-createconnectorprofile-skips-connector-property-validation-and-persists.md own the ConnectorProfile divergences in this same replay, not CancelFlowExecutions.

## Evidence
Fixture appflow-cancel-flow-executions-refusals, step task#7 — expected status 200, actual status 200; body mismatch on $.invalidExecutionsWithContext[0..99]:
  expected: {"executionId": "<id>", "message": "No record found for ExecutionId: <id>", "errorCode": "ResourceNotFound"}
  actual:   {"executionId": "<id>", "errorCode": "ResourceNotFoundException", "errorMessage": "No Flow Execution with execution id found: <id>"}
(`<id>` is the request-supplied execution id, echoed correctly; it is the template's variable part, not a requirement in itself.)

Fixture appflow-cancel-flow-executions-refusals, step task#11 — expected status 200, actual status 200:
  $.invalidExecutionsWithContext[0].message: missing (expected the fixed text "No record found for ExecutionId: " + the request's execution id, got None)
  $.invalidExecutionsWithContext[0].errorCode: value_mismatch (expected "ResourceNotFound", got "ResourceNotFoundException")

Requirement summary: status 200; per-entry members `executionId`, `errorCode`, `message`; errorCode fixed token "ResourceNotFound"; message fixed text "No record found for ExecutionId: " with the executionId from the request as its only variable part.

Smithy citations: CancelFlowExecutions http POST /cancel-flow-executions code 200; CancelFlowExecutionsResponse.invalidExecutions -> ExecutionIds (@length max 100); ExecutionIds member ExecutionId @length max 256 @pattern ^\S+$; modeled errors AccessDeniedException(403), InternalServerException(500), ResourceNotFoundException(404), ThrottlingException(429), ValidationException(400); ResourceNotFoundException.message -> ErrorMessage. The `invalidExecutionsWithContext` list and its member names are recorded behavior only.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay fixture appflow-cancel-flow-executions-refusals.
3. Step task#7: POST /cancel-flow-executions with the fixture's flowName and 100 execution ids that do not exist for that flow. Observe HTTP 200 and inspect $.invalidExecutionsWithContext — every entry has `errorMessage` instead of `message`, `errorCode` = "ResourceNotFoundException" instead of "ResourceNotFound", and the message text "No Flow Execution with execution id found: <id>" instead of "No record found for ExecutionId: <id>".
4. Step task#11: POST /cancel-flow-executions with a single execution id containing spaces. Observe HTTP 200 with $.invalidExecutionsWithContext[0].message absent and .errorCode = "ResourceNotFoundException".
5. Both steps pass once the per-entry serializer emits `message` with AWS's template text and the bare "ResourceNotFound" token.
