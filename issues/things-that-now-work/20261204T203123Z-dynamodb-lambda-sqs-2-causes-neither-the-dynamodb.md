Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__lambda__sqs.ddb-stream-esm-filter-criteria-insert-only-not-invoked dynamodb__lambda__sqs.queue-policy-deny-suppresses-esm-delivery
Issue-Key: dynamodb__lambda__sqs.ddb-stream-esm-filter-criteria-insert-only-not-invoked|_collect#19|Timeout|resp = sqs.receive_message(
Issue-Key: dynamodb__lambda__sqs.queue-policy-deny-suppresses-esm-delivery|_assert_absent_for#30|Timeout|time.sleep(interval_s)
Issue-Commit: f5c9921c7c34073d7cbcc8e505dbb93f9897ab19

# dynamodb__lambda__sqs: 2 causes — neither the DynamoDB-stream FilterCriteria negative nor the queue-policy-Deny ESM-suppression scenario reaches a verdict; both are cut off at the 60 s budget inside their delivery controls

> _Note: this issue was identified against the code base at commit `f5c9921c7c34073d7cbcc8e505dbb93f9897ab19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEventSourceMapping

## Description
TWO root causes (Cause 1 of 2, Cause 2 of 2) in one service, grounded in the two failing behavioral checks under the suite heading `### dynamodb__lambda__sqs` that the report marks neither "ALREADY FILED" nor "OWNED by" (the three other failures under that heading are OWNED by 20261109T172142Z-dynamodb-lambda-sqs-dynamodb-stream-records-never-reach-net-java-or.md and are skipped). A fixer must close BOTH causes and re-replay both check ids.

PER-SERVICE BOOTSTRAP GATE: get_bootstrap_status() reports `pending: []` — nothing is pending — and every crate behind this heading (services/service-com-amazonaws-dynamodb-dynamodb-20120810, services/service-com-amazonaws-lambda-awsgirapiservice, services/service-com-amazonaws-sqs-amazonsqs) is in the bootstrapped set and answering (CreateTable, DescribeTable, CreateFunction, CreateEventSourceMapping, GetEventSourceMapping, CreateQueue, SetQueueAttributes and SendMessage were all served in these checks). Composite headings never join the gate's crate tokens by exact equality, so the heading was resolved to its component crates, all bootstrapped. Filed as fidelity findings.

HONEST SCOPE: both checks end with `Error: Check timed out after 60.0s` — the harness budget ended with no assertion graded, so what is grounded here is that neither contract is observable against this emulator, not a specific wrong value. Both checks are built so that a POSITIVE control (an actual delivery) must be observed before their negative leg means anything, and it is inside those controls that the run is cut off. Related open issues describe the same family under OTHER headings and do not carry these check ids: 20261026T094219Z, 20261029T065950Z and 20261028T230054Z (dynamodb__lambda__sqs SQS-ESM delivery), 20261130T221842Z-lambda-sqs-the-sqs-event-source-mapping-filtercriteria--r2.md (the lambda__sqs FilterCriteria negative).

=== Cause 1 of 2: a DynamoDB-stream event source mapping filtered to eventName=INSERT never delivers its control record ===
Failing check id: dynamodb__lambda__sqs.ddb-stream-esm-filter-criteria-insert-only-not-invoked.
AWS:      Smithy (com.amazonaws.lambda) — CreateEventSourceMapping (POST /2015-03-31/event-source-mappings, 202) takes EventSourceArn, FunctionName, StartingPosition (EventSourcePosition enum) and FilterCriteria whose Filters is a FilterList, and GetEventSourceMapping reports State. Recorded behavior: a mapping over a table's LatestStreamArn with StartingPosition TRIM_HORIZON reaches State "Enabled" and then reads the shard from its start, invoking the function for records that match FilterCriteria and dropping the rest without invoking; with FilterCriteria {"eventName": ["INSERT"]}, the INSERT record written before the mapping existed IS delivered (its arrival proves the shard was read past the earlier MODIFY) and the MODIFY record is NEVER delivered. The handler's forwarded record carries eventName and dynamodb.Keys for the written row.
Emulator: the check is cut off at 60 s with no assertion graded. Its first graded step is the control — wait (up to 180 s) for a forwarded record whose eventName is "INSERT" — so the budget ended with no INSERT record ever forwarded; the MODIFY-must-not-appear leg (a further watched window) was never reached. Hypothesis (neither the model nor the recording states it): the DynamoDB-stream poller behind a Lambda event source mapping does not read the stream and invoke the function, so neither the filter's pass nor its block is observable.
Why:      stream-triggered Lambda is the canonical DynamoDB integration, and FilterCriteria is what keeps a consumer from being invoked for every row change. A client gets no invocation and no error — the mapping reports Enabled while nothing flows — so both the delivery contract and the filtering contract are untestable, and a filter that silently passes everything would be indistinguishable from this.
Fix:      the DynamoDB-stream event-source poller in the lambda crate (its shard reader, StartingPosition handling and FilterCriteria evaluation) together with the stream the dynamodb crate publishes for a table created with StreamSpecification NEW_AND_OLD_IMAGES.

