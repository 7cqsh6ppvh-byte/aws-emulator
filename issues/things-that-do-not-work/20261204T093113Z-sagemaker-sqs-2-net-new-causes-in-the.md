Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sagemaker__sqs.callback-token-answered-once-is-rejected-for-a-second-answer sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token sagemaker__sqs.stopped-execution-answered-with-step-failure-ends-failed-with-the-consumer-reason
Issue-Key: sagemaker__sqs.callback-token-answered-once-is-rejected-for-a-second-answer|run#22|AssertionError|assert got == expected, f"a second answer with a used token gave {got!r}"
Issue-Key: sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token|run#30|AssertionError|assert final["PipelineExecutionStatus"] == "Succeeded", (
Issue-Key: sagemaker__sqs.stopped-execution-answered-with-step-failure-ends-failed-with-the-consumer-reason|run#24|AssertionError|assert final["PipelineExecutionStatus"] == "Failed", (
Issue-Commit: d99c63fe47a520e623792b370694ea9b8c7689f9

# sagemaker__sqs: 2 net-new causes in the Pipelines Callback plane — answering an already-terminal step is refused as ConflictException with emulator-authored wording instead of AWS's ValidationException, and a stopped execution whose callback is then answered always ends Stopped instead of Succeeded/Failed

> _Note: this issue was identified against the code base at commit `d99c63fe47a520e623792b370694ea9b8c7689f9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendPipelineExecutionStepFailure

## Description
TWO net-new root causes, both in the SageMaker Pipelines Callback-step plane, grounded in the three failing behavioral checks the suite report lists under `### sagemaker__sqs`. Neither is marked ALREADY FILED nor OWNED in this replay.

=== Cause 1 of 2: answering a Callback token whose step has already reached a terminal status is refused with the wrong error code AND an emulator-authored message ===
Failing check: sagemaker__sqs.callback-token-answered-once-is-rejected-for-a-second-answer (1 check).

AWS: Smithy (services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json, awsJson1_1) models SendPipelineExecutionStepFailure input {CallbackToken required @length 10-10 @pattern ^[a-zA-Z0-9]+$, FailureReason @length 0-256, ClientRequestToken idempotencyToken} and errors ConflictException(400)/ResourceLimitExceeded(400)/ResourceNotFound(400) only — the code AWS actually uses here is NOT modelled, so this is recorded behavior for the code and message. Recorded behavior: once the Callback step has been answered and the step is terminal (Succeeded), a second answer for the same token is refused with error code `ValidationException` and the message `Step <StepName> cannot be failed as it is not in Executing or Stopping statuses.` — fixed text `Step ` ... ` cannot be failed as it is not in Executing or Stopping statuses.`, with the single variable part being the name of the Callback step the token belongs to, taken from the pipeline definition (here `AwaitApproval`). The refusal changes nothing: the execution stays Succeeded, the step stays Succeeded with its first answer's OutputParameters, and no further callback message is queued.
Emulator: the refusal carries code `ConflictException` and the message `Step <StepName> of pipeline execution <execution ARN> is already Succeeded, so its outcome cannot be reported again.` — a different error class and an invented sentence that additionally interpolates the execution ARN and the step's current status, neither of which appears in AWS's wording. (The ARN and step name in the recording are per-run values; the requirement is the code and the fixed text above with the step name substituted.)
Why: a client distinguishes a losing race on a callback token (ValidationException — the step is no longer answerable, give up) from a genuine conflict (ConflictException — a retryable/concurrent-modification class that botocore and the AWS SDK retry policies treat differently). With the code swapped, SDK retry logic retries a permanently-refused answer, and application code that branches on `Error.Code == "ValidationException"` or matches the documented sentence treats the refusal as an unknown failure and aborts the worker.
Fix: the terminal-step precondition in the SendPipelineExecutionStepFailure handler (services/service-com-amazonaws-sagemaker-sagemaker/src/ops/send_pipeline_execution_step_failure.rs), and the same precondition on the SendPipelineExecutionStepSuccess path — it must emit ValidationException with AWS's fixed sentence and the step name, not a ConflictException with locally composed prose.

=== Cause 2 of 2: after StopPipelineExecution, the Callback answer no longer decides the execution's terminal status — the execution always ends Stopped ===
Failing checks: sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token and sagemaker__sqs.stopped-execution-answered-with-step-failure-ends-failed-with-the-consumer-reason (2 checks).

