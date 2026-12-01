Issue-Source: trace-sweep-divergence
Issue-Trace: dynamodb-scan-total-segments-4096-pins-number-partition-keys
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: dynamodb-scan-total-segments-4096-pins-number-partition-keys dynamodb-trajwf-parallel-scan-segment-contract
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb|Scan|2xx->2xx|$.Count
Issue-Key: dynamodb|Scan|2xx->2xx|$.ScannedCount
Issue-Related: 20261127T204751Z-dynamodb-scan-item-order-and-parallel-scan-segment.md
Issue-Commit: 9360eea3d59f81bb4189b8eb4fd8826b32f6067b

# DynamoDB parallel Scan does not partition the table by Segment/TotalSegments (3 causes)

> _Note: this issue was identified against the code base at commit `9360eea3d59f81bb4189b8eb4fd8826b32f6067b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Scan

## Description
A Scan that carries Segment/TotalSegments answers 200 but the set of items it serves is not the segment's share of the table: two recorded segments come back empty and a third comes back holding the WHOLE table. The segments therefore neither cover the table exactly once nor are disjoint, which is the single invariant a parallel scan rests on. All three clusters are 200 -> 200, so the divergence is entirely in which items are served.

THIS BUNDLE CONTAINS 3 CAUSES.

Cause 1 of 3: with a large TotalSegments, the segment that owns a given partition key is served empty.
AWS: Smithy (dynamodb-20120810): Scan.TotalSegments -> ScanTotalSegments @range 1..1000000, Scan.Segment -> ScanSegment @range 0..999999, output Items -> ItemList with Count/ScannedCount Integer default 0. The model pins no placement rule, so this is recorded behavior only: for a parallel scan each worker scans its own Segment, and across 0..TotalSegments-1 the segments partition the table exactly once. The recording scans the segment that owns one Number partition key and gets 200 with Count 1, ScannedCount 1 and that item.
Emulator: 200 with Count 0, ScannedCount 0 and no Items entry at all — the owning segment is served empty.
Why: a client that fans a Scan out over TotalSegments workers silently loses rows. The worker AWS would have handed the item processes nothing, and no other worker is expected to see it, so a full-table parallel scan returns an incomplete result with no error to signal it. That is data loss, not a cosmetic difference.
Fix: the Segment/TotalSegments assignment in the Scan handler (the state layer's item->segment placement): item -> segment must be a stable total partition of the table computed from the partition key, well-defined for any TotalSegments in the modeled 1..1000000 range.
Traces: dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (cluster also covers task#8, task#9).

Cause 2 of 3: a segmented Scan over a seeded table returns an empty page where AWS returns that segment's items.
AWS: recorded behavior only (no placement is modeled): the recorded segmented Scan answers 200 with Count 2, ScannedCount 2 and the two items belonging to the scanned segment.
Emulator: 200 with Count 0, ScannedCount 0 and no Items member.
Why: same consequence as Cause 1 — the rows that segment owned are dropped from the aggregate parallel-scan result.
Fix: as Cause 1.
Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#6.

Cause 3 of 3: a segmented Scan ignores Segment/TotalSegments and returns the entire table.
AWS: recorded behavior only: the recorded segmented Scan answers 200 with Count 1, ScannedCount 1 — only the single item belonging to that segment.
Emulator: 200 with Count 3, ScannedCount 3, i.e. every item in the table, the other two appearing as extra Items entries; Segment/TotalSegments is not applied to the scanned set for this request.
Why: combined with Causes 1 and 2 a fan-out both drops rows and processes rows more than once. A consumer that assumes disjoint segments double-processes records and every aggregated Count/ScannedCount is wrong.
Fix: as Cause 1 — whenever TotalSegments is present the Scan handler must restrict the scanned set to the requested Segment BEFORE applying Limit, filters and projection.
Traces: dynamodb-trajwf-parallel-scan-segment-contract#task#7.

Related open issues: 20261127T204751Z-dynamodb-scan-item-order-and-parallel-scan-segment.md and 20261126T032831Z-dynamodb-parallel-scan-segments-do-not-partition-the.md describe this family, but the replay report binds NONE of these three clusters to either (owned_by is empty for all three) — those issues' Issue-Trace-Ids name bare fixture ids with no step key, so they do not join a replayed step and leave these three causes ungated. They are filed here with their own fixture#step replay keys so a fixer re-replays each one.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. All three clusters: verdict=mismatch, status 200 -> 200, stub_path empty, owned_by empty.

Cause 1 — dynamodb-scan-total-segments-4096-pins-number-partition-keys#task#6 (affected_count 3; also task#8, task#9):
  $.Count: expected 1, got 0
  $.ScannedCount: expected 1, got 0
  $.Items[0]: missing (expected {'pk': {'N': '300300'}}, got None)

Cause 2 — dynamodb-trajwf-parallel-scan-segment-contract#task#6 (affected_count 1):
  $.Count: expected 2, got 0
  $.ScannedCount: expected 2, got 0
  $.Items[0]: missing (expected the wf-alpha/web-003 item), $.Items[1]: missing (expected the wf-alpha/web-001 item)

Cause 3 — dynamodb-trajwf-parallel-scan-segment-contract#task#7 (affected_count 1):
  $.Count: expected 1, got 3
  $.ScannedCount: expected 1, got 3
  $.Items[0]: a different item than AWS served (expected the wf-beta/web-002 item, got the wf-alpha/web-001 item)
  $.Items[1], $.Items[2]: extra (the table's other two items)

Model citations (dynamodb-20120810): Scan.TotalSegments -> ScanTotalSegments @range 1..1000000; Scan.Segment -> ScanSegment @range 0..999999; ScanOutput.Items -> ItemList; Count/ScannedCount -> Integer @default 0. Placement and ordering are unmodeled, so the per-segment membership is the recorded behavior.

## Steps to Reproduce
1. Boot the emulator built from this checkout and replay the wire corpus (replay_wire_corpus).
2. Cause 1: fixture dynamodb-scan-total-segments-4096-pins-number-partition-keys, steps task#6, task#8, task#9 — Scan with the large TotalSegments at the Segment owning the Number partition key; assert Count=1, ScannedCount=1 and the item present in Items.
3. Cause 2: fixture dynamodb-trajwf-parallel-scan-segment-contract, step task#6 — assert Count=2, ScannedCount=2 and both items present.
4. Cause 3: fixture dynamodb-trajwf-parallel-scan-segment-contract, step task#7 — assert Count=1, ScannedCount=1 and that the other segments' items are absent.
5. Cross-check the invariant directly: scan every Segment of one TotalSegments fan-out and confirm the union is the whole table with no item served twice, for both a small and a large TotalSegments.
6. All three causes must pass before closing.
