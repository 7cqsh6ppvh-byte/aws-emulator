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
Issue-Commit: 68354a84578f139fb0000db85be535d8e353e263

# DynamoDB Scan serves items in the wrong order and its Segment/TotalSegments share is not a partition of the table (5 causes)

> _Note: this issue was identified against the code base at commit `68354a84578f139fb0000db85be535d8e353e263`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

> _Resolution: all five causes are DECLINED, for the fourth time on these same four fixtures — the same decline, with the same reasoning, as in `20261120T225636Z-dynamodb-scan-partition-ordering-and-parallel-scan-segment.md`, `20261119T004805Z-dynamodb-parallel-scan-ignores-segment-totalsegments-partitioning-so.md` and `20261115T115757Z-dynamodb-scan-parallel-scan-segments-and-index-consumedcapacity.md`. Every one of the five asks for WHERE a given partition key lands in the key space: which POSITION of the served sequence it takes (causes 4-5) and which SEGMENT NUMBER of a fan-out reads it (causes 1-3) are two readings of that one placement. The issue states itself that neither the ordering nor the per-segment membership is modelled, and the only published statement about the placement is that it is the output of the service's INTERNAL hash function over the partition key — a function published nowhere and derivable from neither the request, the model nor the stored state. This change searched for it again rather than asserting it cannot be found: 19 hash families (md5, sha1, the sha2 and sha3 families, crc32, crc32c, two fnv/java-style word hashes, siphash 1-3 and 2-4, murmur3 in three widths, xxhash in three widths) over four serializations of a key value and six orderings of the resulting digest — 456 candidate placements — were scored against the positions both ordering fixtures pin, and not one reproduced even the six pinned positions of either; the earlier resolution reports the same outcome over 1380 candidates scored against the full recorded order. Reproducing one recording's page order or per-segment item sets would therefore mean choosing a digest variant until that fixture's keys landed as recorded, which is no rule a client can hold the service to. What a paging or parallel-scan client CAN hold it to is implemented (`src/ops/scan.rs`: the key-space walk ordered by `partition_hash`, and `Segmentation::owns` dividing that space into one contiguous block per segment, applied to the scanned set before `Limit`, the filter and the projection) and is now read over the dimension this re-file adds, the two stages TOGETHER: `tests/all/scan_parallel_paging_contract.rs` drives the protocol a fan-out actually runs — one worker per segment paging its own share with `Limit` plus `ExclusiveStartKey` — and pins that a worker's pages carry its segment's own order, that the workers in segment order read exactly the unsegmented walk with no row read twice or missed, that the `ScannedCount` of every page of every worker sums to the rows the table holds whatever the page size and whatever filter the workers carry, and that the whole fan-out read again answers the same rows in the same order, over a number-keyed table of one row per partition and a string-keyed table of three. The single-request halves stay pinned by `tests/all/scan_unfiltered_walk_order.rs`, `tests/all/scan_segment_partitions.rs`, `tests/all/scan_key_space_walk.rs` and `tests/all/scan_segment_key_types_and_fan_out.rs`. A later sweep that re-files these steps should read this paragraph first and close the re-file instead of re-deriving it._

## Operation
Scan

## Description
Scan answers 200 in every one of these clusters, so the divergence is entirely in WHICH items it serves and in WHAT ORDER. Both symptoms come from the same missing piece: the emulator has no notion of placing an item according to its partition key, so (a) an unfiltered Scan walks the table in its own insertion/map order instead of the order AWS derives from the partition key, and (b) a Scan carrying Segment/TotalSegments does not restrict the scanned set to that segment's share of the table, so the segments neither cover the table exactly once nor are disjoint.

THIS BUNDLE CONTAINS 5 CAUSES.