AWS: recorded behavior only — Smithy models StopPipelineExecution {PipelineExecutionArn required, ClientRequestToken required idempotencyToken} -> {PipelineExecutionArn}, and DescribePipelineExecution.PipelineExecutionStatus as the enum PipelineExecutionStatus, but not the stop-with-callback semantics. Recorded behavior (and the documented Callback-step contract): stopping an execution that is held by a Callback step does NOT terminate it. The service queues a second message to the step's SQS queue with status `Stopping`, carrying the SAME 10-character token, the same pipelineExecutionArn and the same resolved arguments, and the execution stays non-terminal until that token is answered. The answer then decides the terminal status: SendPipelineExecutionStepSuccess ends the execution `Succeeded` with the answered OutputParameters recorded under the step's Metadata.Callback; SendPipelineExecutionStepFailure ends it `Failed`, with the step row reporting StepStatus `Failed` and FailureReason exactly the consumer-supplied FailureReason string.
Emulator: both stop paths reach a terminal `Stopped` instead. In the success case DescribePipelineExecution reports PipelineExecutionStatus 'Stopped' (FailureReason None) after the token is answered with SendPipelineExecutionStepSuccess; in the failure case it reports 'Stopped' after SendPipelineExecutionStepFailure, so the consumer's FailureReason is never reflected as the execution's/step's failure. The Stopping message itself and its token/arguments now match, so the divergence is isolated to how the stopped execution is terminalized.
Why: the Callback step exists so an external worker can finish or abort in-flight external work after a stop request. A client that stops an execution and then answers the token cannot tell from the API whether the worker succeeded or aborted — every outcome reads `Stopped`, the consumer's FailureReason is lost, and the answered OutputParameters are not observable. Orchestration that branches on Succeeded/Failed after a stop (cleanup, alerting, retry of the external export) takes the wrong branch every time.
Fix: the pipeline-execution state machine's stop handling (services/service-com-amazonaws-sagemaker-sagemaker/src/ops/stop_pipeline_execution.rs plus the Callback-step completion path shared by send_pipeline_execution_step_success.rs / send_pipeline_execution_step_failure.rs) — a stop must mark the execution Stopping and leave the callback token answerable, and the terminal status must be derived from the answer (success -> Succeeded, failure -> Failed with the given FailureReason propagated to the step row), rather than being pinned to Stopped when the stop is requested.

Related open issue (does NOT cover either cause): 20261130T143536Z-sagemaker-sqs-the-callback-step-s-sqs-message-e81f33.md carries a replay key for the stop-notification check, but its key is the `arguments` resolution assertion, which now passes; the check fails later, on the terminal status, so no open issue carries the current replay key.

Traces: sagemaker__sqs.callback-token-answered-once-is-rejected-for-a-second-answer (cause 1); sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token and sagemaker__sqs.stopped-execution-answered-with-step-failure-ends-failed-with-the-consumer-reason (cause 2).

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1726/1931 passed (89.4%), 166 mismatched, 39 errored, 0 skipped, bootstrap_signal false. sagemaker and sqs both answer; the three checks below are the only sagemaker__sqs failures and none is marked ALREADY FILED or OWNED.

Cause 1 — [mismatch] sagemaker__sqs.callback-token-answered-once-is-rejected-for-a-second-answer
  check_sagemaker__sqs_callback_token_answered_once_is_rejected_for_a_second_answer.py:240 in run
  assert got == expected, f"a second answer with a used token gave {got!r}"
  AssertionError: a second answer with a used token gave ('ConflictException', 'Step AwaitApproval of pipeline execution arn:aws:sagemaker:us-west-2:000000000000:pipeline/sim2real-xsvc-cbonce-95fc74423ee4/execution/7357b70cebe552c9a1ce40392c435758 is already Succeeded, so its outcome cannot be reported again.')
  Expected (AWS): ('ValidationException', 'Step AwaitApproval cannot be failed as it is not in Executing or Stopping statuses.') — fixed text 'Step ' / ' cannot be failed as it is not in Executing or Stopping statuses.', variable part = the Callback step's name from the pipeline definition. The pipeline/execution ids in the emulator's message are per-run values and are not part of AWS's template at all.
  Actual (emulator): HTTP 400 with code ConflictException and the locally composed sentence above.

Cause 2a — [mismatch] sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token
  check_sagemaker__sqs_stop_with_running_callback_step_queues_a_stopping_message_and_waits_for_the_token.py:242 in run
  assert final["PipelineExecutionStatus"] == "Succeeded", (...)
  AssertionError: a stopped execution whose callback is answered with success must end Succeeded, not 'Stopped' (None)
  Expected (AWS): after StopPipelineExecution on a Callback-held execution and SendPipelineExecutionStepSuccess(CallbackToken=<the queued token>, OutputParameters=[{Name:'verdict',Value:...}]), DescribePipelineExecution reports PipelineExecutionStatus 'Succeeded' and the step row reports StepStatus 'Succeeded' with those OutputParameters under Metadata.Callback.
  Actual (emulator): PipelineExecutionStatus 'Stopped', FailureReason absent.

