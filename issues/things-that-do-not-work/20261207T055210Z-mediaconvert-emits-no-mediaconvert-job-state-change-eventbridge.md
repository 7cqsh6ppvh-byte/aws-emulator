Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mediaconvert.job-canceled-event-delivered-via-eventbridge
Issue-Shape-Id: com.amazonaws.mediaconvert#MediaConvert
Issue-Key: mediaconvert.job-canceled-event-delivered-via-eventbridge|_drain_job_statuses#38|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=10)
Issue-Commit: c3b4fa78d1145b4ffce03b3770f49cb2f4beb72e

# MediaConvert emits no "MediaConvert Job State Change" EventBridge events, so a rule targeting SQS never receives a job's ERROR event

> _Note: this issue was identified against the code base at commit `c3b4fa78d1145b4ffce03b3770f49cb2f4beb72e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateJob

## Description
This issue carries 1 root cause.

=== Cause 1 of 1: a job that changes state emits no "MediaConvert Job State Change" event onto the default EventBridge bus, so an EventBridge rule matching source aws.mediaconvert with an SQS target is never delivered anything ===

AWS: recorded behavior only — MediaConvert job state notifications are EventBridge events, not part of the MediaConvert Smithy model (smithy_query on the service shows CreateQueue/CreateJob/GetJob/CancelJob and the JobStatus enum SUBMITTED|PROGRESSING|COMPLETE|CANCELED|ERROR, and nothing that models an emitted event). AWS's documented behavior (https://docs.aws.amazon.com/mediaconvert/latest/ug/how-mediaconvert-jobs-progress.html, cited by the failing check itself) is that once a job begins processing, each state transition publishes an event to the account's default event bus with `"source": "aws.mediaconvert"`, `"detail-type": "MediaConvert Job State Change"` and a `detail` object carrying at least `jobId` (the job's Id as returned by CreateJob) and `status` (the JobStatus value just entered, e.g. "ERROR"). A rule whose EventPattern is {"source":["aws.mediaconvert"],"detail-type":["MediaConvert Job State Change"]} with an SQS queue target therefore receives one message per transition, whose Body is the EventBridge envelope containing that `detail`. Conversely a job CANCELED before it ever began processing emits no Job State Change event at all — the absence is part of the recorded behavior. The values (job id, queue name, timestamps, request ids) are per-run; the requirement is the envelope's source/detail-type and the detail.jobId/detail.status pair.

Emulator: nothing is ever delivered. The check wires the rule and target successfully (PutRule/PutTargets return FailedEntryCount 0, SetQueueAttributes with the events.amazonaws.com policy succeeds), creates a queue and a job that the emulator does drive to a terminal state, and then drains the SQS queue for the job's ERROR event — the drain loop never sees a single message and the check consumes its whole budget (reported as "Check timed out after 60.0s"). The preceding assertions in the same check did complete, so the hang is in the event poll, not in the job's own state machine: the emulator's MediaConvert job transitions publish nothing onto the EventBridge bus (or, if the publish happens, the default-bus → rule → SQS hop drops it; either way no event is observable). Because no event ever arrives, the check's second half — asserting that a job canceled before processing emits NOTHING — is never reached and its correctness is unknown.

Why: any client built on the normal MediaConvert integration pattern — an EventBridge rule on "MediaConvert Job State Change" feeding SQS/Lambda/Step Functions to react to COMPLETE or ERROR — gets total silence against the emulator. Event-driven pipelines never advance, dead-letter/alarm paths on ERROR never fire, and tests that assert an event was delivered hang until their own timeout rather than failing fast. The divergence is invisible on the control plane (GetJob reports the status fine), so it is only discovered when the asynchronous half of the workflow is exercised.

Fix: the MediaConvert job state machine's transition hook (the same code that advances a job's status — src/state.rs's job settle path in services/service-com-amazonaws-mediaconvert-mediaconvert) must publish an EventBridge event on every status change of a job that has begun processing, with source "aws.mediaconvert", detail-type "MediaConvert Job State Change" and detail {jobId, status, queue, timestamp…}, onto the account's default event bus; and the EventBridge side must route a matching rule's event to its SQS target so the message lands on the queue. A job that leaves SUBMITTED only by being canceled must publish nothing.

Traces: mediaconvert.job-canceled-event-delivered-via-eventbridge.

Related but not covering this: open issue 20261024T051247Z-mediaconvert-getjob-wrong-behavior.md (every job terminates in ERROR ~750ms and never reaches PROGRESSING/COMPLETE) is about the job's own status progression on the control plane; it does not ask for any event to be emitted, and this cause would remain after it is fixed. Open issue 20261022T040904Z-mediaconvert-queue-job-control-plane-4-fidelity-divergences.md covers queue/job control-plane rejections only.

## Evidence
Suite: simparity-behavioral-aws-v1, mediaconvert 35/39 (90%).

mediaconvert.job-canceled-event-delivered-via-eventbridge [mismatch]
  Error: Check timed out after 60.0s

  Expected: after PutRule(EventPattern={"source":["aws.mediaconvert"],"detail-type":["MediaConvert Job State Change"]}) + PutTargets(<sqs queue arn>) + the events.amazonaws.com SendMessage queue policy, submitting a job on an ACTIVE queue delivers at least one SQS message whose JSON Body has source == "aws.mediaconvert" and detail == {jobId: <that job's Id>, status: "ERROR", ...}; and a second job canceled while its queue was PAUSED contributes no message with its jobId.
  Actual: the queue stays empty — ReceiveMessage(WaitTimeSeconds=10) returns no Messages for the whole window, so _poll_for_job_event never returns and the check is killed by the harness timeout. No assertion in the check fired, i.e. PutRule/PutTargets/SetQueueAttributes all succeeded and the earlier CANCELED poll on the control plane completed; only the event delivery is missing.

Model citations: the MediaConvert Smithy model (com.amazonaws.mediaconvert#MediaConvert) models the control-plane operations and the JobStatus enum (SUBMITTED|PROGRESSING|COMPLETE|CANCELED|ERROR) but models no emitted notification — the event envelope is EventBridge's, documented at https://docs.aws.amazon.com/mediaconvert/latest/ug/how-mediaconvert-jobs-progress.html.

## Steps to Reproduce
Boot the emulator and point botocore mediaconvert, events, sqs and iam clients at it (region us-west-2).

1. sqs.create_queue(QueueName=Q); read its QueueArn via get_queue_attributes(AttributeNames=['QueueArn']).
2. events.put_rule(Name=R, EventPattern=json.dumps({"source":["aws.mediaconvert"],"detail-type":["MediaConvert Job State Change"]})); events.put_targets(Rule=R, Targets=[{"Id":"sqs-target","Arn":<queue arn>}]) — assert FailedEntryCount == 0.
3. sqs.set_queue_attributes(QueueUrl=..., Attributes={'Policy': <allow events.amazonaws.com sqs:SendMessage on the queue arn>}).
4. iam.create_role with a trust policy allowing sts:AssumeRole to Principal.Service 'mediaconvert.amazonaws.com'; mc.create_queue(Name=AQ); mc.create_job(Role=<role arn>, Queue=AQ, Settings={'Inputs':[{'FileInput':'s3://b/in.mp4'}],'OutputGroups':[{'Name':'File Group','OutputGroupSettings':{'Type':'FILE_GROUP_SETTINGS','FileGroupSettings':{'Destination':'s3://b/out/'}},'Outputs':[{'ContainerSettings':{'Container':'MP4'},'VideoDescription':{'CodecSettings':{'Codec':'H_264','H264Settings':{'RateControlMode':'QVBR','QvbrSettings':{'QvbrQualityLevel':7},'MaxBitrate':5000000,'SceneChangeDetect':'ENABLED'}}}}]}]}).
5. Poll mc.get_job(Id=<id>) until the job reaches a terminal status (the emulator reaches ERROR quickly).
6. Loop sqs.receive_message(QueueUrl=..., MaxNumberOfMessages=10, WaitTimeSeconds=10) for a bounded window. Expect at least one message whose json.loads(Body) has source 'aws.mediaconvert', detail-type 'MediaConvert Job State Change' and detail.jobId == <id> with detail.status equal to the status the job entered; observe that no message is ever received.
7. Negative half (only reachable once step 6 works): mc.create_queue(Name=PQ, Status='PAUSED'); create a job on PQ; mc.cancel_job(Id=...); after it reads CANCELED from get_job, keep draining — no message carrying that job's id may appear.
