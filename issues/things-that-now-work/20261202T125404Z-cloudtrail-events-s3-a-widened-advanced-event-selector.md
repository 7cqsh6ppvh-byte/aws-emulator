Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudtrail__events__s3.put-events-is-logged-as-a-data-event-only-for-the-bus-a-selector-names
Issue-Key: cloudtrail__events__s3.put-events-is-logged-as-a-data-event-only-for-the-bus-a-selector-names|poll#49|AssertionError|raise AssertionError(
Issue-Commit: a7be0fc2a70d69ef9175bd91b93b87eae632cecb

# cloudtrail__events__s3: a widened advanced event selector reads back but is never applied — PutEvents data events for a bus added to resources.ARN are never delivered to the trail bucket (1 cause)

> _Note: this issue was identified against the code base at commit `a7be0fc2a70d69ef9175bd91b93b87eae632cecb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEventSelectors

## Description
Cause 1 of 1: re-calling PutEventSelectors on a logging trail to WIDEN an advanced event selector's `resources.ARN` list updates only the stored selector, not the selector the data-event delivery path evaluates. The newly named EventBridge bus produces no PutEvents data-event records in the trail's S3 bucket, even though GetEventSelectors confirms the trail now names it. Failing check: cloudtrail__events__s3.put-events-is-logged-as-a-data-event-only-for-the-bus-a-selector-names.

AWS: PutEventSelectors is modeled idempotent and replaces a trail's selector configuration wholesale (Smithy: PutEventSelectors input TrailName (required), EventSelectors, AdvancedEventSelectors; output TrailARN, EventSelectors, AdvancedEventSelectors). AWS documents that data events are not logged by default and are logged exactly for the resources an advanced event selector names, and that a selector change applies to calls made after it takes effect. In the recording the first PutEventSelectors — eventCategory=Data, resources.type=AWS::Events::EventBus, resources.ARN=[bus A] — is followed by delivery of PutEvents data-event records for bus A to the trail bucket (eventSource events.amazonaws.com, eventCategory Data, managementEvent false, a resources entry of type AWS::Events::EventBus, recipientAccountId the caller's account), and nothing for bus B. The selector is then replaced with resources.ARN=[bus A, bus B] and PutEvents continues against bus B; AWS delivers data-event records for bus B for the calls made after the widening, and still none for the calls made before it.

Emulator: the widening is accepted and reads back correctly — GetEventSelectors returns an AdvancedEventSelectors whose resources.ARN Equals list contains both bus ARNs, so the check's read-back assertion passes — but no PutEvents data event for bus B is ever written to the trail bucket. Over the whole delivery budget the trail bucket yields exactly 1 PutEvents record (the one for bus A, selected by the ORIGINAL selector), and the check fails in its poll with:
  AssertionError: no PutEvents data event for the bus once the selector names it reached the trail bucket within -60s; 1 PutEvents record(s) seen
So the stored configuration and the configuration the log-delivery evaluation uses have diverged: delivery stays pinned to whatever selector was in force when the trail started logging. (The check's earlier legs passed, so bus A delivery, the data-event record shape and the initial selector all work — only the UPDATE is not honored.)

Why: a client that enables or broadens data-event logging on a trail that is already logging gets a silent audit gap. GetEventSelectors tells it the new resource is covered, so monitoring and compliance tooling reports the trail as correctly configured, while the resource's data-plane calls are never recorded. There is no error and no status to poll — the only symptom is missing records, which is exactly the failure mode auditing exists to prevent. The inverse is equally damaging: narrowing a selector would keep logging (and billing) resources the caller just removed.

Fix: the cloudtrail service's data-event delivery/log-file-writing path and the state it reads its selector configuration from — PutEventSelectors must publish the replaced AdvancedEventSelectors into the state that the data-event matcher consults for each incoming call, rather than the matcher caching or snapshotting the selector set at StartLogging time. Evaluation must be per-call against the trail's current selector, so events for an ARN added later are matched from that point on and events that predate the widening remain unlogged.

Traces: cloudtrail__events__s3.put-events-is-logged-as-a-data-event-only-for-the-bus-a-selector-names — it passes the initial single-bus selector leg and the record-shape assertions, then fails in the poll that follows the widened PutEventSelectors.

## Evidence
Expected (AWS / recording): after PutEventSelectors replaces the trail's selector with [{Name: <name>, FieldSelectors: [{Field: "eventCategory", Equals: ["Data"]}, {Field: "resources.type", Equals: ["AWS::Events::EventBus"]}, {Field: "resources.ARN", Equals: [<bus A ARN>, <bus B ARN>]}]}], PutEvents calls made against bus B after that point are delivered to the trail's S3 bucket as data-event records (eventSource "events.amazonaws.com", eventCategory "Data", managementEvent false, resources containing an entry of type "AWS::Events::EventBus" naming bus B), while calls made against bus B BEFORE the widening remain absent.

Actual (emulator): GetEventSelectors returns the widened selector naming both bus ARNs (read-back assertion passes), but no data-event record for bus B is ever delivered. The poll exhausts its budget and asserts:
  AssertionError: no PutEvents data event for the bus once the selector names it reached the trail bucket within -60s; 1 PutEvents record(s) seen
The single record seen is the bus-A record selected by the pre-widening selector, which proves the trail, the bucket, the S3 write path and data-event matching for the originally named ARN all work. Bus names/ARNs, the record count and the budget figure are per-run values; the requirement is that a PutEventSelectors replacement takes effect for subsequent calls.

## Steps to Reproduce
1. Create an S3 bucket with the CloudTrail service bucket policy, and create two EventBridge event buses, A and B.
2. CreateTrail against that bucket, then PutEventSelectors with AdvancedEventSelectors=[{"Name": "named buses only", "FieldSelectors": [{"Field": "eventCategory", "Equals": ["Data"]}, {"Field": "resources.type", "Equals": ["AWS::Events::EventBus"]}, {"Field": "resources.ARN", "Equals": [<bus A ARN>]}]}], then StartLogging and confirm GetTrailStatus IsLogging is true.
3. Call PutEvents repeatedly against both bus A and bus B; read the trail bucket and confirm data-event records appear for bus A only.
4. Call PutEventSelectors again with the same selector but resources.ARN Equals [<bus A ARN>, <bus B ARN>].
5. Call GetEventSelectors and confirm the stored selector now names both ARNs.
6. Keep calling PutEvents against bus B and keep reading the trail bucket. Observe that no data-event record naming bus B is ever delivered, while bus A records continue — the widened selector is stored but never applied to delivery.
