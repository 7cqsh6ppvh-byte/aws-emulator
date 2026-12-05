Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudtrail__eventbridgev2__events.create-event-bus-for-a-taken-name-is-rejected-and-recorded-with-its-error-code
Issue-Key: cloudtrail__eventbridgev2__events.create-event-bus-for-a-taken-name-is-rejected-and-recorded-with-its-error-code|run#27|AssertionError|assert set(seen) == wanted, (
Issue-Commit: d9ae1d961e990c81b555c1d20a368ca565fc6900

# cloudtrail__eventbridgev2__events: a refused classic (events.amazonaws.com) CreateEventBus is audited with its client-facing errorCode instead of AWS's UnknownError

> _Note: this issue was identified against the code base at commit `d9ae1d961e990c81b555c1d20a368ca565fc6900`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventBus

## Description
One cause.

Cause 1 of 1: CloudTrail's audit record for a REFUSED CreateEventBus call made against the classic EventBridge API (eventSource events.amazonaws.com) carries the wrong errorCode/errorMessage. Failing check: cloudtrail__eventbridgev2__events.create-event-bus-for-a-taken-name-is-rejected-and-recorded-with-its-error-code.

AWS: Smithy (com-amazonaws-eventbridge-awsevents) models CreateEventBus with the client error ResourceAlreadyExistsException (httpError 400), and that is indeed what the SDK caller receives on the classic API — the check's own client-side assertions on the refusal passed, i.e. the wire refusal is right: code ResourceAlreadyExistsException, message "Event bus <name> already exists." where "Event bus " / " already exists." is fixed text and <name> is the Name from the request. The CloudTrail record contents are NOT modelled in Smithy, so this is recorded behavior only: in real AWS, the classic EventBridge control plane does NOT propagate that modelled exception name into event history. It records the refused call with errorCode "UnknownError" and an errorMessage whose text contains "unknown error" (fixed text; no request-derived values), and with responseElements absent. The v2 bus API (eventSource eventsv2.amazonaws.com) does propagate the real code, recording errorCode "ResourceAlreadyExistsException" with an errorMessage containing "already exists". So for the same logical refusal on the two bus APIs AWS produces two different audit classifications, and the check grades exactly that pair.

Emulator: event history holds the four CreateEventBus records naming the bus, but the classic refusal is audited with the caller-facing code: observed set of (eventSource, errorCode) was {('events.amazonaws.com', 'ResourceAlreadyExistsException'), ('events.amazonaws.com', None), ('eventsv2.amazonaws.com', 'ResourceAlreadyExistsException'), ('eventsv2.amazonaws.com', None)}; AWS produces {('events.amazonaws.com', 'UnknownError'), ('events.amazonaws.com', None), ('eventsv2.amazonaws.com', 'ResourceAlreadyExistsException'), ('eventsv2.amazonaws.com', None)}. The emulator appears to copy the serialized wire error code straight into the audit record's errorCode for every service, with no per-service classification, so the classic/v2 distinction is lost. The errorMessage recorded for the classic refusal is correspondingly the bus-name message rather than AWS's "unknown error" text.

Why: a client that audits control-plane refusals — a detective control or a rule/metric filter keyed on errorCode — gets different buckets than in AWS. Anything selecting the classic EventBridge failure bucket by errorCode = "UnknownError" (as AWS emits) matches nothing in the emulator, and conversely a filter written against the emulator's ResourceAlreadyExistsException silently stops matching in AWS. Because the emulator makes the two bus APIs indistinguishable, a consumer cannot test the real-world need to normalize the classic API's opaque UnknownError back to a cause.

Fix: the CloudTrail record-emission path that classifies a failed call's errorCode/errorMessage from the handled error (the audit/record-building component that converts a service error into the event's errorCode, errorMessage and responseElements), plus the per-service classification it needs so the classic events.amazonaws.com source maps a client refusal to UnknownError + an "unknown error" message while eventsv2.amazonaws.com keeps the modelled exception name. responseElements must stay absent on the refused record (the emulator already satisfies that assertion, so do not regress it).

Traces: cloudtrail__eventbridgev2__events.create-event-bus-for-a-taken-name-is-rejected-and-recorded-with-its-error-code — assertion at check line 164, "CreateEventBus records by (source, errorCode) were [...'events.amazonaws.com', 'ResourceAlreadyExistsException'...], expected [...'events.amazonaws.com', 'UnknownError'...]".

No existing open issue covers this: the nearby open CloudTrail/EventBridge issues (20261129T075537Z-cloudtrail-dynamodb-events-sqs-the-cloudtrail-eventbridge-aws.md, 20261130T093801Z-cloudtrail-events-iam-sqs-the-global-iam-cloudtrail.md) are about CloudTrail→EventBridge fan-out delivery, not audit-record error classification.

## Evidence
Expected (AWS) set of CreateEventBus event-history records naming the bus, keyed (eventSource, errorCode):
  ('events.amazonaws.com', None)                        -- accepted classic create
  ('events.amazonaws.com', 'UnknownError')              -- refused classic create, errorMessage contains "unknown error", responseElements absent
  ('eventsv2.amazonaws.com', None)                      -- accepted v2 create
  ('eventsv2.amazonaws.com', 'ResourceAlreadyExistsException') -- refused v2 create, errorMessage contains "already exists", responseElements absent

Actual (emulator):
  ('events.amazonaws.com', None)
  ('events.amazonaws.com', 'ResourceAlreadyExistsException')   <-- diverges: AWS records UnknownError here
  ('eventsv2.amazonaws.com', None)
  ('eventsv2.amazonaws.com', 'ResourceAlreadyExistsException')

Raw assertion from the replay:
  AssertionError: CreateEventBus records by (source, errorCode) were ["('events.amazonaws.com', 'ResourceAlreadyExistsException')", "('events.amazonaws.com', None)", "('eventsv2.amazonaws.com', 'ResourceAlreadyExistsException')", "('eventsv2.amazonaws.com', None)"], expected ["('events.amazonaws.com', 'UnknownError')", "('events.amazonaws.com', None)", "('eventsv2.amazonaws.com', 'ResourceAlreadyExistsException')", "('eventsv2.amazonaws.com', None)"]

The client-facing refusals both matched AWS and are not part of this defect: classic -> ResourceAlreadyExistsException / "Event bus <name> already exists."; v2 -> ResourceAlreadyExistsException / "Resource already exists". Only the audited errorCode/errorMessage of the classic refusal diverges.

## Steps to Reproduce
1. Pick a fresh bus name N.
2. events.CreateEventBus(Name=N)                -> 200, EventBusArn
3. eventbridgev2.CreateEventBus(Name=N)         -> 200, EventBusArn; poll DescribeEventBus until State == ACTIVE
4. events.CreateEventBus(Name=N) again          -> 400 ResourceAlreadyExistsException, "Event bus N already exists." (matches AWS)
5. eventbridgev2.CreateEventBus(Name=N) again   -> 400 ResourceAlreadyExistsException, "Resource already exists" (matches AWS)
6. cloudtrail.LookupEvents(LookupAttributes=[{EventName: CreateEventBus}], StartTime=just before step 2), paginated; parse CloudTrailEvent JSON and keep records whose requestParameters.name == N; key them by (eventSource, errorCode).
7. Observe the record for eventSource events.amazonaws.com with an errorCode: the emulator reports errorCode "ResourceAlreadyExistsException" with the bus-name message. AWS reports errorCode "UnknownError" with an errorMessage containing "unknown error" (and no responseElements). The eventsv2.amazonaws.com refused record should stay ResourceAlreadyExistsException.
