Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudtrail__events__s3.put-events-is-logged-as-a-data-event-only-for-the-bus-a-selector-names
Issue-Key: cloudtrail__events__s3.put-events-is-logged-as-a-data-event-only-for-the-bus-a-selector-names|poll#49|AssertionError|raise AssertionError(
Issue-Commit: b99741aca46d012455e5bb97a30211cc2a10a209

# cloudtrail__events__s3: a widened PutEventSelectors never takes effect — PutEvents to a newly named event bus is still not logged as a data event, while the originally named bus is

> _Note: this issue was identified against the code base at commit `b99741aca46d012455e5bb97a30211cc2a10a209`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEventSelectors

## Description
This issue carries ONE net-new root cause. The grounding check was NOT marked ALREADY FILED or OWNED by the replay report. The open issues 20261206T061242Z-cloudtrail-s3-a-logging-trail-with-an-aws--r3.md and 20261206T115710Z-cloudtrail-stepfunctions-a-logging-trail-with-an-aws.md are adjacent (there a logging trail delivers NO log file at all for an advanced data-event selector) but do not carry this replay key, and here delivery demonstrably works for the first selector — only a later update to the selector is ignored; they are named only for the neighbourhood.

Cause 1 of 1: an AdvancedEventSelectors update applied to an already-logging trail is stored and reported but is not used when deciding whether a subsequent call is a data event, so resources named only by the NEW selector are never logged.
AWS: PutEventSelectors "Configures event selectors (also referred to as basic event selectors) or advanced event selectors for your trail ... If you apply AdvancedEventSelectors to a trail, any existing EventSelectors are overwritten" (Smithy: CloudTrail PutEventSelectors, input TrailName required, AdvancedEventSelectors; output echoes AdvancedEventSelectors). The selector that is in force for an event is the one configured at the time of the call: after a PutEventSelectors that adds a resources.ARN Equals value for a second EventBus ARN, EventBridge PutEvents to that bus is logged to the trail as a data event with eventSource events.amazonaws.com, eventCategory "Data", managementEvent false and a resources entry of type AWS::Events::EventBus; PutEvents to a bus no selector names is not logged. Fixed text here is the member/field names and the literals events.amazonaws.com, "Data" and AWS::Events::EventBus; the variable parts (bus ARNs, account id, region, trail name) come from the request and state. Recorded behavior only for the delivery latency.
Emulator: with a selector naming bus A only, PutEvents to A is delivered to the trail's S3 bucket as a correct data event (eventSource events.amazonaws.com, eventCategory Data, managementEvent false, resources type AWS::Events::EventBus) and PutEvents to bus B is correctly withheld — and the delivery is observable immediately after the call. PutEventSelectors is then called again with resources.ARN Equals [A, B]; GetEventSelectors echoes both ARNs, so the update is stored. A subsequent PutEvents to bus B still produces no record at all: the trail bucket holds exactly 1 PutEvents record (the bus-A one) and none naming B. The decision path keeps using the selector snapshot taken when logging started instead of re-reading the trail's current selectors.
Why: a client that turns data-event logging on for a resource mid-flight — the normal operational pattern, narrow first and widen when an incident needs it — sees GetEventSelectors confirm the change while the trail silently logs nothing for the newly selected resource. The audit gap is invisible: no error, no empty-result signal, just missing evidence.
Fix: CloudTrail's data-event decision/delivery path must consult the trail's live selector set per event rather than a snapshot — services/service-com-amazonaws-cloudtrail-cloudtrail-20131101/src/ops/put_event_selectors.rs must publish the updated AdvancedEventSelectors to the running trail (and StartLogging must not pin them), so the matcher that classifies events.amazonaws.com PutEvents against resources.ARN sees the current set.
Traces: cloudtrail__events__s3.put-events-is-logged-as-a-data-event-only-for-the-bus-a-selector-names

## Evidence
Check cloudtrail__events__s3.put-events-is-logged-as-a-data-event-only-for-the-bus-a-selector-names:
  expected: after PutEventSelectors widens the trail's AdvancedEventSelectors to resources.ARN Equals [<bus-A-arn>, <bus-B-arn>] (confirmed by GetEventSelectors, which the check asserts and which PASSED), a PutEvents to bus B reaches the trail's S3 bucket as a data event naming <bus-B-arn> under resources type AWS::Events::EventBus
  actual:   AssertionError: no PutEvents data event for the bus once the selector names it reached the trail bucket within -60s; 1 PutEvents record(s) seen
  location: poll(...) raise, check file lines 226 / 272

The first leg passed in full: with the selector naming bus A only, the bus-A data event was present in the trail bucket on the first read after the send (the check's poll deadline had already elapsed, so it got exactly one send-then-read iteration), and the record satisfied eventSource == 'events.amazonaws.com', eventCategory == 'Data', managementEvent is False, 'AWS::Events::EventBus' in resource types and recipientAccountId == the account. The same single send-then-read iteration after widening found no record for bus B, so delivery is prompt for a selector in force and absent for a selector just added. Note the harness budget was negative (the per-check wall clock left < 120 s), so the second leg had no retry window; the asymmetry against the prompt first-leg delivery is the grounding evidence.

## Steps to Reproduce
1. s3:CreateBucket + PutBucketPolicy allowing cloudtrail.amazonaws.com GetBucketAcl/PutObject for the trail ARN.
2. events:CreateEventBus twice -> bus A and bus B; note both EventBusArn values.
3. cloudtrail:CreateTrail (S3BucketName = that bucket, IsMultiRegionTrail=false, IncludeGlobalServiceEvents=false), then PutEventSelectors with an AdvancedEventSelectors entry whose FieldSelectors are eventCategory Equals [Data], resources.type Equals [AWS::Events::EventBus] and resources.ARN Equals [<bus-A-arn>]; StartLogging; confirm GetTrailStatus IsLogging is true.
4. events:PutEvents one entry to bus A and one to bus B; read the trail's log files from the bucket -> a PutEvents data event for bus A appears, none for bus B (correct).
5. cloudtrail:PutEventSelectors again with resources.ARN Equals [<bus-A-arn>, <bus-B-arn>]; GetEventSelectors confirms both ARNs.
6. events:PutEvents to bus B, then read new log files from the bucket. Observe no PutEvents record naming <bus-B-arn> is ever written, while a send to bus A continues to be logged.