=== Cause 2 of 2: the queue-policy-Deny / ESM-suppression differential reaches no verdict ===
Failing check id: dynamodb__lambda__sqs.queue-policy-deny-suppresses-esm-delivery.
AWS:      Smithy models the calls, not the gating, so this is recorded behavior: an SQS event source mapping that has reached State "Enabled" delivers a queued message to the function (which writes a row naming the resolved event source ARN); a queue Policy whose explicit Deny of sqs:ReceiveMessage names the function's EXECUTION ROLE does NOT stop delivery (the poller's receive is not authorized as that role), while the same Deny with Principal "*" DOES silently suppress it — the message stays in the queue, the mapping still reports Enabled, and this caller's own ReceiveMessage is refused AccessDenied; removing the policy then delivers that same message.
Emulator: the check is cut off at 60 s with no assertion graded. Its graded steps begin with the positive control — the mapping reaching Enabled (up to 180 s) and the first message being delivered to the function (up to 180 s) — so the run ended before any delivery was observed; the AccessDenied refusal text, the suppression window, the queue-depth check and the restore leg were never reached. Hypothesis: the SQS event-source poller does not deliver, so the authorization differential that this check exists to pin cannot be graded at all.
Why:      a client cannot tell whether its queue policy is what stopped a consumer, which is the single most common cause of a silently idle SQS-triggered function; and because nothing is ever delivered, an emulator that ignored queue policies entirely would pass the negative leg vacuously.
Fix:      the SQS event-source poller in the lambda crate (receive/delete and invoke on an Enabled mapping) and the queue-policy authorization the sqs crate applies to that poller's ReceiveMessage, including the distinction between a Deny naming the execution role and a Deny with Principal "*".

Traces:   the two check ids in trace_ids. Table, queue, role and function names and the account id are per-run values.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout (emulator serving; bootstrap_signal false — 1739/1931 passed, 90.1%). Per-service line: `dynamodb__lambda__sqs 8/13 (62%) 5 failed`; three of the five are OWNED by 20261109T172142Z and skipped.

#### [mismatch] dynamodb__lambda__sqs.ddb-stream-esm-filter-criteria-insert-only-not-invoked
  Error: Check timed out after 60.0s
Expected: CreateTable with StreamSpecification {StreamEnabled: true, StreamViewType: NEW_AND_OLD_IMAGES} reaches ACTIVE with a LatestStreamArn; CreateEventSourceMapping(EventSourceArn=<that stream>, StartingPosition=TRIM_HORIZON, FilterCriteria={"Filters":[{"Pattern":"{\"eventName\":[\"INSERT\"]}"}]}) reaches State "Enabled"; the function is invoked for the INSERT record of row-1 and forwards {"eventName":"INSERT","pk":"row-1"} to the output queue, and is NEVER invoked for the MODIFY record (no forwarded body with eventName "MODIFY" within the watched window).
Actual: no forwarded record of any kind is seen; the run is cut off at the 60 s budget inside the INSERT control wait, so neither the pass nor the block of the filter is graded.

#### [mismatch] dynamodb__lambda__sqs.queue-policy-deny-suppresses-esm-delivery
  Error: Check timed out after 60.0s
Expected: the mapping reaches State "Enabled"; a sent message is delivered and the handler's row carries source = the queue ARN; with a queue Policy whose Deny of sqs:ReceiveMessage names the execution role ARN, a further message is STILL delivered; with the same Deny under Principal "*", this caller's ReceiveMessage is refused AccessDenied, the next message is NOT delivered for a whole watched window, the queue still reports depth >= 1 and GetEventSourceMapping still reports Enabled; deleting the policy delivers that same message.
Actual: the run is cut off at the 60 s budget inside the Enabled / first-delivery controls; no delivery, no refusal code or message and no suppression window were ever observed.

