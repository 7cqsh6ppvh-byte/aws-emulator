Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: drs.start-execution-on-deleted-recovery-plan-rejected drs.start-recovery-plan-execution-on-deleted-plan-returns-not-found drs.start-recovery-plan-execution-rejects-plan-with-no-steps
Issue-Shape-Id: com.amazonaws.drs#ElasticDisasterRecoveryService
Issue-Key: drs.start-execution-on-deleted-recovery-plan-rejected|run#8|AssertionError|assert live == ("ValidationException", _NO_STEPS.format(plan_id)), (
Issue-Key: drs.start-recovery-plan-execution-on-deleted-plan-returns-not-found|run#9|AssertionError|code == "ValidationException"
Issue-Key: drs.start-recovery-plan-execution-rejects-plan-with-no-steps|run#9|AssertionError|code == "ValidationException"
Issue-Commit: 0dd2738213f856fed787d3279bc949994036b6c3

# drs StartRecoveryPlanExecution truncates the no-steps ValidationException message, dropping AWS's remediation sentence

> _Note: this issue was identified against the code base at commit `0dd2738213f856fed787d3279bc949994036b6c3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartRecoveryPlanExecution

## Description
One net-new root cause in drs StartRecoveryPlanExecution's refusal path for a recovery plan that has no steps.

Cause 1 of 1: StartRecoveryPlanExecution refuses an ACTIVE recovery plan with no steps with the right error class and status, but serves only the first sentence of AWS's message — the remediation sentence is missing.

AWS: StartRecoveryPlanExecution (POST /StartRecoveryPlanExecution, success code 201) takes recoveryPlanArn -> StrictDRSARN (@required, @length min 20 max 2048, @pattern ^arn:aws(-[a-z0-9]+)*:drs:[a-z0-9-]+:[0-9]{12}:[a-zA-Z0-9_/.-]+$) and mode -> RecoveryPlanExecutionMode (@required); its modeled errors include ValidationException (client, httpError 400) (Smithy: services/service-com-amazonaws-drs-elasticdisasterrecoveryservice/smithy-model/com-amazonaws-drs-elasticdisasterrecoveryservice.json). The model does not state the message text; recorded behavior only: starting a plan that has no steps is refused with HTTP 400, error code ValidationException, and the two-sentence message "Recovery plan '<recoveryPlanId>' has no steps. Add at least one step to the plan before starting an execution." Fixed text of that template is "Recovery plan '" ... "' has no steps. Add at least one step to the plan before starting an execution."; the ONLY variable part is the recovery-plan identifier (the plan-<id> component of the request's recoveryPlanArn / the emulator's stored plan). The plan id seen in a single run is not part of the requirement.

Emulator: same status (400) and same code (ValidationException), but the message is truncated to the first sentence: "Recovery plan '<recoveryPlanId>' has no steps." The second sentence, "Add at least one step to the plan before starting an execution.", is absent.

Why: the error message is a requirement. It is the only machine- and human-readable statement of the remedy, so a client or operator that surfaces or matches the service message loses the actionable half, and any caller asserting on DRS's wording (as all three behavioral checks do) fails even though the status and code are right. The truncation also masks the rest of each check: because the assertion on this message fires first, the subsequent deleted-plan assertions (GetRecoveryPlan / StartRecoveryPlanExecution / ListRecoveryPlanExecutions on a deleted plan answering ResourceNotFoundException "Recovery plan '<planId>' not found.", and no execution being recorded) are never exercised; they may hold or may diverge, and will only be visible once the message is fixed.

Fix: the StartRecoveryPlanExecution handler's validation branch that rejects a step-less plan — restore AWS's full two-sentence message there (the first sentence is already correct, including the plan-id interpolation).

Traces (failing behavioral checks, all three asserting on the same message): drs.start-execution-on-deleted-recovery-plan-rejected, drs.start-recovery-plan-execution-on-deleted-plan-returns-not-found, drs.start-recovery-plan-execution-rejects-plan-with-no-steps.

Relation to open drs issues: open issue 20261203T010529Z-drs-recovery-plan-execution-error-responses-diverge-arn describes the same truncation as its Cause 3, but it is a WIRE issue and carries only wire replay keys (fixture#step from simparity-wire-aws-v1); it does not carry these behavioral check ids, and the suite did not mark these checks as owned by it. A fixer closing that issue should re-replay the three check ids above as well. The other open drs issues own different divergences: 20261130T040523Z (recovery-plan createdAt/updatedAt precision), 20261201T002451Z (CreateRecoveryPlan recoveryPlanArn) and 20261201T081400Z (CreateRecoveryPlanStep accepting unknown source servers).

## Evidence
All three failing checks create a recovery plan with CreateRecoveryPlan (no steps), confirm it reads back ACTIVE under its name, then call StartRecoveryPlanExecution(recoveryPlanArn=<plan arn>, mode="DRILL").

Expected (code, message):
  ("ValidationException", "Recovery plan '<planId>' has no steps. Add at least one step to the plan before starting an execution.")
Actual (code, message) from the emulator:
  ("ValidationException", "Recovery plan '<planId>' has no steps.")

Verbatim assertion failures:
- drs.start-execution-on-deleted-recovery-plan-rejected: AssertionError: starting a live plan with no steps must be refused as invalid, naming it; got ('ValidationException', "Recovery plan 'plan-10000000000000000' has no steps.")
- drs.start-recovery-plan-execution-on-deleted-plan-returns-not-found: AssertionError: while the plan exists its empty step list must refuse the start, got ('ValidationException', "Recovery plan 'plan-10000000000000000' has no steps.")
- drs.start-recovery-plan-execution-rejects-plan-with-no-steps: AssertionError: a plan with no steps must be refused for having none, got ('ValidationException', "Recovery plan 'plan-10000000000000000' has no steps.")

The plan id in the quoted messages ('plan-10000000000000000') is a per-run value filling the template, not part of the requirement. Status 400 and the error code ValidationException match AWS; only the message diverges, by the missing sentence "Add at least one step to the plan before starting an execution."

Smithy evidence: StartRecoveryPlanExecution errors include ValidationException (client, httpError 400) alongside ResourceNotFoundException (404) and ConflictException (409); input recoveryPlanArn is StrictDRSARN @required, mode @required.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the behavioral suite simparity-behavioral-aws-v1 (drs checks).
2. Call drs.CreateRecoveryPlan(name=<unique name>) and take recoveryPlanArn from the response; do NOT add any step.
3. Confirm drs.GetRecoveryPlan(recoveryPlanArn=<arn>) reports name=<unique name>, status=ACTIVE.
4. Call drs.StartRecoveryPlanExecution(recoveryPlanArn=<arn>, mode="DRILL").
5. Observe the refusal is HTTP 400 ValidationException (correct) with message "Recovery plan '<planId>' has no steps." instead of "Recovery plan '<planId>' has no steps. Add at least one step to the plan before starting an execution."
6. Re-replay checks drs.start-recovery-plan-execution-rejects-plan-with-no-steps, drs.start-recovery-plan-execution-on-deleted-plan-returns-not-found and drs.start-execution-on-deleted-recovery-plan-rejected to confirm the fix; the latter two then continue into their deleted-plan assertions, which this truncation currently masks.
