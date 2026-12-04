Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-scan-total-segments-4096-pins-number-partition-keys
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-scan-total-segments-4096-pins-number-partition-keys dynamodb-trajwf-parallel-scan-segment-contract dynamodb-scan-unfiltered-number-hash-key-returns-stable-order dynamodb-scan-unfiltered-string-hash-key-returns-stable-order
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*]
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].id.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].status.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].timestamp.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].workflowId.S
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].pk.N
Issue-Key: dynamodb|Scan|2xx->2xx|$.Items[*].pk.S
Issue-Related: 20261201T152322Z-dynamodb-parallel-scan-does-not-partition-the-table.md
Issue-Commit: 1e77e301d4d5f99fc6a7057c24e189cf895c6fcf

# DynamoDB Scan serves the wrong item set: parallel segments overlap or come back empty and unfiltered order diverges (5 causes)

> _Note: this issue was identified against the code base at commit `1e77e301d4d5f99fc6a7057c24e189cf895c6fcf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Scan

## Description
Every cause here is one fault: the emulator's Scan does not lay items out the way DynamoDB does. DynamoDB stores items by the internal hash of the partition key, and BOTH the order an unfiltered Scan returns items in AND the Segment an item belongs to in a parallel Scan derive from that one layout. The emulator instead walks items in its own insertion/sorted order and does not derive segment membership from the key at all, so a segmented Scan is served the whole table or nothing, and an unsegmented Scan is served in a different order than AWS. All five clusters answer 200 -> 200, so the divergence is entirely in WHICH items are served and in what order.

THIS BUNDLE CONTAINS 5 CAUSES.

Cause 1 of 5: with a large TotalSegments, the segment that owns a given partition key is served empty.
AWS: Smithy (dynamodb-20120810): Scan.TotalSegments -> ScanTotalSegments @range 1..1000000; Scan.Segment -> ScanSegment @range 0..999999; ScanOutput.Items -> ItemList, Count/ScannedCount -> Integer @default 0. The model pins no placement rule, so item->segment placement is recorded behavior only: across Segment 0..TotalSegments-1 the segments partition the table exactly once (total and disjoint), and the segment that owns a key serves that key's item. The recording scans the segment owning one Number partition key and gets 200 with Count 1, ScannedCount 1 and that item in Items.
Emulator: 200 with Count 0, ScannedCount 0 and no Items entry — the owning segment is served empty.
Why: a client that fans a Scan out over TotalSegments workers silently loses rows. The worker AWS would have handed the item processes nothing and no other worker is expected to see it, so the aggregate of a full parallel scan is incomplete with no error to signal it — data loss, not cosmetics.
Fix: the Segment/TotalSegments assignment in the Scan handler and the state layer's item->segment placement. Membership must be a stable total partition of the table derived from the partition key, well-defined for any TotalSegments in the modeled 1..1000000 range, applied BEFORE Limit, filters and projection.
Traces: dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (cluster also covers task#8, task#9).

Cause 2 of 5: a segmented Scan over a seeded table returns an empty page where AWS returns that segment's items.
AWS: recorded behavior only (placement is unmodeled; same model members as Cause 1). The recorded segmented Scan answers 200 with Count 2, ScannedCount 2 and the two items belonging to the scanned segment.
Emulator: 200 with Count 0, ScannedCount 0 and no Items member at all.
Why: same consequence as Cause 1 — the rows that segment owned are dropped from the aggregated parallel-scan result.
Fix: as Cause 1.
Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#6.

Cause 3 of 5: a segmented Scan ignores Segment/TotalSegments and returns the entire table.
AWS: recorded behavior only. The recorded segmented Scan answers 200 with Count 1, ScannedCount 1 — only the item belonging to that Segment.
Emulator: 200 with Count 3, ScannedCount 3 — every item in the table, the two foreign items appearing as extra Items entries, and Items[0] is a different item than AWS served.
Why: together with Causes 1 and 2 a fan-out both drops rows and processes rows more than once. A consumer that relies on disjoint segments double-processes records, and every aggregated Count/ScannedCount is wrong.
Fix: as Cause 1 — whenever TotalSegments is present the Scan handler must restrict the scanned set to the requested Segment before any other stage.
Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#7.

Cause 4 of 5: an unfiltered Scan of a table with Number partition keys returns items in a different order than AWS.
AWS: recorded behavior only (Scan result order is not modeled; ScanOutput.Items -> ItemList). The order is the table's internal hash order of the partition key, which is stable for a given key set and is neither numeric nor lexicographic nor insertion order. The recording's page places the keys in the hash order the service produced.
Emulator: the same items in a different order — six of the ten positions differ (e.g. position 0 holds the key AWS placed at position 4, and the keys AWS placed at positions 0/1/2 appear shifted one slot later), consistent with the emulator emitting an ordered/insertion sequence rather than a hash order.
Why: Scan is paginated (inputToken ExclusiveStartKey / outputToken LastEvaluatedKey), so the order items come back in is the order pages are cut in. A client that pages a Scan, or that asserts the first N items, or that resumes from a LastEvaluatedKey, sees a different population per page than against AWS — and an order that correlates with the key value (rather than its hash) makes a Scan look sorted, which is a property DynamoDB does not offer and code must not be able to rely on.
Fix: the Scan handler's table iteration order in the state layer — items must be enumerated in the same stable key-derived order that Cause 1's segment placement is computed from, so order and segmentation come from one layout.
Traces: dynamodb-scan-unfiltered-number-hash-key-returns-stable-order#task#4 (cluster also covers task#5).

Cause 5 of 5: the same order divergence for String partition keys.
AWS: recorded behavior only, as Cause 4. The recorded unfiltered Scan returns the ten String keys in the service's hash order.
Emulator: the same items in a different order — six positions differ, with pairs of adjacent keys transposed relative to the recording (the emulator's sequence is ascending by key string where AWS's is not).
Why: as Cause 4; the defect is key-type independent, which is itself the evidence that the single ordering/placement rule is the root cause rather than two per-type bugs.
Fix: as Cause 4.
Traces: dynamodb-scan-unfiltered-string-hash-key-returns-stable-order#task#4 (cluster also covers task#5).

Related open issues: 20261201T152322Z-dynamodb-parallel-scan-does-not-partition-the-table.md, 20261127T204751Z-dynamodb-scan-item-order-and-parallel-scan-segment.md and 20261126T032831Z-dynamodb-parallel-scan-segments-do-not-partition-the.md describe this family, but the replay report binds NONE of these five clusters to any of them (owned_by is empty for all five), so none of them gates these steps. They are filed here with their own fixture#step replay keys.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (816 fixtures, 8595 steps, 8372 passed). All five clusters: verdict=mismatch, status 200 -> 200, stub_path empty, owned_by empty.

Cause 1 — dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (affected_count 3; also task#8, task#9):
  $.Count: value_mismatch (expected 1, got 0)
  $.ScannedCount: value_mismatch (expected 1, got 0)
  $.Items[0]: missing (expected {'pk': {'N': '300300'}}, got None)

Cause 2 — dynamodb-trajwf-parallel-scan-segment-contract#task#6 (affected_count 1):
  $.Count: value_mismatch (expected 2, got 0)
  $.ScannedCount: value_mismatch (expected 2, got 0)
  $.Items[0]: missing (expected the wf-alpha/web-003 item), $.Items[1]: missing (expected the wf-alpha/web-001 item)

Cause 3 — dynamodb-trajwf-parallel-scan-segment-contract#task#7 (affected_count 1):
  $.Count: value_mismatch (expected 1, got 3)
  $.ScannedCount: value_mismatch (expected 1, got 3)
  $.Items[0].workflowId.S / id.S / status.S / timestamp.S: the wf-beta/web-002 item was expected, the wf-alpha/web-001 item was served
  $.Items[1], $.Items[2]: extra (the table's other two items)

Cause 4 — dynamodb-scan-unfiltered-number-hash-key-returns-stable-order#task#4 (affected_count 2; also task#5):
  $.Items[0].pk.N: expected '8', got '150'
  $.Items[1].pk.N: expected '3', got '2'
  $.Items[2].pk.N: expected '2', got '3'
  $.Items[3].pk.N: expected '255', got '8'
  $.Items[4].pk.N: expected '150', got '99'
  $.Items[9].pk.N: expected '99', got '255'

Cause 5 — dynamodb-scan-unfiltered-string-hash-key-returns-stable-order#task#4 (affected_count 2; also task#5):
  $.Items[1].pk.S: expected 'pluto', got 'earth'
  $.Items[2].pk.S: expected 'earth', got 'pluto'
  $.Items[3].pk.S: expected 'mars', got 'mercury'
  $.Items[6].pk.S: expected 'mercury', got 'mars'
  $.Items[7].pk.S: expected 'jupiter', got 'saturn'
  $.Items[9].pk.S: expected 'saturn', got 'jupiter'

Model citations (dynamodb-20120810): Scan.TotalSegments -> ScanTotalSegments @range 1..1000000; Scan.Segment -> ScanSegment @range 0..999999; ScanOutput.Items -> ItemList; Count/ScannedCount -> Integer @default 0; Scan @paginated(inputToken=ExclusiveStartKey, outputToken=LastEvaluatedKey, items=Items, pageSize=Limit). Placement and ordering are unmodeled, so per-segment membership and result order are the recorded behavior. The concrete key values above are this recording's data filling the shape; the requirement is the invariant (total, disjoint segments; one stable key-derived order), not these literals.

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay the wire corpus (replay_wire_corpus).
2. Cause 1: fixture dynamodb-scan-total-segments-4096-pins-number-partition-keys, steps task#6, task#8, task#9 — Scan with the large TotalSegments at the Segment owning the Number partition key; assert Count=1, ScannedCount=1 and the item present in Items.
3. Cause 2: fixture dynamodb-trajwf-parallel-scan-segment-contract, step task#6 — assert Count=2, ScannedCount=2 and both of that segment's items present.
4. Cause 3: fixture dynamodb-trajwf-parallel-scan-segment-contract, step task#7 — assert Count=1, ScannedCount=1 and that the other segments' items are absent.
5. Cause 4: fixture dynamodb-scan-unfiltered-number-hash-key-returns-stable-order, steps task#4 and task#5 — unfiltered Scan; assert the Items sequence matches the recorded order position by position.
6. Cause 5: fixture dynamodb-scan-unfiltered-string-hash-key-returns-stable-order, steps task#4 and task#5 — same assertion for String keys.
7. Cross-check the invariant directly: scan every Segment of one TotalSegments fan-out and confirm the union is the whole table with no item served twice, for both a small and a large TotalSegments; and confirm the unsegmented Scan order is the same key-derived order the segmentation is computed from.
8. All five causes must pass before closing.
