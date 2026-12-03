Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__lambda__sqs.cli-delete-event-source-mapping-stops-polling
Issue-Key: events__lambda__sqs.cli-delete-event-source-mapping-stops-polling|_drain_queue_for#23|Timeout|time.sleep(interval_s)
Issue-Commit: 1b15ed45ea880100160db0ec9667c41ff6960e0a

# events__lambda__sqs: an Enabled SQS event source mapping never relays its first message, so the delete-event-source-mapping-stops-polling check never reaches its post-delete legs

> _Note: this issue was identified against the code base at commit `1b15ed45ea880100160db0ec9667c41ff6960e0a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
1 cause (Cause 1 of 1).

Cause 1 of 1: an event source mapping created over an SQS queue reaches State="Enabled" but never polls the queue, so the function is never invoked and the positive-control message is never relayed to the sink queue. The check dies on that first leg and never exercises the behavior it is about (that after DeleteEventSourceMapping the mapping UUID is gone, a mutation on it is refused ResourceNotFoundException/404 with the message "The resource you requested does not exist.", no later message is relayed, and the later message stays receivable on the source queue).
Failing check: events__lambda__sqs.cli-delete-event-source-mapping-stops-polling

AWS: Smithy (lambda, services/service-com-amazonaws-lambda-awsgirapiservice): CreateEventSourceMapping / GetEventSourceMapping (GET /2015-03-31/event-source-mappings/{UUID}, 200) / DeleteEventSourceMapping (DELETE, 202) / UpdateEventSourceMapping (PUT, 202) share the EventSourceMappingConfiguration output carrying UUID, EventSourceArn, FunctionArn, BatchSize and State; UpdateEventSourceMapping and GetEventSourceMapping both model ResourceNotFoundException (errorKind client, httpError 404). Recorded behavior for the data plane: once GetEventSourceMapping reports State="Enabled" for an SQS source with BatchSize=1, Lambda polls the queue and invokes the function with an event whose Records[0].body is the message body, and the message is deleted from the source queue on a successful invoke; after DeleteEventSourceMapping the UUID stops existing, UpdateEventSourceMapping on it answers ResourceNotFoundException with message "The resource you requested does not exist." (fixed text — it carries no request value), and the queue is no longer polled, so a message sent afterwards stays receivable on the source queue and the sink stays at ApproximateNumberOfMessages 0.

Emulator: the mapping is created and reported Enabled, but nothing is ever relayed: the sink queue never receives a message whose Records[0].body is the first marker. The check's positive-control drain finds nothing and the run is killed at the harness ceiling — "Error: Check timed out after 60.0s" — with no assertion raised, so the delete leg, the refusal wording and the no-further-delivery/stays-receivable assertions are all unreached.

Why: a client that wires an SQS queue to a function through an event source mapping sees a healthy Enabled mapping and a queue that is never drained; the function never runs. Every queue-driven workload (worker fan-out, batch processing, DLQ redrive) silently does nothing, and because the control plane answers success there is no error to detect. It also makes the negative contract unobservable: nothing distinguishes "polling stopped because the mapping was deleted" from "polling never started".

Fix: the Lambda event source mapping poller for SQS sources (the ESM data-plane/state component that must poll an Enabled mapping's queue, invoke the mapped function with the SQS Records event, and delete consumed messages), plus the mapping-lifecycle state that must stop polling when the mapping is deleted.

Traces: events__lambda__sqs.cli-delete-event-source-mapping-stops-polling.

Related open issues that do NOT cover this check (the suite did not mark it owned): 20261025T022656Z-events-lambda-sqs-a-fifo-queue-event-source.md (same service heading, FIFO-queue mapping), 20261027T180000Z-lambda-an-sqs-event-source-mapping-never-consumes-or-delivers.md, 20261129T082445Z-lambda-s3-sqs-an-enabled-sqs-event-source--r2.md and 20261130T074948Z-lambda-sqs-stepfunctions-an-enabled-sqs-event-source--r2.md. This check adds the AWS-CLI-driven delete-stops-polling path.

## Evidence
Expected: after `aws lambda create-event-source-mapping --function-name <fn> --event-source-arn <source queue arn> --batch-size 1` and GetEventSourceMapping reporting State="Enabled", a message sent to the source queue is relayed — the sink queue receives a body that parses to an event with Records[0].body == the sent marker. Then `aws lambda delete-event-source-mapping --uuid <uuid>` makes the UUID not-found: GetEventSourceMapping/UpdateEventSourceMapping answer ResourceNotFoundException (HTTP 404) with Message exactly "The resource you requested does not exist."; a message sent after the delete is never relayed, the sink reports ApproximateNumberOfMessages "0", and ReceiveMessage on the source queue returns that message.

Actual: the first (positive-control) relay never happens — no message with Records[0].body == the first marker ever reaches the sink queue — so the check never advances past that leg and the harness reports "Error: Check timed out after 60.0s". The create-event-source-mapping call and the Enabled state are served; only the polling/invoke never occurs.

## Steps to Reproduce
1. Create two SQS queues (source, sink) and an IAM role trusting lambda.amazonaws.com with sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on source and sqs:SendMessage on sink.
2. Create a python3.12 function whose handler sends the received event to the sink queue; wait for it to be Active.
3. `aws lambda create-event-source-mapping --function-name <fn> --event-source-arn <source arn> --batch-size 1`; poll GetEventSourceMapping until State == "Enabled".
4. `aws sqs send-message --queue-url <source url> --message-body before-<x>` and poll the sink queue for an event with Records[0].body == "before-<x>": nothing arrives (expected: the relayed event).
5. (Unreached because of step 4) `aws lambda delete-event-source-mapping --uuid <uuid>`, then UpdateEventSourceMapping on that UUID and assert ResourceNotFoundException with Message "The resource you requested does not exist."; send a second message and assert it is not relayed, the sink depth is "0", and the message is still receivable on the source queue.

## Resolution

The cause as stated — an Enabled queue mapping that never polls, so the first message is never
relayed — does not reproduce on this code base. The whole sequence this report describes is served,
and in the configuration this report singles out: a role granted only the three queue reads on the
source and the one send on the sink (no logs grant at all), a `python3.12` relay created from a real
.zip deployment package with NO `Timeout` of its own, queues created with their default attributes,
and a mapping with `BatchSize` 1.

`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/queue_mapping_wired_by_hand.rs`
pins that wiring — built call by call through IAM's own `CreateRole`/`PutRolePolicy`/
`AttachRolePolicy`, Lambda's own `CreateFunction` and Amazon SQS's own `CreateQueue`, the way an
`aws` CLI sequence builds it — over rows that differ in how the role is granted, whether the
function states a `Timeout`, how large a batch is and how many messages wait: every message reaches
a running handler as a record of its batch (`body`, `eventSource`, `eventSourceARN`, `messageId`),
the processed messages leave the source queue, the delete answers `Deleting`,
`UpdateEventSourceMapping` on the deleted UUID answers HTTP 404 `ResourceNotFoundException` with
"The resource you requested does not exist.", `GetEventSourceMapping` comes to answer the same, and
the message sent afterwards is neither relayed over a quiet window nor taken off the source.
`core/router/tests/all/lambda_sqs_mapping_relay_on_a_started_emulator.rs` drives the same chain
against the BUILT BINARY over TLS with request authentication on.

CAVEAT, recorded rather than left implicit: the replay of
`events__lambda__sqs.cli-delete-event-source-mapping-stops-polling` still ends in
`Check timed out after 60.0s`, inside the check's own drain loop. No call of the sequence is refused
or answered wrongly, and the emulator's share of that budget is small: measured against the binary
started as a client starts it, the whole chain — start, both queues, the role and the function, the
mapping, its settle into `Enabled`, the send and the relayed envelope read back off the sink — takes
about 4.3 s, of which the first (cold) relay is about 2.1 s and a later one about 0.2 s, with each
call answered in about 50 ms on a connection opened for it alone. What is left of the 60 s is spent
in the check's own CLI-driven sequence rather than inside the emulator.
