Issue-Source: trace-sweep-divergence
Issue-Trace: drs-recovery-plan-execution-arn-and-filter-errors
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: drs-recovery-plan-execution-arn-and-filter-errors drs-recovery-plan-execution-lookup-and-list-errors drs-recovery-plan-execution-not-found drs-recovery-plan-execution-not-found-errors drs-recovery-plan-execution-reads-and-errors drs-recovery-plan-execution-start-refusals drs-recovery-plan-without-steps-execution-refusals drs-start-recovery-plan-execution-without-steps-rejected
Issue-Shape-Id: com.amazonaws.drs#ElasticDisasterRecoveryService
Issue-Key: drs|GetRecoveryPlanExecution|4xx->4xx|$.__type
Issue-Key: drs|GetRecoveryPlanExecution|4xx->4xx|$.message
Issue-Key: drs|GetRecoveryPlanExecution|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: drs|GetRecoveryPlanExecution|4xx->4xx|status
Issue-Key: drs|GetRecoveryPlanExecution|4xx->4xx|$.resourceId
Issue-Key: drs|GetRecoveryPlanExecution|4xx->4xx|$.resourceType
Issue-Key: drs|StartRecoveryPlanExecution|4xx->4xx|$.message
Issue-Commit: 06720cc9176dcfab55d7e94e285371c1b715f480

# drs recovery-plan-execution error responses diverge: ARN validation skipped, ResourceNotFoundException fields wrong, no-steps message truncated

> _Note: this issue was identified against the code base at commit `06720cc9176dcfab55d7e94e285371c1b715f480`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetRecoveryPlanExecution

## Description
Three net-new root causes in the drs recovery-plan-execution error path. They share one fault: the emulator authors its own error classification and message text for recovery-plan-execution failures instead of serving the error class, fields and wording DRS serves. All three are drs and must all be closed before this issue is submitted.

