Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mediaconvert.job-canceled-event-delivered-via-eventbridge
Issue-Shape-Id: com.amazonaws.mediaconvert#MediaConvert
Issue-Key: mediaconvert.job-canceled-event-delivered-via-eventbridge|_drain_job_statuses#38|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=10)
Issue-Commit: 43883e3c9d4659055ccb14961b85ae84b69af978

# MediaConvert job status transitions emit no "MediaConvert Job State Change" event to EventBridge, so event-driven clients never observe job completion/failure

> _Note: this issue was identified against the code base at commit `43883e3c9d4659055ccb14961b85ae84b69af978`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateJob

## Description
Cause 1 of 1: MediaConvert never publishes job lifecycle events onto the EventBridge default bus, so a rule matching {"source":["aws.mediaconvert"],"detail-type":["MediaConvert Job State Change"]} with an SQS target receives nothing for a job that leaves the queue and reaches a terminal status.

AWS: recorded behavior only — the MediaConvert Smithy model describes only the control-plane API (CreateJob/GetJob/CancelJob) and models no eventing, so the requirement comes from the recorded behavior the check asserts and from AWS's documented job-progress eventing (https://docs.aws.amazon.com/mediaconvert/latest/ug/how-mediaconvert-jobs-progress.html): once a job begins processing on an ACTIVE queue, MediaConvert emits an event onto the account's default EventBridge bus for each status transition. Against real AWS the recording shows that event delivered through a rule to an SQS target as a notification whose envelope carries source = "aws.mediaconvert", detail-type = "MediaConvert Job State Change", and a detail object containing at least jobId (the Id returned by CreateJob) and status (the job's new status, here "ERROR"); the resource/account/region/jobId/timestamp values are per-run values that fill that envelope, not part of it. Conversely, a job canceled while it is still SUBMITTED on a PAUSED queue — i.e. one that never began processing — emits NO Job State Change event at all; that silence is also part of the recorded behavior.

Emulator: no such event is ever delivered. The check wires SQS + an EventBridge rule/target (PutRule/PutTargets report FailedEntryCount 0) and then long-polls the target queue for the ERROR event of a job submitted to an ACTIVE queue; the queue stays empty and the check is killed by the harness: "Check timed out after 60.0s" (the check's own poll window is 900s, so the hang is in the wait for an event that never arrives, not in an assertion). The emulator does drive jobs to a terminal status on its own (see open issue 20261024T051247Z-mediaconvert-getjob-wrong-behavior.md: every job terminates in ERROR shortly after CreateJob), so the status transition happens with no accompanying event — the transition is purely internal state.

Why: any client that is event-driven rather than polling — EventBridge rule to SQS/SNS/Lambda/Step Functions waiting on "MediaConvert Job State Change" to learn that a transcode finished or failed — blocks forever against the emulator. Pipelines built on completion events cannot be exercised at all, and because the emulator emits nothing, it also cannot be used to verify the complementary negative requirement (that a job canceled before it began processing emits no event): both the presence and the absence case collapse into the same observable silence.

Fix: the MediaConvert job state machine / job status-transition component (the code that advances a job's Status after CreateJob and on CancelJob) must publish to the EventBridge default bus on each transition of a job that has begun processing, with source "aws.mediaconvert", detail-type "MediaConvert Job State Change", and detail carrying jobId, status and queue, routed through the normal EventBridge rule-matching and target-delivery path (so an SQS target receives the full event envelope as the message body). Jobs that are canceled while still SUBMITTED on a PAUSED queue must emit nothing. File and line citations belong here under Traces once the owning handler is located.

Traces: mediaconvert.job-canceled-event-delivered-via-eventbridge (verdict mismatch, "Check timed out after 60.0s").

Note on the bootstrap gate: get_bootstrap_status() reports crate-style tokens (e.g. "service-com-amazonaws-mediaconvert-mediaconvert") rather than the sdkId "mediaconvert" that heads this check in the suite report, so no exact-equality join is possible; the MediaConvert crate is present and bootstrapped (26/39 mediaconvert checks pass), so this is filed as a fidelity finding.

## Evidence
Expected (real AWS, per the recording the check replays): after CreateJob on an ACTIVE queue, an SQS message arrives on the rule's target queue whose JSON body has source == "aws.mediaconvert", detail-type == "MediaConvert Job State Change", detail.jobId == the CreateJob response Job.Id, and detail.status == "ERROR" for the failing job; and NO message ever arrives whose detail.jobId is the id of the job that was canceled while SUBMITTED on a PAUSED queue.

Actual (emulator): PutRule/PutTargets succeed (FailedEntryCount 0) and the target queue's resource policy is set, but ReceiveMessage on the target queue returns no messages; the check's poll for the ERROR event never terminates and the harness aborts it: "Error: Check timed out after 60.0s" for mediaconvert.job-canceled-event-delivered-via-eventbridge. No MediaConvert-sourced event is observable on the default bus for any job status transition.

## Steps to Reproduce
1. sqs.create_queue(...) and read its QueueArn via GetQueueAttributes.
2. events.put_rule(Name=<rule>, EventPattern='{"source":["aws.mediaconvert"],"detail-type":["MediaConvert Job State Change"]}') and events.put_targets(Rule=<rule>, Targets=[{"Id":"sqs-target","Arn":<queue arn>}]) — assert FailedEntryCount == 0.
3. sqs.set_queue_attributes with a Policy allowing events.amazonaws.com to sqs:SendMessage to that queue.
4. iam.create_role with a mediaconvert.amazonaws.com trust policy; mediaconvert.create_queue(Name=<active queue>) (default ACTIVE status).
5. mediaconvert.create_job(Role=<role arn>, Queue=<active queue>, Settings=<single H_264/MP4 FILE_GROUP output>) and note Job.Id.
6. Long-poll sqs.receive_message(QueueUrl=..., MaxNumberOfMessages=10, WaitTimeSeconds=10) for an event with detail.jobId == Job.Id.
Observed: the queue never yields any message, although mediaconvert.get_job(Id=Job.Id) shows the job has already reached a terminal status. Expected: a "MediaConvert Job State Change" event from aws.mediaconvert carrying that jobId and its new status.
