Issue-Source: trace-sweep-divergence
Issue-Trace: events-list-api-destinations-next-token-length
Issue-Step: task#8
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: events-list-api-destinations-next-token-length
Issue-Shape-Id: com.amazonaws.eventbridge#AWSEvents
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-a-94c13c88"].CreationTime
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-a-94c13c88"].LastModifiedTime
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-b-fa2f211e"].CreationTime
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-b-fa2f211e"].LastModifiedTime
Issue-Commit: ab3467798f763a9876204f2484e60bf474729598

# ListApiDestinations paginated entries carry microsecond-precision epoch timestamps

> _Note: this issue was identified against the code base at commit `ab3467798f763a9876204f2484e60bf474729598`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListApiDestinations

## Description
One root cause, 1 replayed divergence cluster.

Cause 1 of 1: the CreationTime and LastModifiedTime members of every ApiDestination entry returned by ListApiDestinations are serialized as epoch-seconds floats carrying microsecond precision.

AWS: ListApiDestinations returns ApiDestinations as an ApiDestinationResponseList of ApiDestination structures, whose CreationTime and LastModifiedTime members both target the Timestamp shape (Smithy: service com.amazonaws.eventbridge#AWSEvents, protocol awsJson1_1; ListApiDestinations output member ApiDestinations -> ApiDestinationResponseList -> ApiDestination.CreationTime: Timestamp, ApiDestination.LastModifiedTime: Timestamp). awsJson1_1's default timestamp encoding is epoch-seconds. The fractional precision real EventBridge actually puts on the wire for these members is at most millisecond resolution - recorded behavior only for that limit; the model states only the type. The recorded step is HTTP 200 on both sides, so no status or error code is involved: the fixture asserts the SHAPE of each timestamp value (reported as '<shaped-not-asserted>') rather than the instant, and it is the shape that diverges.

Emulator: emits the raw clock reading with 7 fractional digits for both members of each listed entry - replay reports, for a page containing two API destinations, $.ApiDestinations[<entry>].CreationTime and $.ApiDestinations[<entry>].LastModifiedTime as 'value_mismatch (expected <shaped-not-asserted>, got <microsecond-precision epoch float>)'. The generated destination names and the epoch values themselves are per-run and are NOT the requirement; the number of fractional digits is.

Why: a client that re-serializes, hashes, caches or diffs a listing page - or validates the response against the API shape before using it - sees a precision real EventBridge never emits. Equality against the same destination's timestamps obtained earlier from CreateApiDestination/DescribeApiDestination, or against an AWS-SDK-formatted timestamp, fails; a consumer that assumes millisecond-resolution epochs mis-parses the trailing digits. Because this surfaces on the paginated listing path, a client walking pages with NextToken sees it on every entry of every page.

Fix: the timestamp serialization used by the events ListApiDestinations response serializer when projecting each ApiDestination entry (the shared epoch-timestamp formatter the events response serializers call), not the stored state - the stored instant is fine, only its wire rendering is over-precise.

Related open issue: '20261127T145950Z-events-control-plane-responses-serialize-timestamps-with-microsecond.md' describes the same family of timestamp-precision fault across the events control plane, and its Issue-Key list even names events|ListApiDestinations|2xx->2xx|$.ApiDestinations[*].CreationTime. It does NOT own this cluster: the keys it carries for the paginated listing are pinned to the generated destination names of an earlier run (sim2real-probe-events-pgtok-a-fb832fd9 / -b-3edc90f6), so the replay key for this run's page (names sim2real-probe-events-pgtok-a-94c13c88 / -b-fa2f211e) joins nothing and the cluster replays un-owned. Filing it separately so the paginated ListApiDestinations path is re-replayed when the shared formatter is fixed.

Traces: events-list-api-destinations-next-token-length#task#8 (ListApiDestinations, HTTP 200 -> 200).

## Evidence
Replay detail for events-list-api-destinations-next-token-length#task#8 (ListApiDestinations, expected_status 200, actual_status 200, verdict mismatch, affected_count 1):

  $.ApiDestinations[Name="sim2real-probe-events-pgtok-a-94c13c88"].CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1796019160.3488033)
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-a-94c13c88"].LastModifiedTime: value_mismatch (expected '<shaped-not-asserted>', got 1796019160.3488033)
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-b-fa2f211e"].CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1796019160.355319)
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-b-fa2f211e"].LastModifiedTime: value_mismatch (expected '<shaped-not-asserted>', got 1796019160.355319)

divergence_key: service=events|ListApiDestinations|status=200->200|keys=$.ApiDestinations[...].CreationTime,...LastModifiedTime

Expected: each entry's CreationTime and LastModifiedTime is an epoch-seconds number whose fractional part does not exceed millisecond resolution (at most 3 fractional digits).
Actual: 7 fractional digits (microsecond precision) on every entry of the page.

The destination names and the epoch instants above are this run's generated values and are not part of the requirement; the fractional precision is.

## Steps to Reproduce
1. CreateApiDestination twice against the emulator, with two distinct names sharing a common prefix (plus the Connection they need).
2. Call ListApiDestinations with that NamePrefix and Limit=1, then follow NextToken, so the two destinations come back across paginated pages.
3. Inspect $.ApiDestinations[*].CreationTime and $.ApiDestinations[*].LastModifiedTime on each page: the emulator returns epoch-seconds floats with 6-7 fractional digits, where EventBridge serves at most millisecond resolution.
4. Re-replay fixture events-list-api-destinations-next-token-length, step task#8.
