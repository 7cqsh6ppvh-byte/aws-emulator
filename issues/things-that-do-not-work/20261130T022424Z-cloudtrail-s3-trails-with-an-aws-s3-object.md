Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudtrail__s3.obs-s3-2-arn-prefix-exclusion-withholds-object-data-events
Issue-Key: cloudtrail__s3.obs-s3-2-arn-prefix-exclusion-withholds-object-data-events|run#26|Timeout|time.sleep(_POLL_INTERVAL_S)
Issue-Commit: 1e02b32a3b82104f31a203094409263b128a8e87

# cloudtrail__s3: trails with an AWS::S3::Object Data selector deliver no log file under their S3KeyPrefix, so the resources.ARN StartsWith/NotStartsWith exclusion has no observable effect

> _Note: this issue was identified against the code base at commit `1e02b32a3b82104f31a203094409263b128a8e87`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEventSelectors

## Description
One net-new root cause. It is the only failing check under the `### cloudtrail__s3` heading, and the replay report marks it neither "ALREADY FILED" nor "OWNED by" an open issue.

NOTE ON RELATED WORK: open issue 20261127T115057Z-cloudtrail-events-s3-puteventselectors-refuses-an-eventbridge-event.md covers a DIFFERENT defect (PutEventSelectors refusing an EventBridge event-bus resources.type) and does not own this check; the S3-object data-event DELIVERY path described here is not covered by it. The cognito-identity delivery issues (20261129T231750Z / 20261128T010942Z) describe the same pipeline for a different service pairing; a fixer who repairs the trail log-file writer should re-replay this check too.

Cause 1 of 1: two trails on one log bucket, each created with its own S3KeyPrefix and an accepted advanced selector of eventCategory=Data + resources.type=AWS::S3::Object (one with resources.ARN StartsWith the bucket, one additionally NotStartsWith an excluded key prefix), both report IsLogging=true and then deliver ZERO objects under their key prefixes, so no S3 object data event is ever recorded and neither the inclusion nor the NotStartsWith exclusion is observable.
Failing check ids for this cause: cloudtrail__s3.obs-s3-2-arn-prefix-exclusion-withholds-object-data-events

AWS: Smithy (services/service-com-amazonaws-cloudtrail-cloudtrail-20131101) — CreateTrail(Name, S3BucketName, S3KeyPrefix, IsMultiRegionTrail, IncludeGlobalServiceEvents) returns TrailARN; PutEventSelectors(TrailName, AdvancedEventSelectors) echoes the stored selectors, with refusals InvalidEventSelectorsException (400), InvalidTrailNameException (400), TrailNotFoundException (404); GetTrailStatus(Name) reports IsLogging. AdvancedEventSelector requires FieldSelectors; AdvancedFieldSelector documents Equals as the only operator valid for readOnly/eventCategory/resources.type and StartsWith/EndsWith/NotStartsWith/NotEndsWith as the explicit prefix/suffix match operators ("Selectors don't support the use of wildcards like *"). The DELIVERY contract is recorded behavior only (CloudTrail data-event filtering and log-file reference): a logging trail with an S3KeyPrefix writes gzipped .json.gz objects under <prefix>/AWSLogs/<account-id>/CloudTrail/<region>/<yyyy>/<mm>/<dd>/ whose inflated body carries a top-level "Records" list. An S3 object data event records eventSource "s3.amazonaws.com", eventCategory "Data", eventName PutObject or GetObject, requestParameters.bucketName and requestParameters.key, and a resources entry of type "AWS::S3::Object" whose ARN is arn:aws:s3:::<bucket>/<key>. A selector of resources.ARN StartsWith [arn:aws:s3:::<bucket>/] delivers every object event in the bucket; adding NotStartsWith [arn:aws:s3:::<bucket>/<excluded-prefix>/] withholds exactly the events whose object ARN begins with that prefix and keeps all others, including ones issued after them.

Emulator: every request the check makes is answered 200 — s3 CreateBucket (log bucket and data bucket), PutBucketTagging, PutBucketPolicy, PutObject/GetObject on included/, excluded/ and barrier keys (GetObject returns the exact bytes written), cloudtrail CreateTrail with S3KeyPrefix for both trails, PutEventSelectors (the AWS::S3::Object Data selectors with StartsWith and with StartsWith+NotStartsWith are both accepted and read back field-for-field by GetEventSelectors), StartLogging and GetTrailStatus (IsLogging=true for both). But ListObjectsV2 under <prefix>/AWSLogs/ returns no .json.gz object for either the control prefix or the excluding prefix, for the whole life of the check: not one round's PutObject/GetObject pair is ever delivered on either trail, so the grading loop never completes a round and the check is killed polling ("Check timed out after 60.0s"). Nothing downstream is reachable: the control trail's record for the excluded object (its resources[].ARN and eventCategory "Data"), the excluding trail's eventSource "s3.amazonaws.com" records for the included and barrier keys, and the absence assertion that no excluded/ key leaks onto the excluding trail.

