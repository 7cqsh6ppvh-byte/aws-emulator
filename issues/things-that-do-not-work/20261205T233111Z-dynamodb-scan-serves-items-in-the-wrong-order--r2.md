Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-scan-total-segments-4096-pins-number-partition-keys
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-scan-total-segments-4096-pins-number-partition-keys dynamodb-trajwf-parallel-scan-segment-contract dynamodb-scan-unfiltered-number-hash-key-returns-stable-order dynamodb-scan-unfiltered-string-hash-key-returns-stable-order
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|Scan|2xx->2xx|$.Count
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*]
Issue-Key: dynamodb|Scan|2xx->2xx|$.ScannedCount
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].id.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].status.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].timestamp.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].workflowId.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].pk.N
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].pk.S
Issue-Commit: aa6a9223dbd7efe603614d23278af9f9819739db

# dynamodb: Scan serves items in the wrong order and splits parallel Segments wrongly (5 causes)

> _Note: this issue was identified against the code base at commit `aa6a9223dbd7efe603614d23278af9f9819739db`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Scan

## Description
Five net-new root causes, all in the DynamoDB Scan read path: the emulator does not place items in the order/partition DynamoDB's internal partition-key hash places them in, so an unfiltered Scan returns the right items in the wrong sequence and a parallel Scan (Segment/TotalSegments) assigns items to the wrong segments — some segments come back empty while another returns the whole table.

Shared fault: the Scan handler has no notion of DynamoDB's partition-key hash space. AWS derives BOTH the order in which an unfiltered Scan walks a table AND the segment an item belongs to from the same internal hash of the item's partition-key value. The emulator instead walks its own storage order and segments by something other than that hash. Every cause below is a symptom of that one missing concept.

