Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.durable-execution-callback-failure-flow
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.durable-execution-callback-failure-flow|_receive_callback_id#7|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=1, WaitTimeSeconds=10)
Issue-Commit: 76f746b5965121353b22ae227b995a601e952faf

# lambda: the durable-execution callback FAILURE flow never settles inside the check budget

> _Filed out of `20261107T135301Z-lambda-9-net-new-root-causes-in-durable.md` (the one key of
> cause 1 of 9 that is still open; its other twelve keys are resolved — durable executions now
> run to SUCCEEDED, the history is append-only with monotonic checkpoint sequence numbers,
> `GetDurableExecutionState` is implemented, a duplicate name is refused 409 and a stop on a
> terminal execution is a no-op). The key above is that bundle's._

## Operation
SendDurableExecutionCallbackFailure

## Description
AWS: a durable handler that asks for a callback publishes the callback id to the outside world
— here onto an Amazon SQS queue the handler sends to — and a client that receives it answers
`SendDurableExecutionCallbackFailure`, after which the execution resumes and ends on that
failure.

Emulator: the SUCCESS flow of the same shape settles
(`lambda.durable-execution-callback-success-flow` and
`lambda.durable-execution-callback-already-resolved-rejected` both pass), but the FAILURE flow
does not: the check's `sqs.receive_message(..., WaitTimeSeconds=10)` never sees the callback id
the handler sent, and the check ends on its 60 s budget.

Why: a client that drives a callback to a FAILURE cannot complete the flow at all.

Where to look: the callback id is minted by the run's own durable context
(`crate::state::durable_callbacks` and
`services/service-com-amazonaws-lambda-awsgirapiservice/src/state/execution/durable_sdk_guest.rs`),
and reaches the queue through the AWS SDK this runtime supplies the handler
(`crate::state::execution::aws_sdk_guest`); the leg that differs from the passing success flow
is what the failing handler does before it waits.

Fix: whatever the failure-flow handler does that the success-flow handler does not — the
callback id has to reach the queue in both.

## Evidence
'Check timed out after 60.0s', at `_receive_callback_id` on
`sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=1, WaitTimeSeconds=10)`.

## Steps to Reproduce
1. Replay `lambda.durable-execution-callback-failure-flow`.
2. Compare it against `lambda.durable-execution-callback-success-flow`, which passes.
