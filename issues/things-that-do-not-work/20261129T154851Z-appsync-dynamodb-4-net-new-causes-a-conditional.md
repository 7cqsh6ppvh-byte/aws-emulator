Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__dynamodb.appsync-mutations-without-condition-apply-whatever-the-item-state appsync__dynamodb.appsync-versioned-put-custom-partition-key-reshapes-delta-sync-keys appsync__dynamodb.delta-sync-populate-index-fields-writes-gsi-ds-columns appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types
Issue-Key: appsync__dynamodb.appsync-mutations-without-condition-apply-whatever-the-item-state|_refused#49|AssertionError|assert status == 200 and len(errors) == 1, f"{field} was expected to be refused: {status} {body!r}"
Issue-Key: appsync__dynamodb.appsync-versioned-put-custom-partition-key-reshapes-delta-sync-keys|run#31|AssertionError|assert got == want, (
Issue-Key: appsync__dynamodb.delta-sync-populate-index-fields-writes-gsi-ds-columns|run#30|AssertionError|assert actual == expected, f"delta record keys were {actual!r}, expected {expected!r}"
Issue-Key: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types|_wait#3|Timeout|value = read()
Issue-Commit: 1c1f067ee86bec7cf35d912f4a838ae39e6553af

# appsync__dynamodb: 4 net-new causes — a conditional DeleteItem is never evaluated, delta-sync ds_pk/ds_sk/gsi_ds_sk texts are composed wrongly, and a nested-value JS put never answers

> _Note: this issue was identified against the code base at commit `1c1f067ee86bec7cf35d912f4a838ae39e6553af`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateResolver

## Description
Four net-new root causes on the AMAZON_DYNAMODB resolver path. None of these four checks is marked ALREADY FILED or OWNED in this replay; the open issue issues/things-that-do-not-work/20261129T041500Z-appsync-dynamodb-conflict-handler-event-api-and-js-resolver.md lists three of them among its Issue-Trace-Ids, but its replay keys no longer match (those checks now fail at later, different points), so it does not carry them — causes 2, 3 and 4 below are the residue of that bundle's causes 2 and 5 restated against what the emulator does today.

Cause 1 of 4: a DeleteItem resolver request that carries a `condition` block is not evaluated at all, so a conditioned delete of an absent key reports success.
AWS: recorded behavior only (the DynamoDB resolver request object is data-plane, not modelled in the appsync Smithy model); AppSync documents the `condition` section of a DynamoDB request object as applied to every write (js-aws-appsync-resolver-reference-dynamodb-condition-expressions). A DeleteItem whose condition (`attribute_exists(<keyAttribute>)`) does not hold is refused: HTTP 200 with exactly one GraphQL error, `errorType` `DynamoDB:ConditionalCheckFailedException` and message `The conditional request failed` — that sentence is fixed text; AWS appends a parenthesised ` (Service: ...; Status Code: ...; Request ID: ...)` detail whose values are per-run — and the field's data is null.
Emulator: the same conditioned DeleteItem on an absent key answers HTTP 200 with `{'data': {'releaseIfPresent': None}}` and NO errors array, i.e. it is reported as a successful delete. In the same check the conditioned UpdateItem on an absent key and the conditioned PutItem on a stored key were both refused correctly, so the gap is specific to the DeleteItem request's condition section, not to condition evaluation in general.
Why: a client that uses a presence condition to make a delete idempotent-but-detectable cannot tell a real delete from a no-op; code that branches on the ConditionalCheckFailedException error (compare-and-delete, lease release, tombstone guards) takes the success branch and silently loses the conflict.
Fix: the DynamoDB data-source resolver's DeleteItem request handler/validation — the `condition` section must be translated onto the DeleteItem call and its failure surfaced as the ConditionalCheckFailed error envelope, as the UpdateItem/PutItem paths already do.
Traces: appsync__dynamodb.appsync-mutations-without-condition-apply-whatever-the-item-state.

