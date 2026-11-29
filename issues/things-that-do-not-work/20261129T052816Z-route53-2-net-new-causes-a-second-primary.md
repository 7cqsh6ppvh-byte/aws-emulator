Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: route53.route53-second-primary-failover-record-in-the-same-group-rejected route53.route53-traffic-policy-instance-records-are-served-and-withdrawn
Issue-Shape-Id: com.amazonaws.route53#AWSDnsV20130401
Issue-Key: route53.route53-second-primary-failover-record-in-the-same-group-rejected|_error#11|AssertionError|raise AssertionError(
Issue-Key: route53.route53-traffic-policy-instance-records-are-served-and-withdrawn|run#17|KeyError|assert len(materialized[0]["ResourceRecords"]) == 1, (
Issue-Commit: 9fba1bedce7529594295df90c82bc2934b843171

# route53: 2 net-new causes — a second PRIMARY in an established failover group is accepted instead of refused with InvalidChangeBatch, and a traffic policy instance's materialized record set carries no ResourceRecords

> _Note: this issue was identified against the code base at commit `9fba1bedce7529594295df90c82bc2934b843171`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ChangeResourceRecordSets

## Description
Two net-new control-plane causes in the route53 crate.

Cause 1 of 2: CREATE of a second PRIMARY failover record at a name that already has one succeeds with HTTP 200 instead of being refused.
AWS: ChangeResourceRecordSets validates the whole change batch and makes all or none of the changes. A failover group holds exactly one PRIMARY — Smithy ResourceRecordSet.Failover: "To configure failover, you add the Failover element to two resource record sets. For one resource record set, you specify PRIMARY as the value for Failover; for the other resource record set, you specify SECONDARY." A CREATE that adds a second PRIMARY at the same Name and Type is refused with the modelled error InvalidChangeBatch (client error, HTTP 400) whose Message is the bracketed single-element messages list:
  [RRSet with DNS name <Name>, type <Type>, SetIdentifier <SetIdentifier>, and marked  as  PRIMARY cannot be created because a failover RRSet with the same name and type has already been marked as primary,]
The fixed text is everything outside the placeholders, including the double spaces in "marked  as  PRIMARY", the trailing comma before the closing bracket and the enclosing square brackets; the variable parts are the record set's Name (fully qualified, with trailing dot), its Type and its SetIdentifier, all taken from the rejected change in the request. Nothing in the zone changes.
Emulator: the call returns HTTP 200 with a normal ChangeInfo (Status PENDING, a /change/<id> Id) and the second PRIMARY is created, so a zone can hold two PRIMARY records in one failover group and the refusal class does not exist.
Why: a client that relies on Route 53 to reject an inconsistent failover group silently ends up with two primaries, which makes the group's DNS answer non-deterministic, and its error handling for InvalidChangeBatch is never exercised; the accepted record is also never cleaned up because the client believes the change was rejected.
Fix: the ChangeResourceRecordSets handler's change-batch validation — add the failover-group consistency rule (at most one PRIMARY per Name+Type group) and emit InvalidChangeBatch with the message template above, rejecting the whole batch.
Traces: route53.route53-second-primary-failover-record-in-the-same-group-rejected

