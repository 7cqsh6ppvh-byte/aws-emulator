Issue-Source: trace-sweep-divergence
Issue-Trace: cwp-delete-anomaly-detector-describe-empty
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cwp-delete-anomaly-detector-describe-empty cwa-range-operator-threshold-metric-id
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: monitoring|PutAnomalyDetector|2xx->2xx|$.AnomalyDetectorId
Issue-Key: monitoring|DescribeAnomalyDetectors|2xx->2xx|$.AnomalyDetectors[*].AnomalyDetectorId
Issue-Commit: 3675a0a757d4a545de88d0860566b7884b6a12d6

# monitoring: generated AnomalyDetectorId is an undashed 32-char hex digest, not an AWS-shaped detector id

> _Note: this issue was identified against the code base at commit `3675a0a757d4a545de88d0860566b7884b6a12d6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutAnomalyDetector

## Description
CloudWatch (service token `monitoring`) mints the anomaly-detector identifier in the wrong shape class. The same minted value is then echoed back by every read path, so the one id-generation defect surfaces on both the write that creates it and the describe that lists it. 2 causes.

Cause 1 of 2 — PutAnomalyDetector returns a mis-shaped AnomalyDetectorId.
AWS: Smithy: PutAnomalyDetector output member `AnomalyDetectorId` -> shape com.amazonaws.cloudwatch#AnomalyDetectorId, type string, @length min 1 max 128, @pattern ^[A-Za-z0-9_./:%()+-]+$; doc on AnomalyDetector$AnomalyDetectorId: "The unique identifier of the anomaly detector." The model fixes only length and the permitted character class, so beyond that this is recorded behavior only: the fixture does not assert the id literally (it is a per-run generated value) but asserts its SHAPE, and the recorded AWS response satisfies a shape class that the emulator's value does not. Hypothesis: AWS issues a canonical hyphenated UUID (8-4-4-4-12 lowercase hex, 36 characters), which is what the recorded shape class describes.
Emulator: HTTP 200 with `$.AnomalyDetectorId` = a 32-character undashed lowercase-hex string (replay observed `c36b0ac8ecce265a7bdf54d124f388e5`) — the right character class and length band, but the wrong shape family, so the recorded shape assertion fails (`value_mismatch (expected '<shaped-not-asserted>', got ...)`). The value also looks like a digest of the detector's metric key rather than a freshly generated unique id; if it is in fact derived from the request, re-creating a deleted detector with the same namespace/metric/stat re-issues the identical id, which a unique identifier must not do (Hypothesis: derived-from-request, inferred from the digest-like form).
Why: the detector id is the handle clients carry — `DescribeAnomalyDetectors.AnomalyDetectorIds`, IaC outputs, dashboards and test fixtures. A client or SDK helper that parses, validates or formats the id as AWS shapes it rejects the emulator's value, and any client that treats the id as unique-per-creation is wrong if the emulator derives it from the request instead of generating it.
Fix: the PutAnomalyDetector handler's id generation and the detector record it persists in CloudWatch state — mint the id in AWS's shape class and generate it per creation rather than deriving it from the request. Nothing about the serializer needs changing; the member is already emitted.
Traces: cwp-delete-anomaly-detector-describe-empty#task#1.

Cause 2 of 2 — DescribeAnomalyDetectors serves the same mis-shaped id in AnomalyDetectors[].AnomalyDetectorId.
AWS: Smithy: DescribeAnomalyDetectors output `AnomalyDetectors` -> list of com.amazonaws.cloudwatch#AnomalyDetector, whose `AnomalyDetectorId` member targets the same AnomalyDetectorId shape (@length 1..128, @pattern ^[A-Za-z0-9_./:%()+-]+$); the listed id must be the identifier the create returned, in AWS's shape. Recorded behavior only for the shape itself, as in Cause 1.
Emulator: HTTP 200 with `$.AnomalyDetectors[0].AnomalyDetectorId` carrying the same undashed 32-char hex digest (replay observed `8a37f575bf15fd2de403bda4a7f3003a`), failing the recorded shape assertion. The status, the list framing and every other member of the entry are correct — only the id's shape diverges.
Why: a client that creates a detector and then reads it back to key state, correlate anomaly bands, or filter a later DescribeAnomalyDetectors by `AnomalyDetectorIds` carries a value no AWS-shaped consumer accepts, so id-based lookup and validation written against AWS fail against the emulator even though the detector exists.
Fix: same component as Cause 1 — the stored detector record's id, which DescribeAnomalyDetectors' handler reads through; fixing the mint in state fixes this read path with it. Do not patch the describe serializer to reformat the id, or the write and the read will disagree.
Traces: cwa-range-operator-threshold-metric-id#task#7, and the second member of that cluster cwp-delete-anomaly-detector-describe-empty#task#2.

Neither cause is covered by an open issue. The nearest open monitoring issues are 20261202T144014Z-monitoring-cloudwatch-alarm-state-history-json-records-diverge.md (alarm state/history JSON documents), 20261202T144014Z-monitoring-paginated-alarm-listings-re-serve-the-first.md (alarm/mute-rule pagination) and 20261204T134413Z-monitoring-listdashboards-dashboardentry-size-does-not-report-the.md (dashboard size) — none of them touches anomaly-detector identifiers. 20261109T183935Z-cloudformation-cloudwatch-2-net-new-causes-four-aws.md mentions AnomalyDetector's `Ref` but is a CloudFormation template-processor issue, not the CloudWatch id mint.

## Evidence
Replay of trace set simparity-wire-aws-v1 (154 fixtures, 882 steps, 840 passed, 42 mismatched, score 95.2%).

Cause 1 — service=monitoring|PutAnomalyDetector|status=200->200|keys=$.AnomalyDetectorId
  fixture cwp-delete-anomaly-detector-describe-empty step task#1
  expected status 200, actual status 200
  detail: $.AnomalyDetectorId: value_mismatch (expected '<shaped-not-asserted>', got 'c36b0ac8ecce265a7bdf54d124f388e5')
  affected_count 1

Cause 2 — service=monitoring|DescribeAnomalyDetectors|status=200->200|keys=$.AnomalyDetectors[0].AnomalyDetectorId
  fixture cwa-range-operator-threshold-metric-id step task#7 (representative)
  expected status 200, actual status 200
  detail: $.AnomalyDetectors[0].AnomalyDetectorId: value_mismatch (expected '<shaped-not-asserted>', got '8a37f575bf15fd2de403bda4a7f3003a')
  affected_count 2: cwa-range-operator-threshold-metric-id#task#7, cwp-delete-anomaly-detector-describe-empty#task#2

The observed hex strings above are per-run generated values and are NOT the requirement; the requirement is the shape class of the id, which the recording asserts and the emulator's value fails. Both clusters report expected_status == actual_status == 200, so the divergence is confined to the id's form, not to the status, error code or response framing.

Smithy consulted: PutAnomalyDetector (output AnomalyDetectorId: @length 1..128, @pattern ^[A-Za-z0-9_./:%()+-]+$), DescribeAnomalyDetectors (output AnomalyDetectors: list<AnomalyDetector>, paginated NextToken/MaxResults), shape AnomalyDetectorId, shape AnomalyDetector, doc AnomalyDetector$AnomalyDetectorId.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus against trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture `cwp-delete-anomaly-detector-describe-empty`, step `task#1`. It calls PutAnomalyDetector (query protocol, Action=PutAnomalyDetector) for a single-metric detector. Inspect `$.AnomalyDetectorId` in the 200 response: it is a 32-character undashed lowercase-hex string instead of an id in AWS's shape class, so the step's shape assertion on that member fails.
3. Cause 2: replay fixture `cwa-range-operator-threshold-metric-id`, step `task#7` (and the same cluster's `cwp-delete-anomaly-detector-describe-empty#task#2`). Each calls DescribeAnomalyDetectors after a detector exists. Inspect `$.AnomalyDetectors[0].AnomalyDetectorId` in the 200 response: it carries the same mis-shaped id, failing the same shape assertion.
4. To see the suspected derivation, call PutAnomalyDetector twice for the same namespace/metric/stat (deleting the detector in between) and compare the two returned ids: AWS issues a new unique id each time.
