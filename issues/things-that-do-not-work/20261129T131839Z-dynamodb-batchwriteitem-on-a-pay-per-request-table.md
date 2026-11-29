Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.query-reverse-pages-at-1mb-in-descending-key-order
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.query-reverse-pages-at-1mb-in-descending-key-order|_batch_put#8|AssertionError|assert time.monotonic() < deadline, (
Issue-Commit: 8ce01863317bcd010455012273e5b1cf776046d1

# dynamodb: BatchWriteItem on a PAY_PER_REQUEST table leaves items permanently unprocessed — retrying UnprocessedItems never drains

> _Note: this issue was identified against the code base at commit `8ce01863317bcd010455012273e5b1cf776046d1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchWriteItem

## Description
Cause 1 of 1: a 25-request `BatchWriteItem` against a freshly created `PAY_PER_REQUEST` (on-demand) table comes back with a non-empty `UnprocessedItems` map, and re-sending exactly that `UnprocessedItems` map — the retry loop the API documents — returns the same residue indefinitely, so the load never lands and the caller runs out its budget.

AWS: Smithy `BatchWriteItem` — input `RequestItems` is a `BatchWriteItemRequestMap` with `@length min 1 max 25`; output `UnprocessedItems` is the same shape, documented as "A map of tables and requests against those tables that were not processed. The `UnprocessedItems` value is in the same form as `RequestItems`, so you can provide this value directly to a subsequent `BatchWriteItem` operation" and "If there are no unprocessed items remaining, the response contains an empty `UnprocessedItems` map." The contract is that `UnprocessedItems` is TRANSIENT back-pressure: the documented retry — feed `UnprocessedItems` straight back into `BatchWriteItem` — makes progress and eventually empties, because the capacity that refused those requests is replenished. On an on-demand table AWS additionally admits this volume outright: 25 put requests of a ~50 KB item cost ~50 WCU each (write capacity rounds the item up to the next 1 KB), i.e. ~1,250 WCU for the batch, well under the on-demand table's default per-table write ceiling, so an on-demand table serves this with `UnprocessedItems` empty. Where capacity genuinely cannot be found at all, the modeled refusal is a 400 `ProvisionedThroughputExceededException` / `ThrottlingException` for the whole request, not a residue that never clears.

Emulator: the first chunk of 25 ~50 KB put requests on a brand-new `PAY_PER_REQUEST` table is answered HTTP 200 with a non-empty `UnprocessedItems`, and the loop that re-sends that map every 2 s still has 4 of the 25 put requests unprocessed when the budget expires — the replay ends `AssertionError: BatchWriteItem left 4 items unprocessed` out of `_batch_put`, which retries for `ctx.time_left() - 60 s` (minutes, not seconds). The count (4) and which requests are left are that run's values; the defect is that the residue is not drained by the documented retry on a table whose billing mode has no provisioned write ceiling to exhaust. Because the failure is at setup, the check's actual subject — a `ScanIndexForward=False` `Query` paging at the 1 MB boundary — is never graded at all.

Why: every SDK's `batch_writer`, the AWS-documented retry loop, and every bulk loader built on it hangs or aborts against this emulator. A client that writes more than a few tens of KB per batch cannot get its data in, and sees no error code to act on — just a 200 with a residue that never shrinks. Any check or application that seeds a table before exercising it fails at seeding, so whole areas of behavior (here, 1 MB `Query` pagination) are unreachable rather than merely wrong.

Fix: the `BatchWriteItem` handler's write-admission/capacity accounting in the DynamoDB data plane — specifically (a) the per-item write-capacity cost it charges for a multi-KB item, (b) the ceiling it applies to a `PAY_PER_REQUEST` table, which must be the on-demand throughput ceiling and not a provisioned default, and (c) the replenishment of whatever token/credit it deducts, so a re-sent `UnprocessedItems` map makes progress across successive calls. If the admission decision legitimately cannot serve the request, it belongs in the modeled 400 refusal (`ProvisionedThroughputExceededException`/`ThrottlingException`) rather than an unbounded `UnprocessedItems` residue.

Related open issues (neither covers this check; both are named only so the fixer can see the neighbourhood): `20261129T190000Z-dynamodb-a-table-with-a-gsi-does-not-settle-inside-the-suites-wait-and-one-batchwriteitem-shape.md` carries a different `BatchWriteItem` cause (a malformed shape served instead of refused) and a paced hot-key throughput cause on a PROVISIONED table; `20261129T110836Z-dynamodb-8-net-new-causes-index-creation-never...` carries per-index capacity arms. This cause is on-demand admission liveness and is not in either.

Traces: dynamodb.query-reverse-pages-at-1mb-in-descending-key-order.

## Evidence
Verbatim from the replay (check `dynamodb.query-reverse-pages-at-1mb-in-descending-key-order`, verdict `mismatch`):

```
File "check_dynamodb_query_reverse_pages_at_1mb_in_descending_key_order.py", line 111, in run
    _batch_put(ddb, ctx, table, items)
