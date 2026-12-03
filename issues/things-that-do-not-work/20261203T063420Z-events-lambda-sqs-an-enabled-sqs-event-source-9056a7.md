Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__lambda__sqs.cli-delete-event-source-mapping-stops-polling
Issue-Key: events__lambda__sqs.cli-delete-event-source-mapping-stops-polling|_drain_queue_for#23|Timeout|time.sleep(interval_s)
Issue-Commit: d8ecd10d30704d509013a9432e66d320a5428c3b

# events__lambda__sqs: an Enabled SQS event-source mapping still relays nothing to the function, so the CLI delete-event-source-mapping stops-polling check is killed at the 60 s cap with no verdict

> _Note: this issue was identified against the code base at commit `d8ecd10d30704d509013a9432e66d320a5428c3b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
Cause 1 of 1: an SQS event-source mapping that the emulator reports as State "Enabled" never relays a source-queue message to its function, so the scenario's positive control never completes and the whole check is cut off at the harness's 60 s cap before it can grade the post-delete behavior.

Related open issues that look similar but do not carry this check's replay key, so they do not cover it: 20261030T191609Z-events-lambda-sqs-an-enabled-sqs-event-source.md and 20261125T101001Z-events-lambda-sqs-an-enabled-sqs-event-source-13dbc6.md (both describe the same estate for this same check); the broader Lambda-side reports 20261027T180000Z-lambda-an-sqs-event-source-mapping-never-consumes-or-delivers.md and 20261130T011247Z-lambda-accepts-permission-event-source-mapping-and-event.md. Filing here because the suite still lists this check as an unowned failure.

AWS: recorded behavior only for the polling path — Smithy (services/service-com-amazonaws-lambda-awsgirapiservice/smithy-model/com-amazonaws-lambda-awsgirapiservice.json) models CreateEventSourceMapping (POST /2015-03-31/event-source-mappings, 202) and exposes State/LastProcessingResult/StateTransitionReason on EventSourceMappingConfiguration but does not describe the poller. What the recording shows: a mapping created over an SQS queue ARN with BatchSize 1 reaches State "Enabled" and then actually polls — a message sent to the source queue is delivered to the function as an `event` with `Records[0].body` equal to the message body within seconds, and the message is removed from the source queue. After DeleteEventSourceMapping the UUID is gone: GetEventSourceMapping and UpdateEventSourceMapping on it answer ResourceNotFoundException (modeled httpError 404) whose message is the fixed text "The resource you requested does not exist." (no variable part), and a message sent afterwards is never relayed and stays receivable on the source queue with the sink queue's ApproximateNumberOfMessages at "0".

Emulator: the check never reaches any of those assertions — the replay reports only `Check timed out after 60.0s`. Every step before the first unbounded wait is individually bounded (queue/role/function creation, the function_active_v2 waiter, and _wait_esm_enabled, which raises its own assertion if the mapping does not reach "Enabled"), and no such assertion was raised; the wait the check dies in is `_drain_queue_for(sink, ... marker1)` — the positive control that waits up to 60 s for the mapping to relay the first message. So the mapping reports "Enabled" and then never invokes the function: nothing ever lands on the sink queue.

Why: a client built on SQS→Lambda event-source mappings makes no progress at all against the emulator — a queue-driven worker reports a healthy Enabled mapping while its messages are never consumed, and no negative contract that depends on polling having been observed first (here: that DeleteEventSourceMapping stops polling, and that the deleted UUID is then refused 404 "The resource you requested does not exist.") can be exercised or trusted.

Fix: the Lambda event-source-mapping poller for SQS sources — the component that, once a mapping is in state Enabled, must receive from the source queue, synthesize the `Records` batch event, invoke the function, delete the consumed messages, and stop on DeleteEventSourceMapping — in the lambda service's event-source-mapping state/background machinery rather than in any single request handler. The Delete/Update not-found leg (404 ResourceNotFoundException, message "The resource you requested does not exist.") is only reachable once that poller exists.

Traces: events__lambda__sqs.cli-delete-event-source-mapping-stops-polling.

## Evidence
Check events__lambda__sqs.cli-delete-event-source-mapping-stops-polling, verdict mismatch.
Error detail: `Check timed out after 60.0s` (no assertion raised, so the check died inside a blocking wait, not on a comparison).

Scenario (from the replayed check source):
  1. create source + sink SQS queues, an execution role, and a relay function that forwards `event` to the sink queue
  2. `aws lambda create-event-source-mapping --function-name <fn> --event-source-arn <source queue arn> --batch-size 1`
  3. `_wait_esm_enabled(uuid)` — polls GetEventSourceMapping until State == "Enabled" (would raise "event source mapping never reached Enabled" otherwise; it did not raise)
  4. `aws sqs send-message --queue-url <source> --message-body <marker1>`
  5. `_drain_queue_for(sink, Records[0].body == marker1)` — up to 60 s

Expected (AWS): step 5 returns the relayed event (positive control passes, measured latency a few seconds), after which `delete-event-source-mapping` is issued and `UpdateEventSourceMapping(UUID=<deleted uuid>)` answers ResourceNotFoundException / HTTP 404 with Message exactly "The resource you requested does not exist.", the later marker is never relayed, the sink's ApproximateNumberOfMessages stays "0", and the later marker remains receivable on the source queue.
Actual (emulator): step 5 never observes anything on the sink queue; the 60 s harness cap kills the check, so the assertion at step 5 ("event source mapping never relayed the first message (positive control failed)") and every post-delete assertion go ungraded.

## Steps to Reproduce
1. Create two SQS queues (source, sink) and an execution role trusted by lambda.amazonaws.com with sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the source and sqs:SendMessage on the sink.
2. Create a python3.12 function whose handler sends `json.dumps(event)` to the sink queue; wait for it to become Active.
3. lambda create-event-source-mapping --function-name <fn> --event-source-arn <source queue arn> --batch-size 1, then poll get-event-source-mapping until State == "Enabled".
4. sqs send-message --queue-url <source> --message-body hello
5. Poll receive-message on the sink queue: nothing arrives (AWS delivers a message whose body parses to {"Records":[{... "body":"hello" ...}]} within seconds), and the message is never consumed from the source queue.
6. Consequently delete-event-source-mapping cannot be shown to stop polling, and update-event-source-mapping on the deleted UUID (expected 404 ResourceNotFoundException, "The resource you requested does not exist.") is never reached.