Cause 1 of 5: with a large TotalSegments, the segment that owns a given partition key is served empty.
AWS: Smithy (dynamodb-20120810) Scan.TotalSegments -> ScanTotalSegments @range 1..1000000, Scan.Segment -> ScanSegment @range 0..999999, ScanOutput.Items -> ItemList, Count/ScannedCount -> Integer @default 0. The model pins no placement rule, so this is recorded behavior only: each worker of a parallel scan scans its own Segment, and across Segment 0..TotalSegments-1 the segments partition the table exactly once (every item served by exactly one segment). The recording scans the segment that owns one Number partition key and gets 200 with Count 1, ScannedCount 1 and that item present in Items.
Emulator: 200 with Count 0, ScannedCount 0 and no Items entry at all — the owning segment is served empty.
Why: a client that fans a Scan out over TotalSegments workers silently loses rows. The worker AWS would have handed the item processes nothing and no other worker is expected to see it, so the aggregate of a full parallel scan is incomplete with no error to signal it — data loss, not a cosmetic difference.
Fix: the Segment/TotalSegments selection in the Scan handler, over the state layer's item placement: item -> segment must be a stable total partition of the table computed from the item's partition key, well-defined for any TotalSegments in the modeled 1..1000000 range, and applied BEFORE Limit, FilterExpression and projection.
Traces: dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (cluster also covers task#8 and task#9 of the same fixture).

Cause 2 of 5: a segmented Scan over a seeded table returns an empty page where AWS returns that segment's items.
AWS: recorded behavior only (placement is unmodeled): the recorded segmented Scan answers 200 with Count 2, ScannedCount 2 and the two items belonging to the scanned segment.
Emulator: 200 with Count 0, ScannedCount 0 and no Items member.
Why: same consequence as Cause 1 — the rows that segment owns are dropped from the aggregated parallel-scan result.
Fix: as Cause 1.
Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#6.

Cause 3 of 5: a segmented Scan ignores Segment/TotalSegments and returns the entire table.
AWS: recorded behavior only: the recorded segmented Scan answers 200 with Count 1, ScannedCount 1 — only the item belonging to that segment.
Emulator: 200 with Count 3, ScannedCount 3, i.e. every item in the table, the other two appearing as extra Items entries; Segment/TotalSegments is not applied to the scanned set for this request.
Why: combined with Causes 1 and 2, a fan-out both drops rows and processes rows more than once. A consumer that relies on disjoint segments double-processes records, and every aggregated Count/ScannedCount is wrong.
Fix: as Cause 1 — whenever TotalSegments is present the Scan handler must restrict the scanned set to the requested Segment before any other stage.
Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#7.

Cause 4 of 5: an unfiltered Scan of a table with a Number partition key returns the items in a different order than AWS.
AWS: recorded behavior only — ScanOutput.Items is a list and the model states no ordering, but DynamoDB's Scan order is determined by the internal hash of each item's partition key, so for a given set of partition keys the sequence is fixed and is reproduced identically by repeated scans of that table. It is NOT insertion order and not the numeric or lexicographic order of the key. The recorded response fixes one such sequence for this key set.
Emulator: 200 with the same item set but in a different sequence — the positions the recording pins (Items[0..4] and Items[9]) all hold different partition keys, consistent with serving items in insertion/internal-map order rather than a partition-key-derived order.
Why: Scan is paginated (ExclusiveStartKey/LastEvaluatedKey, page size Limit), so the serving order is part of the contract: a client that pages a Scan, or that asserts the head of an unfiltered Scan, or that re-scans and compares, sees a sequence AWS never produces. A test or a diff pipeline written against AWS's stable order fails against the emulator even though the item set matches.
Fix: the Scan handler's iteration order, over the state layer's item ordering — items must be enumerated in a deterministic order derived from the partition key (the same ordering the segment assignment in Causes 1-3 is computed from), not the order they were written in.
Traces: dynamodb-scan-unfiltered-number-hash-key-returns-stable-order#task#4 (cluster also covers task#5).

Cause 5 of 5: the same ordering divergence for a String partition key.
AWS: recorded behavior only, as Cause 4: the unfiltered Scan of the String-keyed table serves its items in the partition-key-hash order, fixed for that key set.
Emulator: 200 with the same item set in a different sequence — six of the ten pinned positions hold a different partition key.
Why: as Cause 4; it confirms the defect is in the generic item ordering and not specific to the Number key type, so fixing only one key type leaves the other diverging.
Fix: as Cause 4 — one ordering rule applied to all key types.
Traces: dynamodb-scan-unfiltered-string-hash-key-returns-stable-order#task#4 (cluster also covers task#5).

Related open issue: 20261201T152322Z-dynamodb-parallel-scan-does-not-partition-the-table.md describes the same parallel-scan family, but the replay report binds NONE of these five clusters to it or to any other open issue (owned_by is empty for all five), so Causes 1-3 are left ungated by it; they are re-filed here together with the two ordering causes they share a root with, each with its own fixture#step replay key. A fixer that closes only the segment causes must still close Causes 4 and 5.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, 8595 steps, 8371 passed). All five clusters: verdict=mismatch, status 200 -> 200, stub_path empty, owned_by empty.

Cause 1 — dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (affected_count 3; also task#8, task#9), divergence_key service=dynamodb|Scan|status=200->200|keys=$.Count,$.Items[0],$.ScannedCount:
  $.Count: expected 1, got 0
  $.ScannedCount: expected 1, got 0
  $.Items[0]: missing (expected the single Number-partition-key item, got None)

Cause 2 — dynamodb-trajwf-parallel-scan-segment-contract#task#6 (affected_count 1):
  $.Count: expected 2, got 0
  $.ScannedCount: expected 2, got 0
  $.Items[0], $.Items[1]: missing (expected the two items of the scanned segment, got None)

Cause 3 — dynamodb-trajwf-parallel-scan-segment-contract#task#7 (affected_count 1):
  $.Count: expected 1, got 3
  $.ScannedCount: expected 1, got 3
  $.Items[0]: every member diverges (the emulator served a different item than the segment owns)
  $.Items[1], $.Items[2]: extra (expected None — the table's other two items, which belong to other segments)

Cause 4 — dynamodb-scan-unfiltered-number-hash-key-returns-stable-order#task#4 (affected_count 2; also task#5):
  $.Items[0].pk.N: expected '8', got '150'
  $.Items[1].pk.N: expected '3', got '2'
  $.Items[2].pk.N: expected '2', got '3'
  $.Items[3].pk.N: expected '255', got '8'
  $.Items[4].pk.N: expected '150', got '99'
  $.Items[9].pk.N: expected '99', got '255'
  (same item set, different sequence; the recorded sequence is the requirement's example, the ordering RULE is partition-key-derived and stable)

Cause 5 — dynamodb-scan-unfiltered-string-hash-key-returns-stable-order#task#4 (affected_count 2; also task#5):
  $.Items[1].pk.S: expected 'pluto', got 'earth'
  $.Items[2].pk.S: expected 'earth', got 'pluto'
  $.Items[3].pk.S: expected 'mars', got 'mercury'
  $.Items[6].pk.S: expected 'mercury', got 'mars'
  $.Items[7].pk.S: expected 'jupiter', got 'saturn'
  $.Items[9].pk.S: expected 'saturn', got 'jupiter'

Model citations (services/service-com-amazonaws-dynamodb-dynamodb-20120810/smithy-model/com-amazonaws-dynamodb-dynamodb-20120810.json): Scan.TotalSegments -> ScanTotalSegments @range min 1 max 1000000; Scan.Segment -> ScanSegment @range min 0 max 999999; ScanOutput.Items -> ItemList (list); Count/ScannedCount -> Integer @default 0; Scan is @paginated (inputToken ExclusiveStartKey, outputToken LastEvaluatedKey, items Items, pageSize Limit). Neither the per-segment membership nor the serving order is modeled, so both are the recorded behavior.

No status, error code or message is involved in any of these five clusters: every one is a 200 whose body contents or ordering diverge.

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay the wire corpus (replay_wire_corpus).
2. Cause 1: fixture dynamodb-scan-total-segments-4096-pins-number-partition-keys, steps task#6, task#8, task#9 — Scan with the large TotalSegments at the Segment that owns the Number partition key; assert Count=1, ScannedCount=1 and the item present in Items.
3. Cause 2: fixture dynamodb-trajwf-parallel-scan-segment-contract, step task#6 — assert Count=2, ScannedCount=2 and both of that segment's items present.
4. Cause 3: fixture dynamodb-trajwf-parallel-scan-segment-contract, step task#7 — assert Count=1, ScannedCount=1 and that the other segments' items are absent.
5. Cause 4: fixture dynamodb-scan-unfiltered-number-hash-key-returns-stable-order, steps task#4 and task#5 — unfiltered Scan of the Number-keyed table; assert the Items sequence equals the recorded sequence position by position, not merely the same set.
6. Cause 5: fixture dynamodb-scan-unfiltered-string-hash-key-returns-stable-order, steps task#4 and task#5 — same assertion for the String-keyed table.
7. Cross-check the invariants directly: (a) scan every Segment of one TotalSegments fan-out and confirm the union is the whole table with no item served twice, for both a small and a large TotalSegments; (b) scan the same table twice unfiltered and page it with Limit plus ExclusiveStartKey, and confirm the order is identical and matches the single-page order.
8. All five causes must pass before closing.
