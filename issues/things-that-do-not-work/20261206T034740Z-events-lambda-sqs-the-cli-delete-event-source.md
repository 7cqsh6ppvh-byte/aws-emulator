Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__lambda__sqs.cli-delete-event-source-mapping-stops-polling
Issue-Key: events__lambda__sqs.cli-delete-event-source-mapping-stops-polling|_drain_queue_for#23|Timeout|time.sleep(interval_s)
Issue-Commit: e854819b6d61ecfd629981ebacc420a88c022af7

# events__lambda__sqs: the CLI delete-event-source-mapping workflow reaches no verdict — the SQS event source mapping's positive control never relays, so the check is killed at its 60 s cap

> _Note: this issue was identified against the code base at commit `e854819b6d61ecfd629981ebacc420a88c022af7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
One cause. Cause 1 of 1: an Enabled SQS event source mapping created through the AWS CLI never relays its source queue's message to the function, so the check spends its whole budget in the positive control and never reaches the delete-then-not-found and stopped-polling assertions it exists to grade.

AWS:      Smithy (com.amazonaws.lambda#AWSGirApiService): CreateEventSourceMapping POST /2015-03-31/event-source-mappings, GetEventSourceMapping GET /2015-03-31/event-source-mappings/{UUID}, DeleteEventSourceMapping DELETE on the same URI, UpdateEventSourceMapping PUT on the same URI; UpdateEventSourceMapping and GetEventSourceMapping both model ResourceNotFoundException at httpError 404. On AWS a mapping created against an SQS queue ARN with BatchSize=1 reaches State "Enabled" and the service's own poller then receives from the queue and invokes the function with an SQS event (Records[0].body carrying the message body) — that delivery is the whole premise of the mapping. After DeleteEventSourceMapping the mapping stops being readable and a subsequent UpdateEventSourceMapping on the same UUID is refused 404 ResourceNotFoundException; the message text is recorded behavior only and the recording shows the fixed text "The resource you requested does not exist." with no variable part. Polling then ceases, so a message sent afterwards is never relayed and stays receivable on the source queue.
Emulator: the check reaches no verdict at all — it is killed by its own budget ("Error: Check timed out after 60.0s"). The first thing it waits on after the mapping reports Enabled is the positive control: it sends one message to the source queue and drains the sink queue for up to 60 s for the relayed SQS event. Nothing else in the check waits on the emulator before that point, so the budget is consumed there. Hypothesis (neither the model nor the recording states which call stalled, because the check was killed rather than failing an assertion): the mapping's poller never receives from the source queue and never invokes the relay function, which is the same symptom a large family of open issues in this corpus records for SQS event source mappings.
Why:      Every contract built on an SQS event source mapping is unobservable. A client that creates a mapping and waits for its function to be invoked waits forever, and the specific guarantees this check grades — that DeleteEventSourceMapping makes the UUID answer 404 with AWS's exact sentence, that polling actually stops, that an unrelayed message stays receivable on the source queue and the sink stays empty — are never exercised, so a regression in any of them would not be caught.
Fix:      The SQS event source mapping poller in the lambda service: the component that, for a mapping in state Enabled, receives from the source queue, builds the SQS event and invokes the target function, plus the mapping state machine that must stop that poller on DeleteEventSourceMapping and make the UUID answer 404 ResourceNotFoundException with the fixed text "The resource you requested does not exist."
Related, does not cover this: 20261025T022656Z-events-lambda-sqs-a-fifo-queue-event-source.md (same service heading, but scoped to FIFO queues and per-message-group ordering), 20261027T180000Z-lambda-an-sqs-event-source-mapping-never-consumes-or-delivers.md, 20261025T022656Z-lambda-s3-sqs-sqs-event-source-mappings-never.md and 20261201T132456Z-lambda-an-event-source-mapping-has-no-mid.md. None of them carries this check's replay key, and this check is the only one that grades the CLI delete-then-stop-polling path.
Traces:   events__lambda__sqs.cli-delete-event-source-mapping-stops-polling.

## Evidence
Failing check: [mismatch] events__lambda__sqs.cli-delete-event-source-mapping-stops-polling

Replay output:
  Error: Check timed out after 60.0s

No assertion fired: the check was killed, so the emulator never produced a graded response for the delete/not-found legs.

What the check does, in order, and where the budget goes:
1. Creates a source queue and a sink queue, an execution role, and a python3.12 relay function whose handler forwards the whole event to the sink queue.
2. `aws lambda create-event-source-mapping --function-name <fn> --event-source-arn <source queue arn> --batch-size 1`, then polls GetEventSourceMapping until State == "Enabled" (up to 90 s).
3. Positive control: sends one message to the source queue and drains the sink queue for up to 60 s for an event whose Records[0].body equals the marker. Its own assertion text is "event source mapping never relayed the first message (positive control failed)".
4. Only after that does it run `aws lambda delete-event-source-mapping`, wait for the UUID to answer 404, assert UpdateEventSourceMapping on the deleted UUID is refused ResourceNotFoundException with the message "The resource you requested does not exist.", hold the absence window, send a second message, and assert it is never relayed, the sink depth reads "0", and the message stays receivable on the source queue.

Steps 1-3 are the only emulator waits that precede the timeout, and step 3 is the only one whose wait is as long as the whole budget. Expected: the relayed SQS event appears on the sink queue and the check proceeds to the delete legs. Actual: the 60 s budget expires with no verdict.

The delete-path requirements this blocks, for when delivery works: UpdateEventSourceMapping on a deleted UUID must answer 404 ResourceNotFoundException whose message is exactly the fixed text "The resource you requested does not exist." (no variable part); GetEventSourceMapping on it must answer the same 404 continuously through the absence window; and no further message may be relayed.

## Steps to Reproduce
1. Create an SQS source queue and an SQS sink queue.
2. Create an execution role allowing sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the source queue and sqs:SendMessage on the sink queue, and a python3.12 function whose handler sends the whole event to the sink queue.
3. `aws lambda create-event-source-mapping --function-name <fn> --event-source-arn <source queue arn> --batch-size 1` and poll `aws lambda get-event-source-mapping --uuid <uuid>` until State is "Enabled".
4. Send one message to the source queue and receive from the sink queue. Expected: within seconds an SQS event arrives whose Records[0].body is the message body. Actual: nothing arrives; the caller waits until its budget expires.
5. With delivery fixed, continue: `aws lambda delete-event-source-mapping --uuid <uuid>`, then call UpdateEventSourceMapping on that UUID and confirm it is refused HTTP 404 ResourceNotFoundException with the message "The resource you requested does not exist.", that GetEventSourceMapping keeps answering the same 404, and that a message sent afterwards is never relayed and stays receivable on the source queue while the sink reports ApproximateNumberOfMessages "0".