Cause 2b — [mismatch] sagemaker__sqs.stopped-execution-answered-with-step-failure-ends-failed-with-the-consumer-reason
  check_sagemaker__sqs_stopped_execution_answered_with_step_failure_ends_failed_with_the_consumer_reason.py:224 in run
  assert final["PipelineExecutionStatus"] == "Failed", (...)
  AssertionError: a stopped execution answered with a step failure must end Failed, not 'Stopped'
  Expected (AWS): after the stop, SendPipelineExecutionStepFailure(CallbackToken=<the queued token>, FailureReason=<consumer text>) returns the same PipelineExecutionArn (this part passes) and the execution ends 'Failed', with the step row = (<step name>, 'Failed', <that same FailureReason string>).
  Actual (emulator): PipelineExecutionStatus 'Stopped'; the consumer's FailureReason is not reflected.

Model grounding — smithy_query on services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json:
  SendPipelineExecutionStepFailure: input {CallbackToken required @length 10-10 @pattern ^[a-zA-Z0-9]+$, FailureReason @length 0-256, ClientRequestToken idempotencyToken @length 32-128}, output {PipelineExecutionArn @pattern ^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:pipeline\/.*\/execution\/.*$}, errors ConflictException(400)/ResourceLimitExceeded(400)/ResourceNotFound(400).
  SendPipelineExecutionStepSuccess: same error set, OutputParameters @length 0-50.
  StopPipelineExecution: input {PipelineExecutionArn required, ClientRequestToken required idempotencyToken}, errors ConflictException(400)/ResourceNotFound(400).
  DescribePipelineExecution: output PipelineExecutionStatus (enum), FailureReason @length 0-1300; errors ResourceNotFound(400).
  ValidationException is not in the modelled error set for these operations, so cause 1's code and message are grounded in the recording, not the model.

## Steps to Reproduce
Against the booted emulator with boto3/botocore pointed at it (sqs, iam, sagemaker clients):

Shared setup
1. sqs.create_queue(...); read QueueArn via get_queue_attributes.
2. iam.create_role with a trust policy for sagemaker.amazonaws.com, plus an inline policy allowing sqs:SendMessage on that queue ARN.
3. sagemaker.create_pipeline(PipelineName=P, RoleArn=<that role>, PipelineDefinition={"Version":"2020-12-01","Parameters":[{"Name":"Ticket","Type":"String","DefaultValue":"none"}],"Steps":[{"Name":"AwaitApproval","Type":"Callback","SqsQueueUrl":<queue url>,"Arguments":{"ticket":{"Get":"Parameters.Ticket"}},"OutputParameters":[{"OutputName":"approver","OutputType":"String"}]}]}).
4. sagemaker.start_pipeline_execution(PipelineName=P, PipelineParameters=[{"Name":"Ticket","Value":"T-1"}]); sqs.receive_message and json.loads the Body to read its 10-character `token`.

Cause 1
5. sagemaker.send_pipeline_execution_step_success(CallbackToken=<token>, OutputParameters=[{"Name":"approver","Value":"first"}]) and poll describe_pipeline_execution until the execution is Succeeded.
6. sagemaker.send_pipeline_execution_step_failure(CallbackToken=<the same token>, FailureReason="late reviewer") and inspect ClientError.response["Error"].
   Expected: Code 'ValidationException', Message 'Step AwaitApproval cannot be failed as it is not in Executing or Stopping statuses.'
   Observed: Code 'ConflictException', Message 'Step AwaitApproval of pipeline execution <arn> is already Succeeded, so its outcome cannot be reported again.'
7. Confirm nothing moved: describe_pipeline_execution still Succeeded, list_pipeline_execution_steps still [('AwaitApproval','Succeeded')] with OutputParameters {'approver':'first'}, and no new message on the queue.

Cause 2 (success answer)
8. Repeat steps 1-4 with a fresh pipeline/execution and leave the token unanswered.
9. sagemaker.stop_pipeline_execution(PipelineExecutionArn=<arn>); sqs.receive_message again — the body must have status 'Stopping' with the same token (this holds today).
10. sagemaker.send_pipeline_execution_step_success(CallbackToken=<token>, OutputParameters=[{"Name":"approver","Value":"withdrawn"}]), then poll describe_pipeline_execution to a terminal status.
   Expected: 'Succeeded', step row ('AwaitApproval','Succeeded') with Metadata.Callback.OutputParameters {'approver':'withdrawn'}.
   Observed: 'Stopped'.

Cause 2 (failure answer)
11. Repeat steps 1-4 and 9 with a fresh pipeline/execution, then sagemaker.send_pipeline_execution_step_failure(CallbackToken=<token>, FailureReason="cancelled by its consumer") and poll to a terminal status.
   Expected: 'Failed', step row ('AwaitApproval','Failed','cancelled by its consumer').
   Observed: 'Stopped', with the consumer reason absent.

12. Re-replay the three checks in trace_ids and confirm all three pass.
