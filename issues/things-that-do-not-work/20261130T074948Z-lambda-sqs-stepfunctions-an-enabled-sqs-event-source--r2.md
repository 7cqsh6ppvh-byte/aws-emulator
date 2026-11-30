Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sqs__stepfunctions.sqs-esm-mismatched-queue-arn-not-triggered-negative
Issue-Key: lambda__sqs__stepfunctions.sqs-esm-mismatched-queue-arn-not-triggered-negative|run#11|Timeout|resp = sqs.receive_message(QueueUrl=results["url"], MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 212eb89b7c725b44aecf17f62eb0d5a6902753e3

# lambda__sqs__stepfunctions: an Enabled SQS event source mapping never invokes its function, so the mismatched-queue negative check never reaches its positive control (1 cause)

> _Note: this issue was identified against the code base at commit `212eb89b7c725b44aecf17f62eb0d5a6902753e3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
Cause 1 of 1: an SQS event source mapping that CreateEventSourceMapping/GetEventSourceMapping report as State 'Enabled' never polls its mapped queue and never invokes the mapped function, so no SQS-sourced invocation is ever observable. Failing check: lambda__sqs__stepfunctions.sqs-esm-mismatched-queue-arn-not-triggered-negative.

AWS: Smithy (service-com-amazonaws-lambda-awsgirapiservice): CreateEventSourceMapping POST /2015-03-31/event-source-mappings -> 202, output EventSourceMappingConfiguration with UUID, EventSourceArn, FunctionArn, State, StateTransitionReason, LastProcessingResult; GetEventSourceMapping GET /2015-03-31/event-source-mappings/{UUID} -> 200 with the same shape. The delivery semantics themselves are not modelled — recorded behavior only: on real AWS, once the mapping for queue B reports State 'Enabled', the Lambda poller reads messages from queue B and invokes the function synchronously with an event whose Records[] carries each message's body, and the message is deleted from queue B when the batch succeeds; a message sent to an unrelated queue A, which no mapping names, is never delivered to that function and stays in queue A (GetQueueAttributes ApproximateNumberOfMessages stays at 1). Both halves of that contract are observable within tens of seconds.

Emulator: the check creates two SQS queues (one wired to the mapping, one not), a results queue, a role, a python3.12 function and an ESM on the wired queue; the mapping is reported as Enabled, so the negative half (nothing delivered for the unwired queue) is vacuously satisfied, but the positive control — a message sent to the WIRED queue must be delivered to the function, which forwards it to the results queue — never produces anything. The check therefore polls ReceiveMessage on the results queue until the harness kills it: 'Error: Check timed out after 60.0s', with no AWS assertion ever reaching a verdict.

Why: a client cannot distinguish 'the mapping is correctly scoped to its own queue' from 'event source mappings never deliver at all'. Every SQS-triggered workload (fan-out workers, batch consumers, Step Functions-driven pipelines that hand work to a queue-backed function) silently does nothing against the emulator while the control-plane calls all report success, and negative delivery tests pass for the wrong reason.

Fix: the Lambda event source mapping poller — the component that, for a mapping in State 'Enabled' with an SQS EventSourceArn, drives SQS ReceiveMessage against exactly that queue, batches up to BatchSize records into a Records[] event, invokes the mapped function, and deletes the batch on success (and leaves messages of queues no mapping names untouched). It must also keep GetEventSourceMapping's State/LastProcessingResult honest about whether polling is actually happening.

Traces: lambda__sqs__stepfunctions.sqs-esm-mismatched-queue-arn-not-triggered-negative.

Note: several open issues describe the same symptom in other service combinations and do NOT cover this check (the replay report marks it neither ALREADY FILED nor OWNED): 20261024T102105Z-kms-lambda-sqs-lambda-event-source-mappings-never-deliver-sqs-messages.md, 20261125T165255Z-lambda-sqs-the-sqs-event-source-mapping-filtercriteria.md, 20261129T082445Z-dynamodb-lambda-sqs-2-causes-neither-a-dynamodb.md, 20261129T195806Z-events-lambda-sqs-an-sqs-event-source-mapping--r5.md. If the poller is fixed once, re-replay this check's id to confirm.

## Evidence
Expected (real AWS): after _create_esm(wired_queue) reports State 'Enabled', SendMessage to the UNWIRED queue produces no invocation and GetQueueAttributes(ApproximateNumberOfMessages) on that queue stays '1'; then SendMessage('should-be-consumed') to the WIRED queue is delivered to the function, which SendMessages {"body": "should-be-consumed"} to the results queue, so ReceiveMessage on the results queue returns that body.

Actual (emulator): the control-plane calls succeed and the mapping reaches State 'Enabled', but no invocation ever happens for the wired queue either; the results queue stays empty and the check is killed by the harness — 'Error: Check timed out after 60.0s' (verdict: mismatch). No assertion on the delivered body is ever reached, i.e. the positive control 'mapping never invoked lambda for its own wired queue' is the condition that is actually violated.

## Steps to Reproduce
1. sqs:CreateQueue three queues: A (unwired), B (wired), R (results).
2. iam:CreateRole for lambda.amazonaws.com and attach AWSLambdaSQSQueueExecutionRole + AmazonSQSFullAccess.
3. lambda:CreateFunction (python3.12) whose handler forwards each event Records[].body to R via sqs:SendMessage; wait for Configuration.State == 'Active'.
4. lambda:CreateEventSourceMapping(EventSourceArn=arn of B, FunctionName=fn, BatchSize=10); poll GetEventSourceMapping until State is 'Enabled'.
5. sqs:SendMessage to A -> expect no invocation and A's ApproximateNumberOfMessages == 1 (holds).
6. sqs:SendMessage('should-be-consumed') to B, then poll sqs:ReceiveMessage on R -> real AWS returns {"body":"should-be-consumed"} within seconds; the emulator returns nothing and the check runs out its time budget (timeout after 60.0s).