Cause 2 of 2: the record set a traffic policy instance materializes is returned without its ResourceRecords member.
AWS: Smithy ResourceRecordSet.TrafficPolicyInstanceId: "When you create a traffic policy instance, Amazon Route 53 automatically creates a resource record set. TrafficPolicyInstanceId is the ID of the traffic policy instance that Route 53 created this resource record set for." For a RULE-typed (e.g. weighted) policy, ListResourceRecordSets shows exactly ONE opaque record set at the instance's Name, tagged with TrafficPolicyInstanceId, carrying no Weight or SetIdentifier and holding exactly one placeholder resource record — ResourceRecords is present with one element (ResourceRecords has @length min 1, so a non-alias record set always has at least one).
Emulator: the materialized record set is listed and is correctly tagged with the instance id, but the response omits ResourceRecords entirely — reading it raises KeyError: 'ResourceRecords'.
Why: any client that walks ListResourceRecordSets and reads the record data of a non-alias record set (zone exporters, drift detectors, IaC tools, the AWS CLI's own output shaping) crashes or reports an empty record on a record set AWS always populates; the instance's materialization cannot be verified through the API.
Fix: the CreateTrafficPolicyInstance state transition must store the placeholder resource record on the record set it materializes, and the ListResourceRecordSets serializer must emit ResourceRecords for it.
Traces: route53.route53-traffic-policy-instance-records-are-served-and-withdrawn

## Evidence
Cause 1 — route53.route53-second-primary-failover-record-in-the-same-group-rejected.
Setup: a failover group at failover.<zone> holding SetIdentifier 'p' Failover=PRIMARY with a HealthCheckId and SetIdentifier 's' Failover=SECONDARY, already INSYNC and demonstrably resolving to the PRIMARY. Then CREATE of SetIdentifier 'p2', Failover=PRIMARY, same Name and Type, also carrying a HealthCheckId.
Expected (AWS): HTTP 400, Error.Code = InvalidChangeBatch, Error.Message =
  [RRSet with DNS name failover.<zone>., type A, SetIdentifier p2, and marked  as  PRIMARY cannot be created because a failover RRSet with the same name and type has already been marked as primary,]
Actual (emulator), verbatim from the replay:
  AssertionError: the call was expected to be REFUSED and instead succeeded, returning {'ResponseMetadata': {'HTTPStatusCode': 200, 'HTTPHeaders': {'content-type': 'application/xml', ...}, 'RetryAttempts': 0}, 'ChangeInfo': {'Id': '/change/<id>', 'Status': 'PENDING', 'SubmittedAt': <timestamp>}}; whatever it created now exists and was never registered for cleanup
(the id and timestamp are per-run values, not part of the requirement.)

Cause 2 — route53.route53-traffic-policy-instance-records-are-served-and-withdrawn.
Setup: CreateTrafficPolicy with a weighted RULE document (two value endpoints, weights 255 and 0), then CreateTrafficPolicyInstance at tpi.<zone> with TTL=1; the instance reaches State=Applied and ListResourceRecordSets returns exactly one A record set at that name tagged with TrafficPolicyInstanceId = the instance id.
Expected (AWS): that record set carries ResourceRecords with exactly one placeholder element.
Actual (emulator), verbatim from the replay:
  assert len(materialized[0]["ResourceRecords"]) == 1, (
  KeyError: 'ResourceRecords'
The member is absent from the serialized record set.

## Steps to Reproduce
Cause 1:
1. CreateHostedZone for a public zone; CreateHealthCheck.
2. ChangeResourceRecordSets UPSERT two A record sets at failover.<zone>: SetIdentifier 'p' with Failover=PRIMARY, TTL 1, one ResourceRecord and HealthCheckId; SetIdentifier 's' with Failover=SECONDARY and one ResourceRecord. Wait for INSYNC.
3. ChangeResourceRecordSets with a single CREATE of an A record set at the SAME Name and Type, SetIdentifier 'p2', Failover=PRIMARY, with a HealthCheckId.
4. Expected HTTP 400 InvalidChangeBatch with the quoted message; observed HTTP 200 and the record created.

Cause 2:
1. CreateTrafficPolicy with AWSPolicyFormatVersion 2015-10-01, RecordType A, a StartRule of RuleType weighted over two value endpoints.
2. CreateTrafficPolicyInstance(HostedZoneId, Name=tpi.<zone>, TTL=1, TrafficPolicyId, TrafficPolicyVersion); poll GetTrafficPolicyInstance until State=Applied.
3. ListResourceRecordSets(HostedZoneId) and read the single A record set at that name: it has TrafficPolicyInstanceId but no ResourceRecords member at all.
