Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token
Issue-Key: sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token|run#15|AssertionError|assert first.get("arguments") == {"batch": batch, "stage": "review"}, (
Issue-Commit: 1a9ff27f41ce31e6501df9f2c634905f51cd2986

# sagemaker__sqs: the Callback step's SQS message still carries Arguments unresolved as {"Get": "Parameters.<name>"} on the stop path, so the stop-notification check now fails on the arguments assertion

> _Note: this issue was identified against the code base at commit `1a9ff27f41ce31e6501df9f2c634905f51cd2986`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartPipelineExecution

## Description
ONE net-new root cause for THIS check's replay key, grounded in the failing behavioral check the suite report lists under `### sagemaker__sqs`.

=== Cause 1 of 1: the Callback step's queued message carries the step's Arguments verbatim from the pipeline definition — the literal {"Get": "Parameters.<name>"} expression — instead of the value resolved from the execution's PipelineParameters ===
Failing check: sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token (1 check).

AWS: recorded behavior only for the SQS body — Smithy (sagemaker, awsJson1_1) models the step metadata (`CallbackStepMetadata` {CallbackToken, SqsQueueUrl, OutputParameters}) and StartPipelineExecution's input (PipelineName required @length 1-2048, PipelineParameters ParameterList @length 0-200, ClientRequestToken required idempotencyToken @length 32-128) and output (PipelineExecutionArn @pattern ^arn:aws[a-z\-]*:sagemaker:[a-z0-9\-]*:[0-9]{12}:pipeline\/.*\/execution\/.*$), but not the callback payload. A definition's `{"Get": "Parameters.<name>"}` is a pipeline-variable reference the service resolves when the execution runs, from the execution's PipelineParameters (falling back to the parameter's DefaultValue). Recorded behavior: for a definition declaring Parameters [{Name:"Batch",Type:"String",DefaultValue:...}] and a Callback step with Arguments {"batch":{"Get":"Parameters.Batch"},"stage":"review"}, an execution started with PipelineParameters [{Name:"Batch",Value:<v>}] queues a body whose `arguments` is {"batch": <v>, "stage": "review"} — resolved scalars, with no `Get` wrapper surviving anywhere.
Emulator: `arguments` is the definition text verbatim — {'batch': {'Get': 'Parameters.Batch'}, 'stage': 'review'} — so the literal reference object reaches the consumer. The parameter value is per-run; the requirement is that no `Get` wrapper survives into the body.
Why: the consumer of a Callback step is an external worker that acts on `arguments` (an S3 URI, a batch id, a destination). It receives a JSON object describing a pipeline expression instead of the value, so it either does the wrong work or fails to parse, and parameterised pipelines cannot be driven at all. Here it also blocks the stop-path assertions that follow, so the Stopping-notification behaviour is unverifiable.
Fix: the Callback-step dispatcher in the pipeline-execution runner — the step's `Arguments` must be passed through the execution's pipeline-variable resolution (PipelineParameters, DefaultValue fallback, the same `Get` resolution used elsewhere) before the body is serialized and enqueued, on the stop path as well as the initial dispatch.
Note on what is already filed: open issue 20261127T123223Z-sagemaker-sqs-the-callback-step-s-sqs-message.md describes this same unresolved-`Get` defect as its cause 1 and lists this check id in its Issue-Trace-Ids, but the replay key it carries for THIS check is the `assert first.get("pipelineExecutionArn") == execution_arn` assertion (its cause 2). That assertion now passes; the check fails earlier-listed cause 1's assertion instead, so the suite reports this check as neither blocked nor owned and no open issue carries its current replay key. Fixing cause 1 of that issue should close this one; this issue exists to carry the current replay key so the check is re-replayed.
Traces: sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token.

## Evidence
From one replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1648/1931 passed (85.3%), 240 mismatched, 43 errored, 0 skipped, bootstrap_signal false. sagemaker and sqs both answer.

[mismatch] sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token
  run.py:461 -> body = calls.in_phase(calls.BODY, lambda: fn(ctx))
  check_sagemaker__sqs_stop_with_running_callback_step_queues_a_stopping_message_and_waits_for_the_token.py:213 in run
  assert first.get("arguments") == {"batch": batch, "stage": "review"}, (
  AssertionError: the callback message did not carry the resolved step arguments: {'batch': {'Get': 'Parameters.Batch'}, 'stage': 'review'}

Expected (AWS): the queued Callback body's `arguments` is {"batch": <the value of PipelineParameters entry Batch>, "stage": "review"} — the literal "review" passed through unchanged, the `{"Get": "Parameters.Batch"}` reference replaced by the execution's parameter value.
Actual (emulator): `arguments` is {'batch': {'Get': 'Parameters.Batch'}, 'stage': 'review'} — the reference object is enqueued unresolved. The parameter value is per-run and is not part of the requirement.

Model grounding — smithy_query on services/service-com-amazonaws-sagemaker-sagemaker/smithy-model/com-amazonaws-sagemaker-sagemaker.json: StartPipelineExecution input {PipelineName required @length 1-2048, PipelineExecutionDisplayName, PipelineParameters ParameterList @length 0-200, PipelineExecutionDescription, ClientRequestToken required idempotencyToken @length 32-128, ...}, output {PipelineExecutionArn}, errors ConflictException(400)/ResourceLimitExceeded(400)/ResourceNotFound(400). The SQS callback payload is not modelled, so the body shape is recorded behavior only.

## Steps to Reproduce
Against the booted emulator with boto3/botocore pointed at it:
1. sqs.create_queue, read its QueueArn, and iam.create_role with a trust policy for sagemaker.amazonaws.com plus an inline allow of sqs:SendMessage on that queue ARN.
2. sagemaker.create_pipeline with RoleArn=<that role> and a definition {"Version":"2020-12-01","Parameters":[{"Name":"Batch","Type":"String","DefaultValue":"none"}],"Steps":[{"Name":"AwaitReview","Type":"Callback","SqsQueueUrl":<queue url>,"Arguments":{"batch":{"Get":"Parameters.Batch"},"stage":"review"},"OutputParameters":[{"OutputName":"approver","OutputType":"String"}]}]}.
3. sagemaker.start_pipeline_execution(PipelineName=..., PipelineParameters=[{"Name":"Batch","Value":"B-1"}]); keep the returned PipelineExecutionArn.
4. sqs.receive_message and json.loads the Body.
   Expected: arguments == {"batch": "B-1", "stage": "review"}.
   Observed: arguments == {"batch": {"Get": "Parameters.Batch"}, "stage": "review"}.
5. With the step still waiting, sagemaker.stop_pipeline_execution(PipelineExecutionArn=<that ARN>) and receive again: the stop body for the same token shows the same unresolved arguments.
6. Re-replay sagemaker__sqs.stop-with-running-callback-step-queues-a-stopping-message-and-waits-for-the-token and confirm it passes.
