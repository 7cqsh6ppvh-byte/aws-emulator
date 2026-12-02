Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered
Issue-Key: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered|_poll_for_event#15|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=remaining)
Issue-Commit: e6bbd5ba9869f42a8daf56d547464eca39f893a0

# cloudwatch__ecr__ecs: a scanOnPush image push delivers no 'ECR Image Scan' EventBridge event, so the no-target/target differential reaches no verdict

> _Note: this issue was identified against the code base at commit `e6bbd5ba9869f42a8daf56d547464eca39f893a0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutImage

## Description
One net-new cause, in the ECR scan -> EventBridge delivery path exercised by the cloudwatch__ecr__ecs behavioral group.

Cause 1 of 1: pushing an image to a repository created with imageScanningConfiguration.scanOnPush=true never produces a scan-completion notification, so a matching EventBridge rule (source aws.ecr, detail-type "ECR Image Scan") delivers nothing to its wired SQS target and the check's positive control can never be satisfied.

AWS: Smithy (com.amazonaws.ecr): ImageScanningConfiguration.scanOnPush (default false) — "The setting that determines whether images are scanned after being pushed to a repository. If set to true, images will be scanned after being pushed"; the scan settles to one of ScanStatus = IN_PROGRESS|COMPLETE|FAILED|UNSUPPORTED_IMAGE|... (ImageScanStatus.status). The EventBridge notification itself is recorded behavior only: on a scanOnPush push, ECR emits an event with detail-type "ECR Image Scan" on the default bus whose detail carries repository-name (the pushed repository's name), image-digest (the digest PutImage returned) and scan-status (the terminal status for that image — FAILED for a synthetic single-layer image built from the raw layer-upload API, which basic scanning cannot analyze). A rule matching that pattern with NO target delivers nothing; the same rule once PutTargets wires an SQS queue (and the queue policy allows events.amazonaws.com for that rule ARN) delivers exactly that event to the queue. The variable parts above (repository name, digest, queue/rule names) come from the request and from state — only the field names, detail-type and the scan-status vocabulary are fixed.

Emulator: the ECR, EventBridge and SQS control calls all answer (CreateRepository, InitiateLayerUpload/UploadLayerPart/CompleteLayerUpload/PutImage, PutRule, ListTargetsByRule, SetQueueAttributes, PutTargets all succeed, and ListTargetsByRule correctly reports 0 then 1 target), but no 'ECR Image Scan' event is ever observable on the queue after the target is wired. The check therefore sits in its delivery polls — the 200 s negative poll and the 240 s positive poll over ReceiveMessage — and is cut off by the harness cap, reported as "Error: Check timed out after 60.0s". Because nothing is ever delivered, the emulator cannot distinguish the no-target case (where AWS also delivers nothing) from the wired case, so the differential the check exists to prove is unobservable.

Why: a client that reacts to image scanning through EventBridge — gating a deployment on scan-status, alarming on findings, or fanning the notification out to SQS/Lambda — receives nothing at all, and sees a rule it believes is correctly wired (its target reads back from ListTargetsByRule) that produces no events. Negative-control tests of rule/target wiring also pass vacuously, since absence of delivery is the emulator's behavior in every case.

Fix: the ECR image-scan lifecycle behind PutImage for a repository with scanOnPush=true (drive the scan to a terminal ScanStatus) and the emission of the resulting 'ECR Image Scan' event into the EventBridge default-bus dispatcher, so matching rules with targets receive it. Related open issue that does NOT cover this check: 20261024T014332Z-ecr-asynchronous-effects-never-occur-and-several-enforcement.md (service ecr) covers the DescribeImageScanFindings read path and other ECR async effects, not the EventBridge notification exercised here; 20261201T043216Z-cloudwatch-ecr-ecs-a-fargate-task-s-lifecycle.md covers the analogous 'ECS Task State Change' event, not the ECR scan event.

Traces: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered.

## Evidence
Failing check cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered — verdict [mismatch], "Error: Check timed out after 60.0s".

Expected (AWS): after PutTargets wires the SQS queue to the rule matching {"source":["aws.ecr"],"detail-type":["ECR Image Scan"],"detail":{"repository-name":[<repo>]}}, a ReceiveMessage poll yields a message whose JSON body has detail-type == "ECR Image Scan", detail.image-digest == the digest PutImage returned for the second push, detail.repository-name == the pushed repository name, and detail.scan-status == "FAILED" for this synthetic image. Before wiring, the same poll yields no such message.

Actual (emulator): the queue yields no message matching that predicate in either phase. ListTargetsByRule correctly returns [] before PutTargets and one target after, and every ECR/SQS/EventBridge control call returns 2xx, but no 'ECR Image Scan' event is delivered, so both the 200 s negative poll and the 240 s positive poll run to their budget and the check is terminated at the harness cap with no verdict on the target-wiring differential.

## Steps to Reproduce
1. ecr.create_repository(repositoryName=R, imageScanningConfiguration={"scanOnPush": True}).
2. sqs.create_queue(QueueName=Q); read its QueueArn via get_queue_attributes.
3. events.put_rule(Name=N, State="ENABLED", EventPattern={"source":["aws.ecr"],"detail-type":["ECR Image Scan"],"detail":{"repository-name":[R]}}); confirm list_targets_by_rule(Rule=N)["Targets"] == [].
4. Push a minimal single-layer image to R with initiate_layer_upload / upload_layer_part / complete_layer_upload / put_image; poll sqs.receive_message on Q — nothing should arrive (no target).
5. sqs.set_queue_attributes(QueueUrl=Q, Attributes={"Policy": <allow events.amazonaws.com sqs:SendMessage with aws:SourceArn = the rule ARN>}) and events.put_targets(Rule=N, Targets=[{"Id":"t1","Arn":<queue arn>}]).
6. Push a second, distinct image to R and poll sqs.receive_message on Q for a body with detail-type "ECR Image Scan" and detail.image-digest equal to the second push's digest: on AWS the event arrives with detail.scan-status "FAILED" and detail.repository-name R; against the emulator no message ever arrives and the poll exhausts its budget.
