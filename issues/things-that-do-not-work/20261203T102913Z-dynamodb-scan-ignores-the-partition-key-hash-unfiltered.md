Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-scan-unfiltered-number-hash-key-returns-stable-order
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-scan-unfiltered-number-hash-key-returns-stable-order dynamodb-scan-unfiltered-string-hash-key-returns-stable-order dynamodb-scan-total-segments-4096-pins-number-partition-keys dynamodb-trajwf-parallel-scan-segment-contract
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].pk.N
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].pk.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*]
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].id.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].status.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].timestamp.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].workflowId.S
Issue-Related: 20261201T152322Z-dynamodb-parallel-scan-does-not-partition-the-table.md
Issue-Commit: 0dd2738213f856fed787d3279bc949994036b6c3

# dynamodb Scan ignores the partition-key hash: unfiltered page order and Segment/TotalSegments membership both diverge (5 causes)

> _Note: this issue was identified against the code base at commit `0dd2738213f856fed787d3279bc949994036b6c3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Scan

## Description
Scan serves the right items only when the whole table fits one unsegmented page in an order nobody checks. Everything that depends on DynamoDB placing an item by the hash of its partition key diverges: the order of an unfiltered page, and which Segment of a parallel scan owns an item. All five clusters answer 200 -> 200, so the divergence is entirely in WHICH items are served and in WHAT order.

THIS BUNDLE CONTAINS 5 CAUSES.

Cause 1 of 5: an unfiltered Scan of a table with Number partition keys serves the page in the wrong order.
AWS: Smithy (dynamodb-20120810) Scan -> ScanInput/ScanOutput: output Items -> ItemList, Count/ScannedCount -> Integer @default 0; no ordering trait exists, so this is recorded behavior only. DynamoDB stores an item in the partition selected by the hash of its partition key and a Scan walks those partitions in a fixed order, so for a given set of partition keys the page order is a deterministic function of each key's hash — it is neither insertion order nor the numeric/lexical order of the key. The recording pins that order for a ten-item Number-keyed table.
Emulator: the same ten items come back in a different, self-consistent order: the key AWS serves at position 0 appears at position 4, and the keys AWS serves at positions 3 and 9 are transposed, i.e. the emulator orders by something other than the key hash (Hypothesis: insertion or sorted-key order of its own map).
Why: a client that pages an unfiltered Scan and relies on DynamoDB's stable placement — resuming from LastEvaluatedKey, sharding work by page, or asserting a scan's ordering invariant between two runs — sees a different item sequence against the emulator than against AWS, so page boundaries fall in different places and a resumed scan can repeat or skip rows that a real scan would not.
Fix: the item iteration order in the Scan handler's state layer: items must be enumerated in partition-key hash order, the same order parallel-scan placement is derived from, before Limit, filters and projection are applied.
Traces: dynamodb-scan-unfiltered-number-hash-key-returns-stable-order#task#4 (cluster also covers task#5).

Cause 2 of 5: the same wrong order for String partition keys.
AWS: recorded behavior only, same model citation as Cause 1. The recording pins the hash order of a ten-item String-keyed table.
Emulator: positions 1/2, 3/6 and 7/9 are each transposed relative to the recorded page — the order is again not the key-hash order.
Why: as Cause 1; it confirms the defect is in the generic ordering of the scanned set and not specific to numeric keys.
Fix: as Cause 1.
Traces: dynamodb-scan-unfiltered-string-hash-key-returns-stable-order#task#4 (cluster also covers task#5).

Cause 3 of 5: with a large TotalSegments, the Segment that owns a partition key is served empty.
AWS: Smithy Scan.TotalSegments -> ScanTotalSegments @range 1..1000000 and Scan.Segment -> ScanSegment @range 0..999999; placement is unmodeled, so recorded behavior only: across Segment 0..TotalSegments-1 the segments partition the table exactly once, each worker scanning its own share. The recording scans the segment owning one Number partition key and gets 200 with Count 1, ScannedCount 1 and that item.
Emulator: 200 with Count 0, ScannedCount 0 and no Items entry — the owning segment is empty.
Why: a client that fans a Scan out over TotalSegments workers silently loses rows: the worker AWS would have handed the item processes nothing and no other worker is expected to see it, so the aggregate parallel scan is incomplete with no error to signal it.
Fix: the Segment/TotalSegments assignment in the Scan handler/state layer — item -> segment must be a stable total partition computed from the partition key's hash, well-defined for any TotalSegments in 1..1000000, and the scanned set must be restricted to the requested Segment BEFORE Limit, filters and projection.
Traces: dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (cluster also covers task#8, task#9).

Cause 4 of 5: a segmented Scan over a seeded table returns an empty page where AWS returns that segment's two items.
AWS: recorded behavior only (no placement is modeled): the recorded segmented Scan answers 200 with Count 2, ScannedCount 2 and the two items the scanned segment owns.
Emulator: 200 with Count 0, ScannedCount 0 and no Items member.
Why: same consequence as Cause 3 — the rows that segment owned are dropped from the aggregate result.
Fix: as Cause 3.
Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#6.

Cause 5 of 5: a segmented Scan ignores Segment/TotalSegments and returns the whole table.
AWS: recorded behavior only: the recorded segmented Scan answers 200 with Count 1, ScannedCount 1 — only the item that segment owns.
Emulator: 200 with Count 3, ScannedCount 3 — every item in the table, the two foreign ones appearing as extra Items entries, and the single entry AWS serves is not even the item at position 0.
Why: together with Causes 3 and 4 a fan-out both drops and duplicates rows: segments are neither disjoint nor covering, so a consumer double-processes records and every aggregated Count/ScannedCount is wrong.
Fix: as Cause 3.
Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#7.

Related issues: open issue 20261201T152322Z-dynamodb-parallel-scan-does-not-partition-the-table.md describes Causes 3-5, but the replay report binds none of these clusters to it (owned_by is empty for all five), so they are ungated there and are filed here with their own fixture#step replay keys; its Issue-Trace-Ids name bare fixture ids with no step key, which is why no replayed step joins. The RESOLVED issue 20261120T225636Z-dynamodb-scan-partition-ordering-and-parallel-scan-segment.md covered this same family and is marked fixed while all five clusters still diverge, so the ordering and placement defect is present in the current checkout. 20261127T204751Z-dynamodb-refuses-or-accepts-where-aws-does-the.md is unrelated to item placement.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (score 97.6%, 206 mismatched steps). All five clusters: verdict=mismatch, status 200 -> 200, stub_path empty, owned_by empty.

Cause 1 — dynamodb-scan-unfiltered-number-hash-key-returns-stable-order#task#4 (affected_count 2; also task#5):
  $.Items[0].pk.N: expected '8', got '150'
  $.Items[1].pk.N: expected '3', got '2'
  $.Items[2].pk.N: expected '2', got '3'
  $.Items[3].pk.N: expected '255', got '8'
  $.Items[4].pk.N: expected '150', got '99'
  $.Items[9].pk.N: expected '99', got '255'
  (same ten items, different order — no item is missing or extra)

Cause 2 — dynamodb-scan-unfiltered-string-hash-key-returns-stable-order#task#4 (affected_count 2; also task#5):
  $.Items[1].pk.S: expected 'pluto', got 'earth'
  $.Items[2].pk.S: expected 'earth', got 'pluto'
  $.Items[3].pk.S: expected 'mars', got 'mercury'
  $.Items[6].pk.S: expected 'mercury', got 'mars'
  $.Items[7].pk.S: expected 'jupiter', got 'saturn'
  $.Items[9].pk.S: expected 'saturn', got 'jupiter'

Cause 3 — dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (affected_count 3; also task#8, task#9):
  $.Count: expected 1, got 0
  $.ScannedCount: expected 1, got 0
  $.Items[0]: missing (expected the single Number-keyed item, got None)

Cause 4 — dynamodb-trajwf-parallel-scan-segment-contract#task#6 (affected_count 1):
  $.Count: expected 2, got 0
  $.ScannedCount: expected 2, got 0
  $.Items[0], $.Items[1]: missing (expected the two completed wf-alpha items)

Cause 5 — dynamodb-trajwf-parallel-scan-segment-contract#task#7 (affected_count 1):
  $.Count: expected 1, got 3
  $.ScannedCount: expected 1, got 3
  $.Items[0]: a different item than AWS served (expected the processing wf-beta item, got a completed wf-alpha item)
  $.Items[1], $.Items[2]: extra (the table's other two items)

Model citations (dynamodb-20120810): Scan.TotalSegments -> ScanTotalSegments @range 1..1000000; Scan.Segment -> ScanSegment @range 0..999999; ScanOutput.Items -> ItemList; Count/ScannedCount -> Integer @default 0; paginated inputToken=ExclusiveStartKey/outputToken=LastEvaluatedKey/items=Items/pageSize=Limit. Page order and segment membership are unmodeled, so both are the recorded behavior.

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay the wire corpus (replay_wire_corpus).
2. Cause 1: fixture dynamodb-scan-unfiltered-number-hash-key-returns-stable-order, steps task#4 and task#5 — seed the Number-keyed table, Scan it unfiltered and assert the Items sequence equals the recorded hash order position by position.
3. Cause 2: fixture dynamodb-scan-unfiltered-string-hash-key-returns-stable-order, steps task#4 and task#5 — same assertion for the String-keyed table.
4. Cause 3: fixture dynamodb-scan-total-segments-4096-pins-number-partition-keys, steps task#6, task#8, task#9 — Scan with the large TotalSegments at the Segment owning each Number partition key; assert Count=1, ScannedCount=1 and the item present in Items.
5. Cause 4: fixture dynamodb-trajwf-parallel-scan-segment-contract, step task#6 — assert Count=2, ScannedCount=2 and both of that segment's items present.
6. Cause 5: fixture dynamodb-trajwf-parallel-scan-segment-contract, step task#7 — assert Count=1, ScannedCount=1 and that the other segments' items are absent.
7. Cross-check the invariant directly: scan every Segment of one TotalSegments fan-out (a small and a large TotalSegments) and confirm the union is the whole table with no item served twice, and that concatenating the segments' pages is consistent with the unsegmented page order.
8. All five causes must pass before closing.
