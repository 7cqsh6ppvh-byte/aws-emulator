Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb.appsync-custom-conflict-handler-discard-returns-stored-item-unchanged appsync__dynamodb.appsync-custom-conflict-retry-naming-another-key-or-operation-rejected appsync__dynamodb.custom-conflict-handler-retry-mapping-rewrites-put appsync__dynamodb.custom-conflict-handler-retry-that-fails-again-rejected appsync__dynamodb.appsync-lambda-conflict-remove-honoured-for-delete-item-only appsync__dynamodb.appsync-versioned-put-custom-partition-key-reshapes-delta-sync-keys appsync__dynamodb.delta-sync-populate-index-fields-writes-gsi-ds-columns appsync__dynamodb.appsync-js-scan-limit-counts-items-read-before-the-filter appsync__dynamodb.appsync-event-api-query-filter-begins-with-title-returns-only-matching appsync__dynamodb.event-api-onpublish-batch-delete-removes-only-listed-keys appsync__dynamodb.event-api-onpublish-batch-put-over-25-items-rejected appsync__dynamodb.event-api-onpublish-conditional-remove-mismatch-rejected-keeps-item appsync__dynamodb.event-api-onpublish-increment-adds-to-stored-counter appsync__dynamodb.event-api-onpublish-query-key-condition-selects-partition-and-prefix appsync__dynamodb.versioned-put-metadata-pushes-item-over-size-limit-rejected appsync__dynamodb.appsync-js-batch-delete-over-25-keys-rejected appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types appsync__dynamodb.appsync-js-to-string-set-stores-a-dynamodb-string-set appsync__dynamodb.put-module-writes-typed-attribute-values-read-raw-from-dynamodb
Issue-Key: appsync__dynamodb.appsync-custom-conflict-handler-discard-returns-stored-item-unchanged|run#49|AssertionError|assert status == 200 and not body.get("errors"), (
Issue-Key: appsync__dynamodb.appsync-custom-conflict-retry-naming-another-key-or-operation-rejected|run#44|AssertionError|assert status == 200 and not body.get("errors"), f"the plain retry failed: {status} {body!r}"
Issue-Key: appsync__dynamodb.custom-conflict-handler-retry-mapping-rewrites-put|run#15|AssertionError|assert status == 200 and not body.get("errors"), (
Issue-Key: appsync__dynamodb.custom-conflict-handler-retry-that-fails-again-rejected|run#24|AssertionError|assert status == 200 and not body.get("errors"), (
Issue-Key: appsync__dynamodb.appsync-lambda-conflict-remove-honoured-for-delete-item-only|run#46|AssertionError|assert len(errors) == 1, f"expected exactly one GraphQL error: {refused!r}"
Issue-Key: appsync__dynamodb.appsync-versioned-put-custom-partition-key-reshapes-delta-sync-keys|_wait_for#28|AssertionError|raise AssertionError(f"{what} did not happen within {limit:.0f}s; last read {seen!r}")
Issue-Key: appsync__dynamodb.delta-sync-populate-index-fields-writes-gsi-ds-columns|_wait_for#23|Timeout|time.sleep(2)
Issue-Key: appsync__dynamodb.appsync-js-scan-limit-counts-items-read-before-the-filter|run#28|AssertionError|assert all(s <= 3 for s in sizes) and sum(sizes) == 4, f"pages held {sizes!r} bolts"
Issue-Key: appsync__dynamodb.appsync-event-api-query-filter-begins-with-title-returns-only-matching|run#28|AssertionError|assert _titles(answer) == want, (
Issue-Key: appsync__dynamodb.event-api-onpublish-batch-delete-removes-only-listed-keys|_wait_for#10|Timeout|time.sleep(delay)
Issue-Key: appsync__dynamodb.event-api-onpublish-batch-put-over-25-items-rejected|_wait_for#8|Timeout|time.sleep(delay)
Issue-Key: appsync__dynamodb.event-api-onpublish-conditional-remove-mismatch-rejected-keeps-item|_wait_for#10|Timeout|time.sleep(delay)
Issue-Key: appsync__dynamodb.event-api-onpublish-increment-adds-to-stored-counter|run#11|AssertionError|assert status == 200 and _reported(body) == ["hits=12 title=keep"], (
Issue-Key: appsync__dynamodb.event-api-onpublish-query-key-condition-selects-partition-and-prefix|_wait_for#28|Timeout|time.sleep(delay)
Issue-Key: appsync|CreateResolver|BadRequestException
Issue-Key: appsync__dynamodb.appsync-js-batch-delete-over-25-keys-rejected|_wait#30|Timeout|time.sleep(every_s)
Issue-Key: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types|_wait#3|Timeout|time.sleep(every_s)
Issue-Key: appsync__dynamodb.appsync-js-to-string-set-stores-a-dynamodb-string-set|_wait#3|Timeout|time.sleep(every_s)
Issue-Key: appsync__dynamodb.put-module-writes-typed-attribute-values-read-raw-from-dynamodb|_settle#29|Timeout|time.sleep(1)