Cause 1 of 5: parallel Scan with a very large TotalSegments returns an empty page for the segment that owns an existing item. AWS: Smithy ScanInput.TotalSegments -> ScanTotalSegments @range min 1 max 1000000, ScanInput.Segment -> ScanSegment @range min 0 max 999999; the Segment doc states "For a parallel Scan request, Segment identifies an individual segment to be scanned by an application worker... Segment IDs are zero-based... The value for Segment must be greater than or equal to 0, and less than the value provided for TotalSegments." The hash function that maps a partition key to a segment is not modelled, so the specific placement is recorded behavior only: the recording shows that with a large TotalSegments and number-typed partition keys, exactly one segment owns a given item and a Scan of that segment answers HTTP 200 with Count 1, ScannedCount 1 and that one item in Items. Emulator: the same request answers 200 with Count 0, ScannedCount 0 and no Items entry at all (replay: "$.Count: value_mismatch (expected 1, got 0); $.Items[0]: missing; $.ScannedCount: value_mismatch (expected 1, got 0)"). Why: a client that fans a table out over N workers loses every item whose segment the emulator computes differently — the union of all segments is no longer the table, so a parallel export/backfill silently drops rows with no error to detect. Fix: the Scan operation's handler — segment selection must filter on a hash of the item's partition-key value, the same hash that orders an unfiltered scan, rather than on storage position or key ordinal. Traces: dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (also task#8, task#9).

Cause 2 of 5: a parallel Scan segment that AWS fills with the items of one partition key answers empty. AWS: recorded behavior only (see the Segment doc above) — the recording shows the segment that owns a partition-key value answering 200 with Count 2, ScannedCount 2 and both of that key's items. Emulator: 200 with Count 0, ScannedCount 0 and no Items. Why: same data loss as Cause 1, and it is the common case (small TotalSegments), so a worker pool reports success having read nothing. Fix: as Cause 1 — the Scan handler's segment predicate. Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#6.

Cause 3 of 5: another segment of the same parallel Scan returns the ENTIRE table instead of its own share. AWS: recorded behavior only — the recording shows that segment answering 200 with Count 1, ScannedCount 1 and only the one item hashing into it. Emulator: 200 with Count 3, ScannedCount 3 — all of the table's items, in its own order, with the expected item not even first (replay reports Items[0] wholly different plus two "extra" Items entries). Why: combined with Causes 1-2 the segments overlap instead of partitioning, so a parallel Scan both loses items and processes others N times; idempotency-sensitive consumers (counters, fan-out writes, migrations) double-apply. Fix: as Cause 1 — the handler must return a disjoint, exhaustive partition of the table over Segment 0..TotalSegments-1. Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#7.

Cause 4 of 5: an unfiltered Scan of a table with a NUMBER partition key returns the items in an order that is not AWS's. AWS: ordering is not modelled (no trait on ScanOutput.Items), so recorded behavior only — the recording shows AWS serving the items of a single unfiltered Scan page in a fixed sequence determined by the internal hash of each partition-key value (neither insertion order nor numeric nor lexicographic order of the key), and the same table answers the same sequence on repeat. Emulator: 200 with the correct item SET but a different sequence (replay: $.Items[0].pk.N expected '8' got '150', $.Items[1].pk.N expected '3' got '2', $.Items[3].pk.N expected '255' got '8', $.Items[9].pk.N expected '99' got '255', etc.). Why: a client that pins the first N rows of a Scan page, that pages with Limit + LastEvaluatedKey, or that compares a Scan page against a recorded golden sees different rows per position; the specific key values above are this recording's data, the requirement is that position follows the partition-key hash. Fix: the Scan handler's item enumeration (the state/storage iteration order it builds a page from) must order by the partition-key hash. Traces: dynamodb-scan-unfiltered-number-hash-key-returns-stable-order#task#4 (also task#5).

Cause 5 of 5: the same ordering divergence for a STRING partition key. AWS: recorded behavior only — the recording shows a fixed hash-determined sequence of the string keys, again not insertion or lexicographic order. Emulator: correct item set, different sequence (replay: $.Items[1].pk.S expected 'pluto' got 'earth', $.Items[3].pk.S expected 'mars' got 'mercury', $.Items[7].pk.S expected 'jupiter' got 'saturn', etc.). Why: as Cause 4; it confirms the defect is in the enumeration order itself and not in number-key coercion. Fix: as Cause 4 — one ordering rule covering every scalar key type. Traces: dynamodb-scan-unfiltered-string-hash-key-returns-stable-order#task#4 (also task#5).

All five statuses are 200 on both sides — nothing here is an error-message divergence, so none of the open dynamodb refusal-wording issues (e.g. 20261129T071641Z-dynamodb-refusal-messages-diverge-missing-detail-clauses-wrong.md, 20261204T045233Z-dynamodb-refusal-messages-report-the-wrong-violation-and.md) covers it.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout (score 97.8%, 192 mismatched steps). All five clusters are verdict=mismatch with expected_status 200 and actual_status 200; none carries a stub_path or an owned_by owner.

Cause 1 — dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (cluster of 3 steps: task#6, task#8, task#9), Scan:
  expected: 200 {"Count": 1, "ScannedCount": 1, "Items": [{"pk": {"N": "300300"}}]}
  actual:   200 Count 0, ScannedCount 0, Items[0] missing

Cause 2 — dynamodb-trajwf-parallel-scan-segment-contract#task#6, Scan:
  expected: 200 Count 2, ScannedCount 2, Items = the two items of partition key wf-alpha (ids web-003, web-001)
  actual:   200 Count 0, ScannedCount 0, Items[0] and Items[1] missing

Cause 3 — dynamodb-trajwf-parallel-scan-segment-contract#task#7, Scan:
  expected: 200 Count 1, ScannedCount 1, Items[0] = the wf-beta/web-002 item
  actual:   200 Count 3, ScannedCount 3, Items[0] = the wf-alpha/web-001 item plus two extra Items entries (wf-alpha/web-003, wf-beta/web-002) — the whole table

Cause 4 — dynamodb-scan-unfiltered-number-hash-key-returns-stable-order#task#4 (also task#5), Scan:
  expected vs actual pk.N by position: [0] '8' vs '150'; [1] '3' vs '2'; [2] '2' vs '3'; [3] '255' vs '8'; [4] '150' vs '99'; [9] '99' vs '255'

Cause 5 — dynamodb-scan-unfiltered-string-hash-key-returns-stable-order#task#4 (also task#5), Scan:
  expected vs actual pk.S by position: [1] 'pluto' vs 'earth'; [2] 'earth' vs 'pluto'; [3] 'mars' vs 'mercury'; [6] 'mercury' vs 'mars'; [7] 'jupiter' vs 'saturn'; [9] 'saturn' vs 'jupiter'

The item sets agree in Causes 4-5 and only the positions differ; in Causes 1-3 the segments neither cover nor partition the table. Table names, generated ids and the particular key values are per-run fixture data, not requirements; the requirement is that both page order and segment membership follow the partition-key hash.

## Steps to Reproduce
1. Create a table with a single partition key (NUMBER for Cause 4, STRING for Cause 5) and PutItem roughly ten items with distinct key values, inserting them in an order that is neither sorted nor hash order.
2. Scan the table with no filter, no Segment/TotalSegments, and a Limit large enough for one page. Compare the sequence of Items against AWS's: AWS serves a fixed hash-determined order and repeats it; the emulator serves the same set in a different order (Causes 4, 5).
3. For the parallel-scan causes, Scan the same table repeatedly with TotalSegments=N and Segment=0..N-1 (N small, e.g. 2-4, for Causes 2-3; a large N, e.g. 4096, for Cause 1).
4. Concatenate all segment responses: against AWS each item appears exactly once and each segment's Count/ScannedCount reflect only its own share. Against the emulator at least one segment answers 200 with Count 0 / ScannedCount 0 for items that exist (Causes 1, 2) while another answers 200 with every item of the table (Cause 3), so the segments neither cover nor partition the table.
