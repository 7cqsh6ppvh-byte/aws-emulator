Issue-Source: trace-sweep-divergence
Issue-Trace: events-list-api-destinations-next-token-length
Issue-Step: task#8
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: events-list-api-destinations-next-token-length
Issue-Shape-Id: com.amazonaws.eventbridge#AWSEvents
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-a-d9dab2fd"].CreationTime
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-a-d9dab2fd"].LastModifiedTime
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-b-fa396662"].CreationTime
Issue-Key: events|ListApiDestinations|2xx->2xx|$.ApiDestinations[Name="sim2real-probe-events-pgtok-b-fa396662"].LastModifiedTime
Issue-Commit: d0529f3f22c3aa34d32ed1775841aa36a54e6e64

# events: ListApiDestinations emits ApiDestination CreationTime/LastModifiedTime at microsecond precision

> _Note: this issue was identified against the code base at commit `d0529f3f22c3aa34d32ed1775841aa36a54e6e64`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListApiDestinations

## Description
One root cause, 1 of 1.

Cause 1 of 1: the ListApiDestinations success response serializes ApiDestination.CreationTime and ApiDestination.LastModifiedTime as epoch-seconds numbers carrying microsecond (6-7 fractional digit) resolution, on every element of the returned list.

AWS: EventBridge speaks awsJson1_1, whose default timestamp encoding is epoch-seconds (Smithy: service com.amazonaws.eventbridge#AWSEvents). ListApiDestinations.output.ApiDestinations targets ApiDestinationResponseList of ApiDestination; Smithy: ApiDestination.CreationTime -> Timestamp (type timestamp, "A time stamp for the time that the API destination was created.") and ApiDestination.LastModifiedTime -> Timestamp ("A time stamp for the time that the API destination was last modified."). The operation models no client error at all (errors: InternalException only), so nothing about this cluster is an error-shape question: the status is HTTP 200 on both sides and only the serialized value shape diverges. The model fixes the type but not the fractional resolution; the resolution real EventBridge puts on the wire for these members is at most milliseconds -- recorded behavior only for that limit, taken from the recorded 200 response whose epoch-seconds values do not exceed millisecond resolution. No error code or error message is involved in this cluster.

Emulator: answers HTTP 200 but writes the raw clock reading straight into the JSON number, with 6-7 fractional digits, on both timestamp members of every list element. Replay reports, per element keyed by Name: "$.ApiDestinations[Name=\"<destination-name>\"].CreationTime: value_mismatch (expected '<shaped-not-asserted>', got <epoch float with 7 fractional digits>)" and the same for .LastModifiedTime. The fixture asserts the SHAPE of the value and not the instant, so the instant is not the finding -- the precision is. The particular numbers and the generated destination names in this run are per-run values and are not part of the requirement.

Why: a client that re-serializes, hashes, caches or diffs a destination listing, or that validates the response against the API shape, sees a precision real EventBridge never emits. Equality against a value the client previously stored from CreateApiDestination/DescribeConnection, or against an AWS-SDK- or CloudTrail-rendered timestamp, fails; a consumer assuming millisecond-resolution epochs mis-parses the trailing digits; and a paginating client that keys cached pages on these values sees spurious change between pages.

Fix: the timestamp serializer on the events ListApiDestinations response path -- the shared control-plane epoch-seconds timestamp formatting that the ApiDestination list-element serializer inherits -- must truncate/round to at most millisecond resolution before emitting the number, for CreationTime and LastModifiedTime alike.

Relation to already-open issues: 20261127T145950Z-events-control-plane-responses-serialize-timestamps-with-microsecond.md describes this same class of fault across the events control plane, and 20261128T161252Z-events-listapidestinations-serializes-api-destination-timestamps-with-microsecond.md was filed for this very fixture step. Neither owns this replay cluster: the replay reports owned_by [] for it, because both of those issues pin their replay keys to the per-run generated destination names of an EARLIER recording (…-a-d3d0b164 / …-b-13ffa505 and …-a-fb832fd9 / …-b-3edc90f6), whereas this run's cluster is keyed on …-a-d9dab2fd / …-b-fa396662. Their replay pointers therefore do not cover this step; this issue carries its replay key so the cluster is re-replayed when the fix lands.

Traces: events-list-api-destinations-next-token-length#task#8 (ListApiDestinations, HTTP 200 expected and HTTP 200 actual).

## Evidence
Replay cluster divergence_key = service=events|ListApiDestinations|status=200->200|keys=$.ApiDestinations[...].CreationTime,$.ApiDestinations[...].LastModifiedTime
fixture_id events-list-api-destinations-next-token-length, step_key task#8, verdict mismatch, expected_status 200, actual_status 200, affected_count 1, owned_by [] (no open issue carries this replay key), stub_path "" (the operation is implemented).

Detail exactly as returned by the replay:
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-a-d9dab2fd"].CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1795887851.9469264)
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-a-d9dab2fd"].LastModifiedTime: value_mismatch (expected '<shaped-not-asserted>', got 1795887851.9469264)
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-b-fa396662"].CreationTime: value_mismatch (expected '<shaped-not-asserted>', got 1795887851.952626)
  $.ApiDestinations[Name="sim2real-probe-events-pgtok-b-fa396662"].LastModifiedTime: value_mismatch (expected '<shaped-not-asserted>', got 1795887851.952626)

Expected: for every ApiDestination in the 200 body, an awsJson1_1 epoch-seconds number for CreationTime and LastModifiedTime whose fractional part does not exceed millisecond resolution.
Actual: an epoch-seconds number with 6-7 fractional digits on both members of every list element.

No HTTP status, error code or error message diverges here -- both sides are HTTP 200 and ListApiDestinations models no client error. The destination names, the account/region inside the ARNs and the instants themselves are per-run values and are not requirements; the requirement is the serialized fractional resolution of ApiDestination.CreationTime and ApiDestination.LastModifiedTime.

## Steps to Reproduce
1. CreateConnection, then CreateApiDestination twice against that connection, using two distinct names that share a common NamePrefix.
2. Call ListApiDestinations with that NamePrefix (optionally with Limit/NextToken, as the fixture does while exercising the NextToken length bound).
3. Inspect $.ApiDestinations[*].CreationTime and $.ApiDestinations[*].LastModifiedTime in the HTTP 200 body: the emulator returns epoch-seconds floats with 6-7 fractional digits, where real EventBridge serializes at most millisecond resolution.
4. Re-replay fixture events-list-api-destinations-next-token-length, step task#8, to confirm the fix.
