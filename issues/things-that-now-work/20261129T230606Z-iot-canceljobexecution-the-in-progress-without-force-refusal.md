Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iot.cancel-in-progress-job-execution-without-force-rejected
Issue-Key: iot.cancel-in-progress-job-execution-without-force-rejected|run#18|AssertionError|assert (code, message) == (
Issue-Commit: cc6f18aa3a297ef50f56e60499f511c391eb5e69

# iot CancelJobExecution: the IN_PROGRESS-without-force refusal message is emulator-authored, not AWS's fixed text

> _Note: this issue was identified against the code base at commit `cc6f18aa3a297ef50f56e60499f511c391eb5e69`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelJobExecution

## Description
One net-new cause.

Cause 1 of 1: CancelJobExecution refuses a cancel of an IN_PROGRESS job execution with the right error class but a message the emulator writes itself, instead of AWS's fixed refusal text. Failing check: iot.cancel-in-progress-job-execution-without-force-rejected.

AWS: Smithy (services/service-com-amazonaws-iot-awsiotservice) models CancelJobExecution as PUT /things/{thingName}/jobs/{jobId}/cancel with member `force` (ForceFlag, httpQuery "force", default false) documented as: "If true the job execution will be canceled if it has status IN_PROGRESS or QUEUED, otherwise the job execution will be canceled only if it has status QUEUED. If you attempt to cancel a job execution that is IN_PROGRESS, and you do not set force to true, then an InvalidStateTransitionException will be thrown." InvalidStateTransitionException is modeled client-kind with httpError 409. The recorded AWS refusal for this class carries code InvalidStateTransitionException and the message
  "Job execution for thing <thingName> within job <jobId> cannot be canceled."
Its fixed text is "Job execution for thing ", " within job " and " cannot be canceled."; the only variable parts are <thingName> and <jobId>, both taken verbatim from the request path. The message states no status and no remedy.

Emulator: the status/code are right (InvalidStateTransitionException), but the message is a different sentence — an extra status clause and an extra remedy clause are appended:
  "Job execution for thing <thingName> within job <jobId> in status IN_PROGRESS cannot be canceled without force flag."
(recorded instance: "Job execution for thing sim2real-behav-iot-run-38ccc0f4a721 within job sim2real-behav-iot-job-2192aa72a3e3 in status IN_PROGRESS cannot be canceled without force flag." — the two names are per-run request values, not part of the requirement). So the emulator inserts " in status <status>" before "cannot be canceled" and replaces the terminating "." with " without force flag.".

Why: a client that keys on the refusal text — log scrapers, retry/remediation rules, and SDK-level string assertions that distinguish the un-cancelable-execution refusal from the other 409 (VersionConflictException) — does not match the emulator's sentence, so the refusal is misclassified even though the code is correct. Any test or operator runbook written against real IoT Jobs wording fails against the emulator.

Fix: the message construction in the iot CancelJobExecution handler's state-transition check (where the IN_PROGRESS-without-force branch raises InvalidStateTransitionException) must emit AWS's fixed sentence with only thingName and jobId substituted, dropping the status and "without force flag" clauses. The positive controls in the same check pass — the QUEUED neighbour cancels without force, the forced cancel of the IN_PROGRESS execution succeeds and both planes then read it terminal — so only the refusal text diverges, not the transition logic.

Note: the still-open issue 20261125T045434Z-iot-canceljobexecution-stub.md ("Implement iot CancelJobExecution: unimplemented scaffold stub") does not cover this: the operation now answers and performs the transition, and this is a message-fidelity defect in the implemented handler.

Traces: iot.cancel-in-progress-job-execution-without-force-rejected (the refusal asserted after the QUEUED positive control).

## Evidence
Check iot.cancel-in-progress-job-execution-without-force-rejected, assertion at check_iot_cancel_in_progress_job_execution_without_force_rejected.py:138.

Expected (AWS) — (code, message):
  ("InvalidStateTransitionException", "Job execution for thing <thingName> within job <jobId> cannot be canceled.")

Actual (emulator):
  code    = "InvalidStateTransitionException"   (matches)
  message = "Job execution for thing <thingName> within job <jobId> in status IN_PROGRESS cannot be canceled without force flag."

AssertionError: canceling the IN_PROGRESS execution without force gave 'InvalidStateTransitionException': 'Job execution for thing sim2real-behav-iot-run-38ccc0f4a721 within job sim2real-behav-iot-job-2192aa72a3e3 in status IN_PROGRESS cannot be canceled without force flag.'

Fixed vs variable: fixed text is "Job execution for thing " / " within job " / " cannot be canceled."; variable parts are thingName and jobId from the request URI. The emulator adds the non-AWS clauses " in status IN_PROGRESS" and " without force flag".

Smithy: CancelJobExecution -> PUT /things/{thingName}/jobs/{jobId}/cancel; errors include InvalidStateTransitionException (client, httpError 409); member force: ForceFlag, httpQuery "force", default false.

## Steps to Reproduce
1. iot.create_thing for two things, T_started and T_waiting; capture their thingArns.
2. iot.create_job(jobId=J, targets=[arn(T_started), arn(T_waiting)], document='{"step":"report-version"}', targetSelection='SNAPSHOT'); wait until both executions report QUEUED via describe_job_execution.
3. Against the iot:Data-ATS endpoint, call iot-jobs-data start_next_pending_job_execution(thingName=T_started) — the execution becomes IN_PROGRESS.
4. Positive control: iot.cancel_job_execution(jobId=J, thingName=T_waiting) succeeds and that execution reaches CANCELED.
5. Call iot.cancel_job_execution(jobId=J, thingName=T_started) with no force flag.
   Expected: ClientError 409 InvalidStateTransitionException with Message "Job execution for thing <T_started> within job <J> cannot be canceled."
   Actual:   409 InvalidStateTransitionException with Message "Job execution for thing <T_started> within job <J> in status IN_PROGRESS cannot be canceled without force flag."