Cause 2 of 4: on a versioned data source, the delta-sync record's `ds_sk` composes the base table's composite key in the wrong order for a put that does NOT name a customPartitionKey.
AWS: recorded behavior only (versioned-data-sources). The delta record of a first put is keyed `ds_pk` = `<baseTableName>:<yyyy-MM-dd>` and `ds_sk` = `<HH:MM:SS.mmm>:<sort-key value>:<partition-key value>:<version>`; the clock comes from the record's own `_lastChangedAt`, the version is the stored `_version`, and the two key values come from the written item's key — the values themselves are per-run and are not the requirement, the ORDER and the `:` separators are.
Emulator: it writes the two key values in base-table key-schema order instead — recorded `ds_sk` `'<clock>:ops:t-100:1'` where AWS holds `'<clock>:t-100:ops:1'` (partition value and sort value transposed). `ds_pk`, `_version`, `_lastChangedAt` and `_ttl` of that record matched.
Why: a client that reads the delta log through the delta table's own keys (Query by ds_pk with a ds_sk begins_with/between range, which is the documented way to replay a window) does not find the records where AWS puts them, and any stored ds_sk cursor is incomparable.
Fix: the delta-sync record writer's key composition in the versioned DynamoDB data-source path (the component that stamps ds_pk/ds_sk/_version/_lastChangedAt/_ttl).
Traces: appsync__dynamodb.appsync-versioned-put-custom-partition-key-reshapes-delta-sync-keys.

Cause 3 of 4: with `customPartitionKey` and `populateIndexFields`, three of the four delta-record key texts are composed wrongly.
AWS: recorded behavior only (versioned-data-sources). For a put naming `customPartitionKey: '<attr>'` with `populateIndexFields: true`, the delta record holds `ds_pk` = `<baseTableName>:<yyyy-MM-dd>:<value of that attribute>`, `ds_sk` = `<HH:MM:SS.mmm>:<sort-key value>:<version>`, `gsi_ds_pk` = `<baseTableName>:<yyyy-MM-dd>` and `gsi_ds_sk` = `<HH:MM:SS.mmm>:<partition-key value>#<sort-key value>:<version>` — note the `#` joining the two key values in gsi_ds_sk, and that ds_sk carries ONLY the sort-key value because the partition value has moved into ds_pk.
Emulator: `ds_pk` is `'owner:<date>'` — the customPartitionKey's ATTRIBUTE NAME and the date, with neither the table name nor the attribute's value; `ds_sk` is `'<clock>:<partition value>:<sort value>:1'` — the whole key again, instead of just the sort value; `gsi_ds_sk` is `'<clock>:<partition value>:<sort value>:1'` — `:` instead of `#` between the two key values. Only `gsi_ds_pk` (`<baseTableName>:<date>`) matched. Recorded diff: got `{'gsi_ds_pk': '<base>:2026-11-29', 'gsi_ds_sk': '<clock>:owner-indexed:slot-7:1', 'ds_pk': 'owner:2026-11-29', 'ds_sk': '<clock>:owner-indexed:slot-7:1'}`, want `{'gsi_ds_pk': '<base>:2026-11-29', 'gsi_ds_sk': '<clock>:owner-indexed#slot-7:1', 'ds_pk': '<base>:2026-11-29:owner-indexed', 'ds_sk': '<clock>:slot-7:1'}`.
Why: `customPartitionKey` exists so a client can shard the delta log by its own partition and query it directly, and `populateIndexFields` so it can query the whole-day GSI; with the table name absent from ds_pk and the per-row value never used, two logs for different tables collide in one partition and no documented Query shape returns the rows.
Fix: same delta-sync record key composition component as cause 2 — the customPartitionKey and populateIndexFields branches of it.
Traces: appsync__dynamodb.delta-sync-populate-index-fields-writes-gsi-ds-columns.

