Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers
Issue-Shape-Id: com.amazonaws.eventbridge#AWSEvents
Issue-Key: events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers|_drain#39|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 576b7533b0d18a75f0743451295611907703a047

# events: the 11-entry PutEvents refusal / 10-entry delivery check reaches no verdict — the Entries length cap and the fan-out of a full batch are never observed (1 cause)

> _Note: this issue was identified against the code base at commit `576b7533b0d18a75f0743451295611907703a047`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
Cause 1 of 1: a PutEvents request carrying more than the modelled maximum number of entries, and the positive control of a maximum-sized request, are never graded — the replay reports only that the check ran out of its 60s budget.

AWS: Smithy (com-amazonaws-eventbridge-awsevents): PutEventsRequest.Entries -> PutEventsRequestEntryList is @required with @length(min: 1, max: 10). A request of 11 entries is therefore refused WHOLE at the request boundary — HTTP 400, error code `ValidationException` — and NOT ONE of the 11 entries is published, so no rule on the bus sees any of them. The message is AWS's standard constraint report for a list member; its FIXED text is `1 validation error detected: Value '[` ... `]' at 'entries' failed to satisfy constraint: Member must have length less than or equal to 10`, and its VARIABLE part is the rejected list echoed back, one `PutEventsRequestEntry(time=null, source=<Source>, resources=null, detailType=<DetailType>, eventGroupId=null, detail=<Detail>, eventBusName=<EventBusName>, traceHeader=null, kmsKeyIdentifier=null, internalMetadata=null)` per entry in request order, joined with `, ` — every value in it comes from the request, none from a recording. The positive control is the complementary requirement: a request of exactly 10 entries is accepted with `FailedEntryCount` 0, 10 result entries each carrying its own non-empty, distinct `EventId`, and each of the 10 events is delivered to the target of the matching enabled rule.

Emulator: the check produces no verdict at all. The only outcome the replay reports for it is `Check timed out after 60.0s`; neither the over-limit refusal (code, status and message) nor the 10-entry acceptance and fan-out was observed, so the emulator's answer on this operation is unknown rather than merely wrong. Hypothesis: the request-level `Entries` length rejection and/or the rule->SQS-target delivery of a full 10-entry batch does not settle promptly enough for the check's bounded absence/arrival windows to close.

Why: a client that batches events cannot tell whether an over-limit batch was refused whole or partially published. If the cap is not enforced at the request boundary, some entries of an over-limit batch are published while the caller sees an error and retries, duplicating events; if a maximum-sized batch is not fully delivered, the caller silently loses events it was told were accepted (FailedEntryCount 0).

Fix: the PutEvents handler's request validation and its delivery path — services/service-com-amazonaws-eventbridge-awsevents/src/ops/put_events.rs — must enforce the modelled `Entries` @length(max: 10) before any entry is published, answer 400 `ValidationException` with the message above, and deliver every entry of an accepted batch to each matched rule's targets within the batch's normal delivery latency.

Traces: events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers (this check is NOT covered by the open issue 20261127T115057Z-events-5-causes-putevents-accepts-an-over-deep.md, which carries other PutEvents/PutTargets validation causes and not this replay key).

## Evidence
Expected: PutEvents with 11 entries -> HTTP 400 `ValidationException`, message `1 validation error detected: Value '[<entries echoed as PutEventsRequestEntry(...) each, joined by ", ">]' at 'entries' failed to satisfy constraint: Member must have length less than or equal to 10`, and no entry of that request reaching the rule's target; PutEvents with exactly 10 entries -> FailedEntryCount 0, 10 entries each with a distinct non-empty EventId, all 10 arriving at the rule's SQS target.
Actual: no response was graded — the replay reports `[mismatch] events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers / Error: Check timed out after 60.0s`, i.e. the check reached neither the refusal assertion nor the delivery assertion inside its budget.

## Steps to Reproduce
1. CreateEventBus; PutRule on that bus with EventPattern {"source":[<source>]}, State ENABLED; create an SQS queue, grant events.amazonaws.com sqs:SendMessage for the rule ARN, PutTargets the queue.
2. Confirm routing is live by publishing one event and receiving it from the queue.
3. PutEvents with 11 entries, all on that bus with that source -> expect HTTP 400 ValidationException with the entries-length message, and expect no message for any of the 11 markers on the queue.
4. PutEvents with exactly 10 such entries -> expect FailedEntryCount 0, 10 distinct EventIds, and all 10 markers received from the queue.
5. Replay check events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers.
