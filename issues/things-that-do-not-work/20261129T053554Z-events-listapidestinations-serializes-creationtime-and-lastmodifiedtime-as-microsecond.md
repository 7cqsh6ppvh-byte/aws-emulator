Issue-Source: trace-sweep-divergence
Issue-Trace: events-list-api-destinations-next-token-length
Issue-Step: task#8
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: events-list-api-destinations-next-token-length
Issue-Shape-Id: com.amazonaws.eventbridge#AWSEvents
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-a-808bb24d"].CreationTime
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-a-808bb24d"].LastModifiedTime
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-b-806e1c1e"].CreationTime
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-b-806e1c1e"].LastModifiedTime
Issue-Commit: d7fcb9d0693e1315fb6e8f7a5576a859a9b27d34

# events: ListApiDestinations serializes CreationTime and LastModifiedTime as microsecond-precision epoch floats

> _Note: this issue was identified against the code base at commit `d7fcb9d0693e1315fb6e8f7a5576a859a9b27d34`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListApiDestinations

## Description
One replayed divergence cluster, 1 root cause. ListApiDestinations renders every entry's timestamp members with sub-millisecond precision.

Cause 1 of 1: the ApiDestination entries returned by ListApiDestinations carry CreationTime and LastModifiedTime serialized as the raw clock reading, an epoch-seconds number with 6-7 fractional digits.
AWS: Smithy (services/service-com-amazonaws-eventbridge-awsevents/smithy-model/com-amazonaws-eventbridge-awsevents.json) - service com.amazonaws.eventbridge#AWSEvents, protocol awsJson1_1; ListApiDestinations.output.ApiDestinations targets ApiDestinationResponseList of ApiDestination, whose members CreationTime and LastModifiedTime both target com.amazonaws.eventbridge#Timestamp (type timestamp, no timestampFormat override), so the wire encoding is awsJson1_1's default epoch-seconds number. The fractional precision real EventBridge serves on these members is at most milliseconds - recorded behavior only for that limit; the model states only the type. The requirement here is the SHAPE of the value (an epoch-seconds number whose fractional part does not exceed millisecond resolution), never the particular instant: the fixture asserts the value as '<shaped-not-asserted>' precisely because the clock reading itself is a per-run value.
Emulator: returns each listed destination's CreationTime and LastModifiedTime with microsecond precision, e.g. 1795930357.3584719 and 1795930357.363657 for the two destinations the fixture creates. HTTP status matches (200 expected, 200 actual); only the timestamp encoding diverges, on every element of the ApiDestinations list.
Why: a client that re-serializes, hashes, caches or diffs these values, or validates the response against the API shape, sees a precision real EventBridge never emits. Equality against a value it previously stored, or against an AWS-SDK/CloudTrail-formatted timestamp for the same destination, fails; a consumer that assumes millisecond-resolution epochs mis-parses the trailing digits. Because the fault is in the list projection, it affects every destination a paginated listing walks, not just one.
Fix: the timestamp serialization used by the events ListApiDestinations response serializer (shared with the other events control-plane response serializers) - the value must be rounded/truncated to at most millisecond resolution before it is written.
Traces: events-list-api-destinations-next-token-length#task#8 (ListApiDestinations, HTTP 200 both sides, both listed destinations affected).

Relation to an already-open issue: open issue 20261127T145950Z-events-control-plane-responses-serialize-timestamps-with-microsecond.md describes the same family of fault and already lists this fixture step under its Traces, but its recorded replay keys for the name-indexed ListApiDestinations cluster are pinned to generated destination names from an earlier run (sim2real-probe-events-pgtok-a-fb832fd9 / -b-3edc90f6). This run's names differ (sim2real-probe-events-pgtok-a-808bb24d / -b-806e1c1e), so the cluster was reported as owned by nothing and is filed here with a replay key that matches it. A fixer closing the other issue should re-replay this fixture too; if the shared serializer fix lands there, this cluster closes with it.

## Evidence
Replay detail (ListApiDestinations, fixture events-list-api-destinations-next-token-length, step task#8, expected HTTP 200, actual HTTP 200):
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-a-808bb24d"].CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1795930357.3584719)
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-a-808bb24d"].LastModifiedTime: value_mismatch (expected '<shaped-not-asserted>', got 1795930357.3584719)
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-b-806e1c1e"].CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1795930357.363657)
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-b-806e1c1e"].LastModifiedTime: value_mismatch (expected '<shaped-not-asserted>', got 1795930357.363657)

Expected: an epoch-seconds number whose fractional part carries at most millisecond resolution (3 fractional digits), for every ApiDestinations element.
Actual: 7 fractional digits (microsecond/sub-microsecond precision) on every element.
The destination names and the epoch instants above are per-run values from this replay and are not part of the requirement; the requirement is the fractional precision of the serialized Timestamp. No error code or message is involved - the status is 200 on both sides.

## Steps to Reproduce
1. CreateConnection, then CreateApiDestination twice against that connection (two distinct names) so a listing returns more than one entry.
2. Call ListApiDestinations with a NamePrefix matching both (optionally with Limit=1 and then the returned NextToken, as the fixture does).
3. Inspect $.ApiDestinations[*].CreationTime and $.ApiDestinations[*].LastModifiedTime: the emulator returns epoch-seconds numbers with 6-7 fractional digits, e.g. 1795930357.3584719, where EventBridge serves at most millisecond resolution.
4. Re-replay fixture events-list-api-destinations-next-token-length, step task#8.
