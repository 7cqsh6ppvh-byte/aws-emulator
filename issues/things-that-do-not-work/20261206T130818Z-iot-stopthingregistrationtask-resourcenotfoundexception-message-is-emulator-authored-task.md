Issue-Source: trace-sweep-divergence
Issue-Trace: iot-stop-thing-registration-task-id-length-bound
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iot-stop-thing-registration-task-id-length-bound iot-thing-registration-task-not-found
Issue-Shape-Id: com.amazonaws.iot#AWSIotService
Issue-Key: iot|StopThingRegistrationTask|4xx->4xx|$.message
Issue-Commit: 47a312482edbecc0074f4da48c290c3ab6e788de

# iot StopThingRegistrationTask ResourceNotFoundException message is emulator-authored ("Task doesn't exist")

> _Note: this issue was identified against the code base at commit `47a312482edbecc0074f4da48c290c3ab6e788de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StopThingRegistrationTask

## Description
Cause 1 of 1: StopThingRegistrationTask on a taskId that names no thing-registration task is refused with the right error class and HTTP status, but with a message the emulator wrote itself instead of the message AWS IoT returns for this error class.

AWS: Smithy (services/service-com-amazonaws-iot-awsiotservice) models StopThingRegistrationTask as PUT /thing-registration-tasks/{taskId}/cancel, input member taskId @httpLabel @required with @length min 0 max 40, and binds ResourceNotFoundException (client, httpError 404) among its errors. The model does not fix the message text, so the message requirement is recorded behavior only: AWS answers 404 ResourceNotFoundException whose message follows the fixed template "Record for HashKey:[<accountId>:<taskId>] not found". In that template the fixed text is "Record for HashKey:[", the ":" separator, and "] not found"; the variable parts are the caller's 12-digit AWS account id and the taskId taken verbatim from the request's {taskId} path label. The recorded refusal for a probe task id shows exactly that shape, with the account id of the calling credentials and the requested task id filled in. The same message is served whether the task id is simply unknown or is a maximum-length (40-character) id that was never created, so the length bound does not change the error class or the wording.

Emulator: answers HTTP 404 with the correct ResourceNotFoundException class but the body carries message "Task doesn't exist" — a fixed string with no account id and no taskId interpolated at all. $.message diverges on every unknown-task refusal of this operation; the status and error code match.

Why: a client relying on AWS's behavior loses the identity of the thing being reported missing. The AWS message is the only place the refusal names which task id (and which account) was not found, so callers and support tooling that parse or log the message — error-classification middleware keyed on the "Record for HashKey:" prefix, retry logic that distinguishes a missing record from a mis-scoped account, and operators correlating a failed cancel with a registration task id — get a constant string that identifies nothing. Assertions on the refusal message fail against the emulator even though the caller's code is correct, and a test suite that pins AWS's wording cannot pass.

Fix: belongs in the iot StopThingRegistrationTask handler's not-found path (the lookup-miss branch that builds the ResourceNotFoundException), which must format the message from the request's taskId path label and the request's account id using AWS's "Record for HashKey:[<accountId>:<taskId>] not found" template rather than emitting a literal constant. The error class and the 404 status it already produces are correct and should not change.

Traces: iot-stop-thing-registration-task-id-length-bound#task#1 (representative, 40-character task id), iot-thing-registration-task-not-found#task#1 and iot-thing-registration-task-not-found#task#4 (same cluster, unknown task id, and the repeat after a describe) — all three report $.message value_mismatch with expected 'Record for HashKey:[<accountId>:<taskId>] not found' and actual "Task doesn't exist".

## Evidence
Divergence cluster service=iot|StopThingRegistrationTask|status=404->404|keys=$.message (verdict: mismatch, affected_count 3).

Expected (recorded AWS): HTTP 404, ResourceNotFoundException, $.message = 'Record for HashKey:[000000000000:sim2real-probe-stop-0a08a09d77c9d6ff617b] not found'. Fixed text: "Record for HashKey:[" ... ":" ... "] not found". Variable parts: the account id (000000000000 in this recording) and the task id (sim2real-probe-stop-0a08a09d77c9d6ff617b in this recording) taken from the request's {taskId} label — neither recorded value is itself a requirement.

Actual (emulator): HTTP 404, correct error class, $.message = "Task doesn't exist" — a constant carrying neither the account id nor the requested taskId.

Smithy evidence: StopThingRegistrationTask http PUT /thing-registration-tasks/{taskId}/cancel code 200; input taskId @httpLabel @required @length(min 0, max 40); errors include ResourceNotFoundException (client, httpError 404), InvalidRequestException 400, ThrottlingException 400, UnauthorizedException 401, InternalFailureException 500. The model binds the error class but not the message text, so the wording above is recorded behavior only.

Affected steps: iot-stop-thing-registration-task-id-length-bound#task#1, iot-thing-registration-task-not-found#task#1, iot-thing-registration-task-not-found#task#4.

## Steps to Reproduce
1. Replay fixture iot-stop-thing-registration-task-id-length-bound, step task#1 (or iot-thing-registration-task-not-found, steps task#1 / task#4) against the emulator.
2. The step issues PUT /thing-registration-tasks/{taskId}/cancel for a taskId that no thing-registration task uses (a 40-character id in the length-bound fixture; a plain unknown id in the not-found fixture).
3. Observe the response: HTTP 404 with ResourceNotFoundException, as expected.
4. Compare the response body's $.message against the recording: the emulator serves "Task doesn't exist" where AWS serves 'Record for HashKey:[<accountId>:<taskId>] not found' with the caller's account id and the requested task id interpolated.
5. Fix is confirmed when the message matches AWS's template with the request's taskId and account id filled in, and the status stays 404 with error code ResourceNotFoundException.
