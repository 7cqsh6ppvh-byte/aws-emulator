Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iot.cancel-job-execution-stale-expected-version-rejected
Issue-Shape-Id: com.amazonaws.iot#AWSIotService
Issue-Key: iot.cancel-job-execution-stale-expected-version-rejected|run#14|AssertionError|assert got == ("VersionConflictException",
Issue-Commit: c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6

# iot CancelJobExecution: the stale-expectedVersion VersionConflictException message is emulator-authored, not AWS's fixed text

> _Note: this issue was identified against the code base at commit `c24de9ee54eb0a1fc4ccf6438467bcfaa70a88f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelJobExecution

## Description
One net-new cause.

Cause 1 of 1: CancelJobExecution refuses a cancel that carries an expectedVersion other than the execution's current version with the right error class (409 VersionConflictException) but with a sentence the emulator writes itself instead of AWS's fixed refusal text. Failing check: iot.cancel-job-execution-stale-expected-version-rejected.

AWS: Smithy (services/service-com-amazonaws-iot-awsiotservice/smithy-model/com-amazonaws-iot-awsiotservice.json) models CancelJobExecution as PUT /things/{thingName}/jobs/{jobId}/cancel with member `expectedVersion` (ExpectedVersion, long) documented as "(Optional) The expected current version of the job execution. Each time you update the job execution, its version is incremented. If the version of the job execution stored in Jobs does not match, the update is rejected with a VersionMismatch error, and an ErrorResponse that contains the current job execution status data is returned." The error VersionConflictException is modeled client-kind with httpError 409 and documented as "An exception thrown when the version of an entity specified with the expectedVersion parameter does not match the latest version in the system." The recorded AWS refusal for this class carries code VersionConflictException and the message
  "Expected version <expectedVersion> but found version <versionNumber>"
Its fixed text is "Expected version " and " but found version " (no terminating period); the only variable parts are the expectedVersion the request sent and the versionNumber the execution actually holds in the emulator's state. The message names neither the thing nor the job.

Emulator: the HTTP status and code are right (409 VersionConflictException), but the message is a different sentence that names the thing and the job and inverts the order of the two versions:
  "Job execution for thing <thingName> within job <jobId> is at version <versionNumber>, not the expected version <expectedVersion>."
(recorded instance: 'Job execution for thing sim2real-jobver-dev-6eb32d142493 within job sim2real-jobver-a5984186ec22 is at version 1, not the expected version 4.' — the two names and the two numbers are per-run request/state values, not part of the requirement.)

The same divergence is expected on the second refusal the check asserts, where a cancel naming the pre-cancel version is sent after a successful cancel has advanced the execution to version+1; AWS answers "Expected version <version> but found version <version+1>" there too.

Why: a client that keys on the refusal text — log scrapers, optimistic-concurrency retry logic that parses the current version out of the message to re-issue the cancel, and SDK-level string assertions that distinguish this 409 from the other modeled 409 (InvalidStateTransitionException) — does not match the emulator's sentence. Code that recovers the live version from the message gets no parse at all, so a conditional cancel loop written against real IoT Jobs cannot make progress against the emulator.

Fix: the message construction for the version-conflict branch in the iot CancelJobExecution refusal decision (`crate::state::cancel_refusal`, surfaced as CancelJobExecutionRefusal::VersionConflict in the handler) must emit AWS's fixed sentence with only the requested expectedVersion and the stored versionNumber substituted, in that order, and must not name the thing or the job or append a period. The transition logic itself is not implicated: the check's surrounding assertions (the refused cancel leaving the execution QUEUED at its original version with empty statusDetails) were not reached because the message assertion fails first, so only the refusal text is known to diverge.

Note: the open issue 20261129T230606Z-iot-canceljobexecution-the-in-progress-without-force-refusal.md does NOT cover this — that one is the InvalidStateTransitionException (IN_PROGRESS-without-force) message; this is the VersionConflictException (stale expectedVersion) message, a different branch and a different fixed text. The open issue 20261125T045434Z-iot-canceljobexecution-stub.md also does not cover it: the operation answers and performs the version check, and this is a message-fidelity defect in the implemented handler.

Traces: iot.cancel-job-execution-stale-expected-version-rejected (assertion at check_iot_cancel_job_execution_stale_expected_version_rejected.py:78). Handler: services/service-com-amazonaws-iot-awsiotservice/src/ops/cancel_job_execution.rs:289-299.

## Evidence
Check iot.cancel-job-execution-stale-expected-version-rejected, [mismatch].

Expected (AWS) — (code, message):
  ("VersionConflictException", "Expected version <wrong> but found version <version>")
  where <wrong> is the expectedVersion the request sent and <version> is the execution's stored versionNumber.

Actual (emulator):
  code    = "VersionConflictException"   (matches)
  message = "Job execution for thing <thingName> within job <jobId> is at version <versionNumber>, not the expected version <expectedVersion>."

AssertionError: refusal was ('VersionConflictException', 'Job execution for thing sim2real-jobver-dev-6eb32d142493 within job sim2real-jobver-a5984186ec22 is at version 1, not the expected version 4.')

Fixed vs variable: AWS's fixed text is "Expected version " and " but found version ", with no trailing period; the variable parts are the request's expectedVersion and the state's current versionNumber, in that order. The emulator substitutes a wholly different sentence, adds the thingName and jobId from the request URI, reverses the two versions and terminates with a period. The generated thing/job names and the concrete numbers 1 and 4 in the recorded instance are per-run values, not requirements.

Smithy: CancelJobExecution -> PUT /things/{thingName}/jobs/{jobId}/cancel; input member expectedVersion (ExpectedVersion, long); errors include VersionConflictException (client, httpError 409) "An exception thrown when the version of an entity specified with the expectedVersion parameter does not match the latest version in the system."

## Steps to Reproduce
1. iot.create_thing(thingName=T); iot.describe_thing(thingName=T) to capture thingArn.
2. iot.create_job(jobId=J, targets=[thingArn], document='{"step":"rotate-credentials"}').
3. Poll iot.describe_job_execution(jobId=J, thingName=T) until it returns; note execution['versionNumber'] (= V) and that status is QUEUED.
4. Call iot.cancel_job_execution(jobId=J, thingName=T, expectedVersion=V+3, statusDetails={"by": "operator"}).
   Expected: ClientError 409 VersionConflictException with Message "Expected version <V+3> but found version <V>".
   Actual:   409 VersionConflictException with Message "Job execution for thing <T> within job <J> is at version <V>, not the expected version <V+3>."
5. (Same divergence on the second refusal) Cancel successfully with expectedVersion=V, then call iot.cancel_job_execution(jobId=J, thingName=T, expectedVersion=V) again.
   Expected: Message "Expected version <V> but found version <V+1>".