# appsync__dynamodb: the conflict handler a failed condition is handed to, the Event-API `onPublish` dispatch, the APPSYNC_JS resolver path and two delta-record key texts still do not work (5 causes)

> _Note: these are the causes left open by the fix of
> `issues/things-that-now-work/20261127T132819Z-appsync-dynamodb-conflict-detection-and-delta-sync-do.md`,
> which implemented that bundle's causes 1, 3, 4 and 8 and the pagination-token half of its cause
> 5 (34 recorded checks failing before it, 19 after). They are filed here so they stay tracked:
> each is a root cause in a component that fix did not own._

## Operation
EvaluateCode

## Description

Cause 1 of 5: a resolver's CONFLICT HANDLER is never invoked when a conditional write fails.
AWS: a conditional write that the table refuses and whose stored row is a genuine difference is
handed to the conflict handler the resolver configures, and the handler's verdict is honoured —
a discarded mutation reports success and answers the stored row unchanged, a retry re-issues the
handler's rewritten request, a retry naming another key or another operation is refused, a retry
that fails again surfaces the condition failure, and a LAMBDA handler's `REMOVE` is honoured for
a delete.
Emulator: the refusal is reported to the field as `DynamoDB:ConditionalCheckFailedException` /
"The conditional request failed" (or, where the stored row equals the attempted write, absorbed
into the success that fix added), so no handler ever runs.
Note for a fixer: `syncConfig.conflictHandler` models only `OPTIMISTIC_CONCURRENCY`, `LAMBDA`,
`AUTOMERGE` and `NONE` (`smithy_query(query="shape",shape="ConflictHandlerType")`), so the
handler these checks configure is NOT that member — it is the one the request object's own
`condition` block names, whose contract has to be established from the recordings before it is
implemented.
Traces: appsync__dynamodb.appsync-custom-conflict-handler-discard-returns-stored-item-unchanged,
appsync__dynamodb.appsync-custom-conflict-retry-naming-another-key-or-operation-rejected,
appsync__dynamodb.custom-conflict-handler-retry-mapping-rewrites-put,
appsync__dynamodb.custom-conflict-handler-retry-that-fails-again-rejected,
appsync__dynamodb.appsync-lambda-conflict-remove-honoured-for-delete-item-only.

Cause 2 of 5: two delta-sync record key TEXTS differ from the recorded ones.
AWS: the records a versioned data source appends to its delta sync table are keyed by `ds_pk` and
`ds_sk`, and `customPartitionKey` "modifies the format of the `ds_sk` and `ds_pk` records".
Emulator: the records are written (that is what the earlier fix added) with
`ds_pk` = `<partition>:<yyyy-MM-dd>` and `ds_sk` = `<HH:mm:ss.SSS>:<the item's key, in the base
table's key-schema order>:<version>`; the recordings order a composite key differently, and the
`ds_pk` of a write naming its own partition differs too — e.g. the emulator writes
`('<table>:2026-11-29', '03:02:26.755:ops:t-100:1')` where the recording holds
`('<table>:2026-11-29', '03:02:26.755:t…')`.
Why: a client that reads the log through its own keys, rather than through `Sync`, does not find
the records where AWS puts them.
Traces: appsync__dynamodb.appsync-versioned-put-custom-partition-key-reshapes-delta-sync-keys,
appsync__dynamodb.delta-sync-populate-index-fields-writes-gsi-ds-columns.