## Steps to Reproduce
1. git_clone the repo, then run_behavioral_suite (it builds and boots the emulator).
2. Re-replay both check ids in trace_ids with enough wall clock that the 60 s per-check cut-off is not what ends the run (each check's own controls allow up to 180 s per stage and its negative windows are 60-120 s wide).
3. Cause 1 directly: dynamodb:CreateTable (key pk:S, PAY_PER_REQUEST, StreamSpecification NEW_AND_OLD_IMAGES), wait for ACTIVE and read LatestStreamArn; PutItem row-1 then UpdateItem/PutItem the same row (an INSERT then a MODIFY); lambda:CreateFunction with a handler that forwards {eventName, dynamodb.Keys.pk} to an SQS queue; lambda:CreateEventSourceMapping(EventSourceArn=<stream>, StartingPosition=TRIM_HORIZON, FilterCriteria Filters=[{"Pattern": "{\"eventName\":[\"INSERT\"]}"}]); poll GetEventSourceMapping for State "Enabled"; then drain the output queue.
   Expected: exactly the INSERT record arrives (eventName INSERT, pk row-1) and no MODIFY record ever does.
   Actual: nothing arrives.
4. Cause 2 directly: sqs:CreateQueue; dynamodb:CreateTable for the handler's output; lambda:CreateFunction whose role may ReceiveMessage/DeleteMessage/GetQueueAttributes on the queue; lambda:CreateEventSourceMapping on the queue; poll for State "Enabled"; SendMessage and expect the handler's row.
   Expected: the message is delivered; then a queue Policy Deny of sqs:ReceiveMessage naming the execution role still delivers, while the same Deny with Principal "*" refuses this caller's ReceiveMessage with AccessDenied, suppresses delivery for the whole window, leaves the message in the queue (depth >= 1) and leaves the mapping Enabled; deleting the policy delivers that same message.
   Actual: the first delivery never happens, so none of it is observable.

## Resolution

Neither cause as REPORTED is present: both kinds of mapping DO read their source and invoke the
function, driven through the recorded wiring and observed where a client observes it.

Cause 1 — a table created with `StreamSpecification {StreamEnabled: true, StreamViewType:
NEW_AND_OLD_IMAGES}`, the three writes made BEFORE the mapping exists (PutItem row-0, UpdateItem
row-0, PutItem row-1), a `python3.12` function created from a `.zip` whose execution role is granted
only by AWS's published `AWSLambdaDynamoDBExecutionRole` plus the one send its handler makes, and
`CreateEventSourceMapping` stating nothing but the stream ARN, the function, `StartingPosition
TRIM_HORIZON` and `FilterCriteria [{"eventName": ["INSERT"]}]`: the mapping settles into `Enabled`,
the shard is read from the horizon, BOTH inserts reach the handler — including the one written after
the filtered-out `MODIFY`, which is what shows the position advanced past it — and the `MODIFY`
never does. Pinned on the STARTED binary by
`core/router/tests/all/ddb_stream_lambda_esm_filter_criteria_on_a_started_emulator.rs`.

Cause 2 — the whole queue-policy differential is served and pinned on the STARTED binary by
`core/router/tests/all/sqs_queue_policy_deny_suppresses_its_lambda_esm_on_a_started_emulator.rs`:
baseline delivery, a `Deny` naming the execution role alone that does not suppress, a `Principal
"*"` `Deny` that silently does with the message still queued and the mapping still `Enabled`, the
caller's own `ReceiveMessage` refused 403/`AccessDenied`, and the release once the attribute is
cleared.

Added here:
`services/service-com-amazonaws-lambda-awsgirapiservice/tests/all/event_source_mapping_source_default_delivery.rs`,
which pins the shape no sibling reached — a mapping created with every polling setting left to its
SOURCE's own default (`BatchSize`, `MaximumBatchingWindowInSeconds` and `Enabled` all absent from the
create) whose role is granted only through the policy AWS publishes for that source — over both
source kinds.

Residual, not an emulator divergence: the recorded checks' own WALL CLOCK against the harness's 60 s
per-check cap. The new suite drives three complete scenarios — table, role, function, mapping,
writes or sends, and every delivery read back off the sink — in about 15 s in all, so the emulator's
contribution to one scenario is about 5 s. Both checks are killed inside a watch that FOLLOWS a
delivery: cause 1 inside `sqs.receive_message` (`_collect#19`), long-polling a sink it has already
drained, and cause 2 inside `_assert_absent_for#30`, the quiet window that alone runs for more than
half the cap and which it reaches only after the legs before it converged. Neither `Timeout` key is
evidence that a record went undelivered.
