Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__lambda__sqs.ddb-stream-esm-filter-criteria-insert-only-not-invoked dynamodb__lambda__sqs.queue-policy-deny-suppresses-esm-delivery
Issue-Key: dynamodb__lambda__sqs.ddb-stream-esm-filter-criteria-insert-only-not-invoked|_collect#19|Timeout|resp = sqs.receive_message(
Issue-Key: dynamodb__lambda__sqs.queue-policy-deny-suppresses-esm-delivery|_assert_absent_for#30|Timeout|time.sleep(interval_s)
Issue-Commit: 564800c116fe087f7a6dae9fc20c1a83c204468d

# dynamodb__lambda__sqs: 2 causes — neither a DynamoDB-Streams nor an SQS event source mapping ever delivers a record, so the INSERT-only filter and queue-policy-deny differentials never reach a verdict

> _Note: this issue was identified against the code base at commit `564800c116fe087f7a6dae9fc20c1a83c204468d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
Two net-new causes: in both checks the mapping is created successfully and reports its enabled state, but no record is ever handed to the function, so each check is killed at the suite's 60 s cap at the point where it waits for the delivery that its whole differential is measured against.

Cause 1 of 2: a DynamoDB-Streams event source mapping reading from TRIM_HORIZON delivers no record at all, so FilterCriteria selection is unobservable.
AWS: Smithy (service-com-amazonaws-lambda-awsgirapiservice): CreateEventSourceMapping takes EventSourceArn, FunctionName, StartingPosition and FilterCriteria; a TRIM_HORIZON mapping on a NEW_AND_OLD_IMAGES stream reads the shard from its start. With FilterCriteria scoping eventName to INSERT, the function is invoked for the INSERT record and never for the MODIFY record — and because the INSERT for row-1 is written after the MODIFY and still arrives, the shard is demonstrably read PAST the filtered-out record. Record contents are the stream's own values, not fixed text.
Emulator: both rows are written before the mapping is created, the mapping is created and the check polls for the INSERT record's arrival; nothing is delivered and the check is killed at the 60 s cap. The negative half (no invoke for MODIFY) is therefore worthless: an absence measured against a pipeline that never delivers proves nothing.
Why: a client that builds change-data-capture on DynamoDB Streams + Lambda gets a mapping that reports healthy and processes nothing; the filter semantics it depends on (and any over-delivery through the filter) cannot be relied on at all.
Fix: the Lambda event-source-mapping poller for DynamoDB-Streams sources in the lambda service (its shard reader, and the FilterCriteria evaluation it applies to each record before invoking).
Traces: dynamodb__lambda__sqs.ddb-stream-esm-filter-criteria-insert-only-not-invoked.

Cause 2 of 2: an SQS event source mapping never delivers a queued message, so the queue-policy-Deny suppression differential is ungradable.
AWS: Smithy: CreateEventSourceMapping with an SQS EventSourceArn plus an execution role holding sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes yields a mapping that consumes the queue and invokes the function per batch. The check's requirement is the differential: an explicit Deny of sqs:ReceiveMessage with Principal "*" in the queue policy silently stops a working mapping (the message stays queued and the mapping still reports Enabled), a Deny aimed at the execution role does not, and removing the policy delivers that same message.
Emulator: the baseline delivery — the one that has to work before any Deny means anything — never happens: the check is killed at the 60 s cap while waiting for the function's first write, so no leg of the differential is reached.
Why: both the positive consumption and the authorization-driven suppression are unobservable; a client relying on SQS-triggered Lambda sees a mapping created and Enabled while messages pile up untouched, and cannot tell a policy denial from a broken poller.
Fix: the Lambda event-source-mapping poller for SQS sources in the lambda service — it must receive from the queue, invoke the function and delete on success, and must consult the queue's resource policy when receiving.
Traces: dynamodb__lambda__sqs.queue-policy-deny-suppresses-esm-delivery.

Related open issues, none of which carries either check: 20261026T090231Z-dynamodb-lambda-a-dynamodb-streams-event-source-mapping.md (DDB-Streams mapping with MaximumRecordAgeInSeconds never delivers), 20261026T094219Z-dynamodb-lambda-sqs-an-sqs-event-source-mapping.md and 20261029T065950Z-dynamodb-lambda-sqs-an-sqs-event-source-mapping-01e4ea.md (SQS mapping never invokes).

## Evidence
Suite report, ### dynamodb__lambda__sqs (8/13, 5 failed):

[mismatch] dynamodb__lambda__sqs.ddb-stream-esm-filter-criteria-insert-only-not-invoked
Error: Check timed out after 60.0s
Check intent (docstring): "A stream mapping filtered to eventName INSERT never invokes the function for the MODIFY record, while the INSERT for row-1 does; both are written before the mapping reads from TRIM_HORIZON, so the INSERT's arrival shows the shard was read past the MODIFY." Table created with StreamSpecification {StreamEnabled: true, StreamViewType: NEW_AND_OLD_IMAGES}. Expected: the INSERT record arrives. Actual: nothing arrives before the cap.

[mismatch] dynamodb__lambda__sqs.queue-policy-deny-suppresses-esm-delivery
Error: Check timed out after 60.0s
Check intent (docstring): "An explicit Deny of sqs:ReceiveMessage with Principal \"*\" in the queue policy silently stops a working event source mapping (message stays queued, mapping still Enabled), a Deny aimed at the execution role does not, and removing the policy delivers that same message." The execution role is granted sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the queue and dynamodb:PutItem on the table; the handler writes each record's body and eventSourceARN to DynamoDB. Expected: the baseline message is delivered and recorded. Actual: no delivery; the check never reaches the Deny legs.

## Steps to Reproduce
Cause 1: create a table with StreamSpecification {StreamEnabled: true, StreamViewType: NEW_AND_OLD_IMAGES}; PutItem row-0, UpdateItem row-0 (MODIFY), PutItem row-1 (INSERT); create a Lambda and CreateEventSourceMapping(EventSourceArn=<stream arn>, StartingPosition=TRIM_HORIZON, FilterCriteria={"Filters":[{"Pattern":"{\"eventName\":[\"INSERT\"]}"}]}); poll the function's output. AWS delivers the INSERT records and never the MODIFY; the emulator delivers nothing.
Cause 2: create a queue and a table; create a Lambda whose role has sqs:ReceiveMessage/DeleteMessage/GetQueueAttributes on the queue and dynamodb:PutItem on the table; CreateEventSourceMapping(EventSourceArn=<queue arn>, FunctionName=<fn>, BatchSize=1); SendMessage and poll the table for the handler's write. AWS records the message; the emulator records nothing and the mapping still reports Enabled.

## Resolution
Neither cause as REPORTED is present: both kinds of mapping DO deliver, driven through the recorded
wiring and observed where a client observes it.

Cause 1 — a table created with `StreamSpecification {StreamEnabled: true, StreamViewType:
NEW_AND_OLD_IMAGES}`, a least-privilege execution role granting the four stream reads on the stream
ARN and the one send on the sink, a `python3.12` function created from a `.zip`, the three writes
(PutItem row-0, UpdateItem row-0, PutItem row-1) made BEFORE the mapping exists, and
`CreateEventSourceMapping(StartingPosition=TRIM_HORIZON, BatchSize=10,
MaximumBatchingWindowInSeconds=1, FilterCriteria=[{"eventName":["INSERT"]}])`: the table reports
`ACTIVE` with a `LatestStreamArn`, the mapping settles into `Enabled`, the shard is read from the
horizon, BOTH inserts reach the handler — including the one written AFTER the filtered-out `MODIFY`,
which is what shows the position advanced past it — the `MODIFY` never does, the mapping reports
`Enabled` with `OK`, and the sink is quiet afterwards.

Cause 2 — the whole queue-policy differential is served and already pinned on the STARTED binary by
`core/router/tests/all/sqs_queue_policy_deny_suppresses_its_lambda_esm_on_a_started_emulator.rs`
(baseline delivery; a `Deny` naming the execution role alone that does not suppress; a `Principal:
"*"` `Deny` that silently does, with the message still queued and the mapping still `Enabled`; the
caller's own `ReceiveMessage` refused 403/`AccessDenied`; and the release once the attribute is
cleared).

Added here: `services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/queue_and_stream_mappings_deliver_side_by_side.rs`,
which pins the two KINDS of poller running side by side on one store — the shape this report
describes, where neither a stream mapping nor a queue mapping is said to deliver — each delivering
every record of its own source and taking nothing out of the other's.

Residual, not an emulator divergence: the recorded checks' own WALL CLOCK. The emulator's whole
contribution to either scenario is seconds (about 3.0 s for the table to reach `ACTIVE`, 0.5 s for
the function to reach `Active`, 0.5 s for the mapping to settle, about 2 s for the first delivery
including the handler's cold start and well under a second for each delivery after it); the new
suite drives three complete side-by-side scenarios in about 40 s. Both checks are killed inside a
watch that FOLLOWS a delivery — cause 1 inside `sqs.receive_message` (`_collect#19`), long-polling a
sink it has already drained, and cause 2 inside `_assert_absent_for#30`, the quiet window that alone
runs for more than 30 s of the 60 s cap and which it reaches only after the legs before it
converged — so neither `Timeout` key is evidence that a record is undelivered.