Cause 4 of 4: a JS (APPSYNC_JS) resolver whose `ddb.put` item carries nested values never answers.
AWS: recorded behavior only (built-in-modules / @aws-appsync/utils/dynamodb). `ddb.put({key, item})` issues a PutItem whose item carries each JavaScript value as its DynamoDB type — string `S`, number `N`, boolean `BOOL`, null `NULL`, object `M`, array `L` — and the mutation answers 200 within a normal GraphQL request budget.
Emulator: the request produces no response at all — the check is killed with "Check timed out after 60.0s" having never obtained even the three consecutive clean warm-up answers it waits for, so there is no status and no error envelope to classify. Hypothesis: the APPSYNC_JS put path hangs when the item contains a nested map/list/null rather than only scalars (sibling JS-resolver checks that write only scalars do answer).
Why: a client gets a hung request with nothing to retry or classify on, and the type mapping that the whole JS DynamoDB module rests on cannot be observed.
Fix: the APPSYNC_JS resolver run path and the @aws-appsync/utils/dynamodb put request builder (the JS runtime/compile-and-run component), which must always produce a response.
Traces: appsync__dynamodb.appsync-js-put-maps-nested-values-to-dynamodb-types.

## Evidence
Cause 1: AssertionError `releaseIfPresent was expected to be refused: 200 {'data': {'releaseIfPresent': None}}` — expected HTTP 200 with exactly one error, errorType 'DynamoDB:ConditionalCheckFailedException', message 'The conditional request failed', data null; got 200, no errors, data null.
Cause 2: AssertionError `delta entry of t-100 (customPartitionKey=False) has (ds_pk, ds_sk, _version, _lastChangedAt, _ttl) ('<base>:2026-11-29', '15:43:12.272:ops:t-100:1', '1', ...), want ('<base>:2026-11-29', '15:43:12.272:t-100:ops:1', '1', ...)` — only ds_sk's key-value order diverges.
Cause 3: AssertionError `delta record keys were {'gsi_ds_pk': '<base>:2026-11-29', 'gsi_ds_sk': '15:38:32.364:owner-indexed:slot-7:1', 'ds_pk': 'owner:2026-11-29', 'ds_sk': '15:38:32.364:owner-indexed:slot-7:1'}, expected {'gsi_ds_pk': '<base>:2026-11-29', 'gsi_ds_sk': '15:38:32.364:owner-indexed#slot-7:1', 'ds_pk': '<base>:2026-11-29:owner-indexed', 'ds_sk': '15:38:32.364:slot-7:1'}` (dates/clocks/names above are that run's values; the composition rule is the requirement).
Cause 4: `Error: Check timed out after 60.0s` — no HTTP status and no GraphQL envelope were ever served for the nested-item ddb.put mutation.

## Steps to Reproduce
On a GraphQL API (API_KEY or AWS_IAM) with an AMAZON_DYNAMODB data source whose service role grants the table:
1. Cause 1: create a UNIT APPSYNC_JS resolver returning `{operation: 'DeleteItem', key: util.dynamodb.toMapValues({code}), condition: {expression: 'attribute_exists(code)'}}` and call it for a key that does not exist — AWS refuses it 200/one error DynamoDB:ConditionalCheckFailedException 'The conditional request failed'; the emulator answers 200 with data null and no errors. (The sibling conditioned UpdateItem/PutItem legs of the same check are refused correctly.)
2. Cause 2: make the data source `versioned: true` with a deltaSyncConfig naming a `ds_pk`/`ds_sk` delta table, add a JS resolver using `put({key: {owner, id}, item: {title}})` on a composite-key base table, run the mutation, then scan the delta table and compare ds_sk's key-value order.
3. Cause 3: same setup, with `put({key: {owner, slot}, item: {label}, customPartitionKey: 'owner', populateIndexFields: true})`; scan the delta record and compare ds_pk, ds_sk and gsi_ds_sk.
4. Cause 4: add a JS resolver using `ddb.put({key: {id}, item: {title, count, active, note: null, meta: {...}, steps: [...]}})` and run the mutation — it never answers.