Cause 3 of 5: a filtered `Scan` through a resolver answers no matching rows.
AWS: `limit` bounds the items read BEFORE the filter is applied, so a filtered page can be short
while the pages together cover the table.
Emulator: the pages hold `[0, 0, 0]` matching items. DynamoDB's own `Scan` already applies
`Limit` before the filter ("a single Scan operation first reads up to the maximum number of items
set", `services/service-com-amazonaws-dynamodb-dynamodb-20120810/src/ops/scan.rs`), so the defect
is in the filter the APPSYNC_JS helper module builds for the call.
Traces: appsync__dynamodb.appsync-js-scan-limit-counts-items-read-before-the-filter.

Cause 4 of 5: Event-API `onPublish` handlers over a DynamoDB data source do not run.
AWS: a channel namespace's `onPublish` handler runs for each published event and answers
`successful`/`failed` entries reflecting the data-source work it did.
Emulator: four of the six checks never get an answer at all ("Check timed out after 60.0s"), one
reports `failed` with "the handler code does not compile: Exception generated by QuickJS" — a
message AWS never emits, naming the emulator's own engine rather than a location in the handler —
and one reports the event as `successful` with no data-source effect.
Traces: appsync__dynamodb.appsync-event-api-query-filter-begins-with-title-returns-only-matching,
appsync__dynamodb.event-api-onpublish-batch-delete-removes-only-listed-keys,
appsync__dynamodb.event-api-onpublish-batch-put-over-25-items-rejected,
appsync__dynamodb.event-api-onpublish-conditional-remove-mismatch-rejected-keeps-item,
appsync__dynamodb.event-api-onpublish-increment-adds-to-stored-counter,
appsync__dynamodb.event-api-onpublish-query-key-condition-selects-partition-and-prefix.

Cause 5 of 5: the APPSYNC_JS resolver path refuses valid code and hangs on some requests.
AWS: `CreateResolver` compiles the handler and accepts valid APPSYNC_JS code —
`BadRequestException` / "The code contains one or more errors." is for code that genuinely fails
to compile, and the diagnostic names the offending construct — and a JS resolver that writes
nested maps, a `toStringSet` value, an over-25 batch delete or a module-based put answers within
the normal GraphQL request budget.
Emulator: a resolver that only builds a versioned `PutItem` is refused at create time with HTTP
400 `BadRequestException`, and four other JS resolver requests produce no response at all ("Check
timed out after 60.0s") — no status and no error envelope.
Why: valid resolver code cannot be deployed, and a client gets a hung request with nothing to
classify or retry on. This and cause 4 look like one root cause in the APPSYNC_JS compile/run
path (`src/state/code_definition.rs`, `src/state/code_diagnostics/`,
`src/service/event_api/handlers.rs`, `src/ops/evaluate_code/appsync_js/`).
Traces: appsync__dynamodb.versioned-put-metadata-pushes-item-over-size-limit-rejected,
appsync__dynamodb.appsync-js-batch-delete-over-25-keys-rejected,
appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types,
appsync__dynamodb.appsync-js-to-string-set-stores-a-dynamodb-string-set,
appsync__dynamodb.put-module-writes-typed-attribute-values-read-raw-from-dynamodb.

## Steps to Reproduce
On a GraphQL API with an AMAZON_DYNAMODB data source: (1) configure a conflict handler in the
request object's `condition` block and replay a stale conditional write; (2) mutate through a
versioned data source naming its own `customPartitionKey` and read the delta table's own keys;
(3) run a filtered `Scan` resolver with a `limit`; (4) create an Event API channel namespace with
an `onPublish` handler over the table and publish an event; (5) call `CreateResolver` with a JS
handler that builds a versioned `PutItem`, and run JS resolvers that write nested maps or a
string set.
