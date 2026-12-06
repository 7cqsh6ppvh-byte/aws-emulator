Issue-Source: trace-sweep-divergence
Issue-Trace: ebs-put-snapshot-block-unopened-snapshot-not-found
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ebs-put-snapshot-block-unopened-snapshot-not-found
Issue-Shape-Id: com.amazonaws.ebs#Ebs
Issue-Key: ebs|ListSnapshotBlocks|2xx->2xx|$.ExpiryTime
Issue-Commit: 10abd7223884c31e44635449bf9129fecbf2fd44

# ebs ListSnapshotBlocks reports ExpiryTime with host-clock sub-second precision instead of a whole-second epoch timestamp

> _Note: this issue was identified against the code base at commit `10abd7223884c31e44635449bf9129fecbf2fd44`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListSnapshotBlocks

## Description
Cause 1 of 1: the `ExpiryTime` member of a `ListSnapshotBlocks` 200 response is serialized straight from the host wall clock, so it carries a sub-second fractional part that the recorded service response does not have. Fixture ebs-put-snapshot-block-unopened-snapshot-not-found, step task#5.

AWS: Smithy: `ListSnapshotBlocksResponse$ExpiryTime` targets `com.amazonaws.ebs#TimeStamp` (a bare `timestamp`, no `@timestampFormat`), and the service's protocol is `aws.protocols#restJson1`, whose default timestamp format is `epoch-seconds` — a JSON number of seconds since the epoch. The member documents "The time when the `BlockToken` expires", i.e. the instant derived from the snapshot's `Timeout`, which `StartSnapshotRequest$Timeout` expresses in whole MINUTES. Recorded behavior only for the exact precision: the fixture's recorded `$.ExpiryTime` is a volatile value the corpus asserts by shape rather than by value, and the emulator's value does not satisfy that shape, so the recorded number is of a different numeric shape than the one the emulator emits (a whole-second epoch number, not a fractional one). Hypothesis: AWS reports this expiry to whole-second granularity because it is a minute-granularity timeout added to a second-granularity anchor, which is also how every restJson1 `epoch-seconds` value in the Smithy protocol suite is serialized.

Emulator: the replayed step answers HTTP 200 with every other member matching, and `$.ExpiryTime` = 1796299124.8227935 — an epoch number carrying ~7 fractional digits. The value is the snapshot's stored `expiry_time`, computed as `expiry_from_timeout(anchor, timeout_minutes)` = `anchor + timeout_minutes * 60s` where `anchor` is an untruncated `SystemTime::now()` taken by `StartSnapshot` (or re-anchored by a block write), and it is serialized verbatim via `aws_smithy_types::DateTime::from(snapshot.expiry_time)`. Nothing on the write path or the read path reduces it to whole seconds, so the host clock's sub-second remainder leaks into a modeled response member on every call. The same stored instant is reported by this service's sibling listing (`ListChangedBlocks$ExpiryTime`), so that listing diverges the same way even though the corpus only exercises it here.

Why: a client that relies on AWS's representation of this field gets the wrong value or no value at all — an SDK or hand-written deserializer that binds an `epoch-seconds` timestamp to an integral type rejects or truncates a fractional number, a consumer that round-trips the field re-emits a precision AWS never sends, and any test that compares the reported expiry against the `Timeout` it asked for (anchor + N minutes) sees an off-by-a-fraction value instead of an exact one. It also makes every response body carry a host-specific artifact, so responses that should be byte-identical for the same snapshot state differ by machine.

Fix: the snapshot's expiry instant and its serialization — the `ebs` service state, where the expiry anchor is taken and stored (`expiry_from_timeout` / `reanchor_timeout`), so both listings that report it inherit the correction; alternatively the output serializer for the `TimeStamp`-targeting members of `ListSnapshotBlocksOutput`/`ListChangedBlocksOutput`. Truncate the anchor to whole seconds where it is captured rather than at each read, so the stored expiry, the `block_tokens_valid_at` comparison and the due-transition schedule all agree with the instant the response advertises.

Traces: ebs-put-snapshot-block-unopened-snapshot-not-found#task#5 (ListSnapshotBlocks, 200 vs 200, `$.ExpiryTime` value_mismatch).

## Evidence
Replay of trace set simparity-wire-aws-v1: 68 steps, 67 passed, 1 mismatched (score 98.5%).

Divergence cluster (verdict=mismatch, divergence_key `service=ebs|ListSnapshotBlocks|status=200->200|keys=$.ExpiryTime`):
  fixture_id: ebs-put-snapshot-block-unopened-snapshot-not-found
  step_key:   task#5
  service/operation: ebs / ListSnapshotBlocks
  expected_status 200, actual_status 200
  detail: "$.ExpiryTime: value_mismatch (expected '<shaped-not-asserted>', got 1796299124.8227935)"
  affected: ["ebs-put-snapshot-block-unopened-snapshot-not-found#task#5"]

Expected: `$.ExpiryTime` is a restJson1 `epoch-seconds` number of the shape the recorded response carries (a whole-second epoch value; the recording's own number is volatile and therefore shape-asserted, not value-asserted).
Actual:   `$.ExpiryTime` = 1796299124.8227935 — a fractional epoch number inherited from the emulator host's wall clock at the snapshot's timeout anchor. Fixed part of the expectation is the member's wire form (a number of epoch seconds at the granularity AWS reports); the digits themselves are per-run values (anchor instant + the request's `Timeout`) and are not part of the requirement.

Source of the value: services/service-com-amazonaws-ebs-ebs/src/ops/list_snapshot_blocks.rs:255 (`expiry_time: Some(::aws_smithy_types::DateTime::from(snapshot.expiry_time))`) fed by services/service-com-amazonaws-ebs-ebs/src/state.rs:1289 (`expiry_from_timeout(anchor, timeout_minutes) = anchor + minutes*60s`, anchor = untruncated `SystemTime::now()`).

## Steps to Reproduce
1. Build and boot the emulator from this checkout and point an EBS direct-APIs client at it.
2. Replay fixture `ebs-put-snapshot-block-unopened-snapshot-not-found` and let it reach step `task#5`, or by hand: StartSnapshot (VolumeSize 1, default Timeout), PutSnapshotBlock one 524288-byte block, then GET /snapshots/{snapshotId}/blocks (ListSnapshotBlocks).
3. Read `$.ExpiryTime` in the 200 JSON body: it is a number with a sub-second fractional part (e.g. 1796299124.8227935) rather than the whole-second epoch value the recorded AWS response carries. Repeat the scenario and the fraction changes with the host clock while the rest of the body is stable.