Cause 1 of 3 - GetRecoveryPlanExecution does not validate the recoveryPlanExecutionArn's shape before looking the execution up, so a malformed ARN is reported as a missing resource.
AWS: GetRecoveryPlanExecution.recoveryPlanExecutionArn targets StrictDRSARN (@required, @length min 20 max 2048, @pattern ^arn:aws(-[a-z0-9]+)*:drs:[a-z0-9-]+:[0-9]{12}:[a-zA-Z0-9_/.-]+$) and the operation models ValidationException (client, httpError 400) alongside ResourceNotFoundException (client, 404) (Smithy: GetRecoveryPlanExecution input/errors; ValidationException shape com.amazonaws.drs#ValidationException, httpError 400). Beyond the Smithy pattern, the recording shows DRS also rejects an ARN whose resource portion is not a well-formed recovery-plan-execution identifier - an ARN carrying an extra trailing path segment after the execution id - and does so BEFORE any state lookup: HTTP 400 with __type `com.amazon.drs#ValidationException` (recorded wire value; the on-disk model's namespace is com.amazonaws.drs), the x-amzn-errortype header shaped to the same error, and message `Invalid recovery plan execution ARN format: <recoveryPlanExecutionArn>`. Fixed text of that message is `Invalid recovery plan execution ARN format: `; the only variable part is the request's recoveryPlanExecutionArn, echoed verbatim.
Emulator: returns HTTP 404 with __type `ResourceNotFoundException`, x-amzn-errortype `ResourceNotFoundException`, and message `Recovery plan execution '<arn>' not found.` - i.e. it skips ARN-shape validation entirely and falls through to the not-found path.
Why: a client that distinguishes a bad request from a missing resource - retry/refresh on 404, surface a programming error on 400 ValidationException - takes the wrong branch. An SDK caller catching ValidationException to report a malformed input never sees it, and code that treats 404 as "execution has aged out" silently swallows a malformed ARN it constructed.
Fix: input validation for GetRecoveryPlanExecution - validate the recoveryPlanExecutionArn's resource portion in the operation's request validation and raise ValidationException there, before the handler's state lookup.
Traces: drs-recovery-plan-execution-arn-and-filter-errors#task#1.

Cause 2 of 3 - the ResourceNotFoundException body for a missing recovery plan execution carries an interpolated message, an ARN in resourceId and a space-separated resourceType.
AWS: ResourceNotFoundException (Smithy: com.amazonaws.drs#ResourceNotFoundException, httpError 404) has members message, code, resourceId ("The ID of the resource") and resourceType ("The type of the resource"). The recording shows DRS serving, for a recovery plan execution that does not exist, the FIXED message `Recovery plan execution not found.` with no interpolation at all, resourceId set to the execution IDENTIFIER only (the rpe-<id> component of the ARN, not the ARN), and resourceType set to the shape-style token `RecoveryPlanExecution`. Only resourceId is variable; it is the execution id taken from the request's ARN. Status 404 is correct in the emulator.
Emulator: message `Recovery plan execution '<full ARN>' not found.` - it interpolates the whole ARN into a message AWS leaves fixed; resourceId is the full ARN rather than the execution id; resourceType is `Recovery Plan Execution` (human-spaced) rather than `RecoveryPlanExecution`.
Why: resourceId is the field a client uses to key retries, logs or a cache eviction by resource identifier, and resourceType is commonly matched against a fixed token to route error handling; both are unusable as served. Clients that assert on the documented not-found message also fail. This reproduces across 5 fixtures and 8 steps, so every not-found read of a recovery plan execution is affected.
Fix: the ResourceNotFoundException construction in the recovery-plan-execution handlers/state lookup - emit the fixed message and populate resourceId with the execution id and resourceType with `RecoveryPlanExecution`.
Traces: drs-recovery-plan-execution-arn-and-filter-errors#task#3 (representative); also drs-recovery-plan-execution-arn-and-filter-errors#task#6, drs-recovery-plan-execution-lookup-and-list-errors#task#5, drs-recovery-plan-execution-not-found#task#1, drs-recovery-plan-execution-not-found#task#5, drs-recovery-plan-execution-not-found-errors#task#3, drs-recovery-plan-execution-reads-and-errors#task#5, drs-recovery-plan-execution-reads-and-errors#task#8.

Cause 3 of 3 - StartRecoveryPlanExecution's refusal for a plan with no steps drops the remediation sentence from the message.
AWS: StartRecoveryPlanExecution models ValidationException (client, httpError 400) (Smithy: StartRecoveryPlanExecution errors; input recoveryPlanArn StrictDRSARN @required, mode @required). For a recovery plan that has no steps the recording shows HTTP 400 with message `Recovery plan '<recoveryPlanId>' has no steps. Add at least one step to the plan before starting an execution.` Fixed text is `Recovery plan '` ... `' has no steps. Add at least one step to the plan before starting an execution.`; the only variable part is the recovery plan identifier, taken from the request's recoveryPlanArn / the emulator's stored plan.
Emulator: returns the same 400 and error class but a truncated message, `Recovery plan '<recoveryPlanId>' has no steps.` - the second sentence telling the caller how to proceed is missing.
Why: the error message is a requirement, and this one is the only machine- and human-readable signal of the remedy; a client or operator surfacing the service message loses the actionable half, and any assertion on DRS's wording fails. Reproduces across 3 fixtures and 5 steps.
Fix: the StartRecoveryPlanExecution handler's validation branch that rejects a step-less plan - restore AWS's full two-sentence message.
Traces: drs-recovery-plan-execution-start-refusals#task#2 (representative); also drs-recovery-plan-without-steps-execution-refusals#task#3, drs-recovery-plan-without-steps-execution-refusals#task#4, drs-recovery-plan-without-steps-execution-refusals#task#7, drs-start-recovery-plan-execution-without-steps-rejected#task#3.

None of these is covered by an existing open drs issue: 20261130T040523Z (createdAt/updatedAt precision), 20261201T002451Z (CreateRecoveryPlan recoveryPlanArn) and 20261201T081400Z (CreateRecoveryPlanStep accepting unknown source servers) each own a different divergence and carry different replay keys.

## Evidence
Cause 1 - drs-recovery-plan-execution-arn-and-filter-errors#task#1, GetRecoveryPlanExecution with a recoveryPlanExecutionArn carrying an extra trailing path segment:
  expected: status 400; $.__type = 'com.amazon.drs#ValidationException'; headers.x-amzn-errortype shaped to the same error; $.message = "Invalid recovery plan execution ARN format: <arn>"
  actual:   status 404; $.__type = 'ResourceNotFoundException'; headers.x-amzn-errortype = 'ResourceNotFoundException'; $.message = "Recovery plan execution '<arn>' not found."

Cause 2 - drs-recovery-plan-execution-arn-and-filter-errors#task#3 (and 7 further steps in 4 other fixtures), GetRecoveryPlanExecution for an unknown execution; status 404 matches, body does not:
  $.message  expected 'Recovery plan execution not found.'   actual "Recovery plan execution '<full ARN>' not found."
  $.resourceId   expected the execution id (rpe-<id>)        actual the full ARN
  $.resourceType expected 'RecoveryPlanExecution'            actual 'Recovery Plan Execution'

Cause 3 - drs-recovery-plan-execution-start-refusals#task#2 (and 4 further steps in 2 other fixtures), StartRecoveryPlanExecution on a plan with no steps; status 400 matches, message does not:
  expected "Recovery plan '<planId>' has no steps. Add at least one step to the plan before starting an execution."
  actual   "Recovery plan '<planId>' has no steps."

Smithy evidence (services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/smithy-model/com-amazonaws-drs-elasticdisasterrecoveryservice.json): GetRecoveryPlanExecution errors = AccessDenied(403), InternalServer(500), ResourceNotFound(404), Throttling(429), UninitializedAccount(400), Validation(400); ResourceNotFoundException members message/code/resourceId/resourceType; StartRecoveryPlanExecution errors include ValidationException(400).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Cause 1: replay fixture drs-recovery-plan-execution-arn-and-filter-errors, step task#1 - POST /GetRecoveryPlanExecution with a recoveryPlanExecutionArn whose resource portion has an extra trailing path segment after the rpe-<id> component. Observe 404 ResourceNotFoundException instead of 400 ValidationException with the "Invalid recovery plan execution ARN format: <arn>" message.
3. Cause 2: replay fixture drs-recovery-plan-execution-arn-and-filter-errors, step task#3 (or drs-recovery-plan-execution-not-found#task#1) - POST /GetRecoveryPlanExecution with a well-formed ARN for an execution that does not exist. Observe the 404 body's message, resourceId and resourceType.
4. Cause 3: replay fixture drs-recovery-plan-execution-start-refusals, step task#2 (or drs-start-recovery-plan-execution-without-steps-rejected#task#3) - CreateRecoveryPlan, then POST /StartRecoveryPlanExecution for that plan before adding any step. Observe the 400 message lacks the "Add at least one step to the plan before starting an execution." sentence.