File "check_dynamodb_query_reverse_pages_at_1mb_in_descending_key_order.py", line 61, in _batch_put
    assert time.monotonic() < deadline, (
AssertionError: BatchWriteItem left 4 items unprocessed
```

The retry loop that produced it, which is the AWS-documented one:

```python
for start in range(0, len(items), 25):
    pending = {table: [{"PutRequest": {"Item": it}} for it in items[start:start + 25]]}
    while True:
        pending = ddb.batch_write_item(RequestItems=pending).get("UnprocessedItems") or {}
        if not pending:
            break
        assert time.monotonic() < deadline, ...
        time.sleep(2)
```

Expected: on a `PAY_PER_REQUEST` table, `BatchWriteItem` of 25 put requests of a ~50 KB all-string item returns HTTP 200 with `UnprocessedItems` empty (`{}`); where a call does return a residue, re-sending that residue drains it within a few seconds, per `BatchWriteItemOutput.UnprocessedItems`: "If there are no unprocessed items remaining, the response contains an empty `UnprocessedItems` map" and "you can provide this value directly to a subsequent `BatchWriteItem` operation".

Actual: HTTP 200 with a non-empty `UnprocessedItems`, and the residue is still non-empty after the loop has re-sent it every 2 s for the whole remaining budget (minutes). No error code is returned, so there is nothing for a client to classify — AWS's modeled refusals for a request it cannot admit are a 400 `ProvisionedThroughputExceededException` or `ThrottlingException` on the whole request. The specific count `4`, the table name `sim2real-behav-ddb-qrev1mb-<suffix>` and the retry budget are per-run values; the requirement is an empty `UnprocessedItems` for this volume on an on-demand table, and in all cases a residue that the documented retry drains.

## Steps to Reproduce
1. Build and boot the emulator, then replay `dynamodb.query-reverse-pages-at-1mb-in-descending-key-order`.
2. Or reproduce directly:
   a. `CreateTable` with `KeySchema` `pk` (HASH, S) + `sk` (RANGE, S), `AttributeDefinitions` for both, `BillingMode=PAY_PER_REQUEST`; poll `DescribeTable` until `TableStatus=ACTIVE`.
   b. Build 45 items of the form `{"pk": {"S": "big"}, "sk": {"S": f"{i:03d}"}, "payload": {"S": "x" * 51200}}` (~50 KB each, ~2.3 MB total).
   c. Send them as `BatchWriteItem` in chunks of 25 `PutRequest`s, and after each call feed the returned `UnprocessedItems` map straight back into `BatchWriteItem`, sleeping 2 s between attempts.
3. Observe: the first chunk returns HTTP 200 with a non-empty `UnprocessedItems`, and the re-sent map still carries unprocessed put requests after minutes of retrying — it never reaches `{}`.
4. Expected: `UnprocessedItems` is `{}` for this volume on a `PAY_PER_REQUEST` table; if any residue is ever returned, the documented retry drains it within a few seconds. If the emulator truly cannot admit the write, it must refuse the whole request with a 400 `ProvisionedThroughputExceededException`/`ThrottlingException` instead.
5. Once (3) is fixed, the check's real subject becomes reachable: a no-`Limit` `Query` of `pk = "big"` with `ScanIndexForward=False` must come back in multiple pages, each page at most 1 MB plus one item, each non-final page's `LastEvaluatedKey` equal to that page's last item's `{pk, sk}`, and the concatenated walk must yield all 45 sort keys exactly once in descending order (and ascending with `ScanIndexForward=True`).
