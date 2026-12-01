Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers
Issue-Shape-Id: com.amazonaws.eventbridge#AWSEvents
Issue-Key: events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers|_drain#39|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=5)
Issue-Commit: 9aebd19bb28c84bc8dc4c1c171d000b515c63c54

# events: PutEvents does not enforce the modelled 10-entry cap on Entries, so an 11-entry request is not refused whole

> _Note: this issue was identified against the code base at commit `9aebd19bb28c84bc8dc4c1c171d000b515c63c54`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
Cause 1 of 1: PutEvents accepts a request carrying more than the modelled maximum of 10 entries instead of refusing the whole request with a ValidationException, so the over-limit arm of the entry-count check can never be satisfied and the check reaches no verdict inside its budget. Failing check: events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers.

AWS: Smithy (eventbridge): PutEventsRequest.Entries is required and targets PutEventsRequestEntryList with @length(min: 1, max: 10) — 'you can batch multiple event entries into one request'. A request of 11 entries is refused BEFORE anything is published, as a whole: HTTP 400, error code ValidationException, message '1 validation error detected: Value '[<entries>]' at 'entries' failed to satisfy constraint: Member must have length less than or equal to 10'. Fixed text of that message: "1 validation error detected: Value '[", "]' at 'entries' failed to satisfy constraint: Member must have length less than or equal to "; its variable parts are the rejected value — every entry of the request rendered, comma-separated, in the service's object-dump form PutEventsRequestEntry(time=…, source=…, resources=…, detailType=…, eventGroupId=…, detail=…, eventBusName=…, traceHeader=…, kmsKeyIdentifier=…, internalMetadata=…) with each member taken verbatim from the request and 'null' where the request omitted it — and the limit 10 taken from the model. Not one of the 11 entries is published, so no rule matches and no target (then or later) receives any of them; a request of exactly 10 is fully accepted (FailedEntryCount 0, one distinct non-empty EventId per entry) and all 10 are delivered.

Emulator: the request is not refused on its entry count. services/service-com-amazonaws-eventbridge-awsevents/src/ops/put_events.rs contains no ValidationException path at all, and its only notion of the modelled limit is MODELLED_MAX_ENTRIES (documented there as '`Entries` is modelled `length 1..10`'), used solely to size the delivery budget (DeliveryBudget::new -> Self::for_events(MODELLED_MAX_ENTRIES)) — never to reject an over-long Entries list. Replaying the check does not produce the refusal it asserts; the check instead burns its whole 60s budget and is killed (verdict mismatch, 'Check timed out after 60.0s').

Why: a client batching more than ten entries must learn so from a 400 ValidationException naming 'entries' and the limit, with NOTHING published. On the emulator that request is answered as if valid, so over-limit batches are silently published (or partially published) — the opposite of AWS's all-or-nothing refusal — and any SDK/retry logic keyed on ValidationException never runs, while consumers receive events AWS would never have accepted.

Fix: the PutEvents handler's request validation, ahead of authorization and publication — reject Entries whose length exceeds the modelled maximum with the ValidationException above and publish nothing, keeping the existing per-entry failure reporting (FailedEntryCount/Entries) for entry-level problems only. Context: open issue 20261127T115057Z-events-5-causes-putevents-accepts-an-over-deep.md records the same class of gap (PutEvents accepts an over-deep detail, PutRule accepts an over-long RoleArn) for other members and does not carry this check's replay key or the Entries length cap.

Traces: events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers (the over-limit refusal is asserted at check lines 19434-19441 of the report listing; grounding source: services/service-com-amazonaws-eventbridge-awsevents/src/ops/put_events.rs lines 1987-1989 and 2058-2066).

## Evidence
Check events.put-events-entries-over-ten-rejected-whole-and-exactly-ten-delivers — verdict: mismatch, 'Check timed out after 60.0s'; it never obtains the refusal it requires.

Expected (AWS, Smithy PutEventsRequest.Entries -> PutEventsRequestEntryList @length(1,10)):
  PutEvents with 11 entries -> HTTP 400
    Error.Code    = 'ValidationException'
    Error.Message = "1 validation error detected: Value '[PutEventsRequestEntry(time=null, source=<Source>, resources=null, detailType=<DetailType>, eventGroupId=null, detail=<Detail>, eventBusName=<EventBusName>, traceHeader=null, kmsKeyIdentifier=null, internalMetadata=null), …x11]' at 'entries' failed to satisfy constraint: Member must have length less than or equal to 10"
    and none of the 11 entries is published or delivered, then or late.
  PutEvents with exactly 10 entries -> 200, FailedEntryCount 0, 10 distinct non-empty EventIds, all 10 delivered to the rule's SQS target.

Actual (emulator): no entry-count refusal exists. put_events.rs has no ValidationException anywhere; the modelled cap appears only as:
  const MODELLED_MAX_ENTRIES: usize = 10;   // "`Entries` is modelled `length 1..10`"
used by DeliveryBudget::new() -> Self::for_events(MODELLED_MAX_ENTRIES) to size the delivery budget, not to validate the request.

## Steps to Reproduce
1. events:CreateEventBus a custom bus; events:PutRule on it with EventPattern {"source": ["<source>"]}, State=ENABLED; sqs:CreateQueue a queue, grant events.amazonaws.com sqs:SendMessage on it conditioned on the rule ARN, and events:PutTargets that queue (FailedEntryCount 0).
2. Publish one entry and confirm it reaches the queue (routing live).
3. events:PutEvents with 11 entries, each {EventBusName: <bus>, Source: <source>, DetailType: 'sim2real-entry-count', Detail: '{"m": "<marker-i>"}'}.
   Expected: HTTP 400 ValidationException '1 validation error detected: Value '[<the 11 rendered entries>]' at 'entries' failed to satisfy constraint: Member must have length less than or equal to 10', and no marker from the 11 ever appears on the queue.
   Emulator: the request is not refused on its entry count (no ValidationException exists in the PutEvents handler).
4. events:PutEvents with exactly 10 such entries: must be fully accepted (FailedEntryCount 0, 10 distinct EventIds) and all 10 markers must arrive on the queue.
5. Hold the queue open afterwards: no marker from the refused 11-entry request may arrive late.