Why: a client that configures data-event logging for S3 objects and reads the trail bucket sees an account with no object activity at all, while CreateTrail, PutEventSelectors, GetEventSelectors and GetTrailStatus all report a healthy, selecting, logging trail. A consumer cannot distinguish "my ARN filter excluded everything" from "nothing is delivered", so neither the inclusion nor the NotStartsWith exclusion — the control that bounds data-event volume and cost — can be verified, and security tooling built on S3 object data events is silently blind.

Fix: the CloudTrail trail delivery pipeline in the cloudtrail service crate — the S3 log-file writer (gzip a Records batch to <S3KeyPrefix>/AWSLogs/<account>/CloudTrail/<region>/<yyyy>/<mm>/<dd>/*.json.gz, honouring each trail's own S3KeyPrefix) and the advanced-selector evaluator (eventCategory=Data, resources.type=AWS::S3::Object, resources.ARN StartsWith/NotStartsWith) — plus the s3 side emitting PutObject/GetObject as Data events with requestParameters.bucketName/key and the AWS::S3::Object resources entry.

Traces: cloudtrail__s3.obs-s3-2-arn-prefix-exclusion-withholds-object-data-events

## Evidence
Replay report, suite simparity-behavioral-aws-v1, service heading `### cloudtrail__s3`:
  [mismatch] cloudtrail__s3.obs-s3-2-arn-prefix-exclusion-withholds-object-data-events — Error: Check timed out after 60.0s
The report marks this check neither "ALREADY FILED" nor "OWNED by" any open issue.

Expected (AWS):
- Each trail delivers gzipped .json.gz objects under its own <S3KeyPrefix>/AWSLogs/<account>/CloudTrail/<region>/<yyyy>/<mm>/<dd>/ whose inflated body has a top-level "Records" list.
- Control trail (selector resources.ARN StartsWith [arn:aws:s3:::<data-bucket>/]): records for PutObject and GetObject on BOTH the included/ and excluded/ keys, each with eventCategory "Data", eventSource "s3.amazonaws.com", requestParameters.bucketName = <data-bucket>, requestParameters.key = the key, and resources[] containing type "AWS::S3::Object" with ARN arn:aws:s3:::<data-bucket>/<key>.
- Excluding trail (same selector plus NotStartsWith [arn:aws:s3:::<data-bucket>/excluded/]): records for the included/ PutObject, the included/ GetObject and the later barrier PutObject, and NO record for any key under excluded/ even after the barrier has been delivered.

Actual (emulator): all S3 data-plane calls and all CloudTrail control-plane calls return 200 (both advanced selectors are accepted and read back unchanged, both trails report IsLogging=true), and ListObjectsV2 under both <prefix>/AWSLogs/ prefixes yields no .json.gz object at all — the control trail delivers 0 records and the excluding trail delivers 0 records — so no round is ever complete on either trail and the check is killed while polling ("Check timed out after 60.0s"). The exclusion assertion is therefore never evaluated; the divergence is in event recording and log-file delivery, not in any request-level refusal.

## Steps to Reproduce
Against the booted emulator:
1. s3: CreateBucket <log-bucket>; PutBucketPolicy granting cloudtrail.amazonaws.com s3:GetBucketAcl on the bucket and s3:PutObject on arn:aws:s3:::<log-bucket>/excl/AWSLogs/<account>/* and arn:aws:s3:::<log-bucket>/ctrl/AWSLogs/<account>/*. CreateBucket <data-bucket>.
2. cloudtrail: CreateTrail(Name=<excl-trail>, S3BucketName=<log-bucket>, S3KeyPrefix="excl", IsMultiRegionTrail=false, IncludeGlobalServiceEvents=false), then PutEventSelectors(TrailName=<arn>, AdvancedEventSelectors=[{FieldSelectors=[{Field: eventCategory, Equals: [Data]}, {Field: resources.type, Equals: [AWS::S3::Object]}, {Field: resources.ARN, StartsWith: [arn:aws:s3:::<data-bucket>/], NotStartsWith: [arn:aws:s3:::<data-bucket>/excluded/]}]}]); GetEventSelectors reads it back; StartLogging; GetTrailStatus IsLogging=true.
3. cloudtrail: the same for <ctrl-trail> with S3KeyPrefix="ctrl" and only the StartsWith clause (no NotStartsWith).
4. s3: PutObject included/<k>, GetObject included/<k>, PutObject excluded/<k>, GetObject excluded/<k>, then PutObject included/barrier-<k> (all succeed; the GetObjects return the written bytes).
5. Poll s3 ListObjectsV2 on <log-bucket> with Prefix="ctrl/AWSLogs/" and Prefix="excl/AWSLogs/" and gunzip every .json.gz found. OBSERVE: no object is ever listed under either prefix, so neither trail records the PutObject/GetObject data events and the NotStartsWith exclusion cannot be observed; repeating the round does not change it.
