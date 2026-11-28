Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered
Issue-Key: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered|_poll_for_event#15|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=remaining)
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# cloudwatch__ecr__ecs: scan-on-push produces no terminal 'ECR Image Scan' event, so the EventBridge target-wiring differential reaches no verdict

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutImage

## Description
Cause 1 of 1: an image pushed into a repository whose imageScanningConfiguration.scanOnPush is true never produces a terminal image-scan outcome that is published to the default EventBridge bus, so an EventBridge rule wired to an SQS queue never receives an 'ECR Image Scan' event and the check that compares no-target delivery against target-wired delivery is terminated by its budget without ever observing the positive control.

AWS: Smithy ImageScanningConfiguration.scanOnPush documents 'images will be scanned after being pushed' when true (ECR model, com.amazonaws.ecr#ImageScanningConfiguration), and the scan terminates in one of com.amazonaws.ecr#ScanStatus (IN_PROGRESS, COMPLETE, FAILED, UNSUPPORTED_IMAGE, ...). When the scan reaches a terminal state ECR publishes an event on the default bus with source 'aws.ecr' and detail-type 'ECR Image Scan' whose detail carries repository-name (the pushed repository's name, from the request), image-digest (the digest PutImage returned in image.imageId.imageDigest), image-tags and scan-status (the terminal ScanStatus value). A matching rule with no target delivers nothing; after PutTargets attaches an SQS queue whose queue policy allows events.amazonaws.com sqs:SendMessage for that rule ARN, the next scan's event is delivered to that queue. Recorded behavior only for the terminal status of a synthetic, raw-blob-uploaded single-layer image: the recording (and the check's own note) shows basic scanning cannot analyze it and terminates scan-status 'FAILED', not 'COMPLETE' — 'FAILED' is a modeled ScanStatus value, the repository name and digest in the detail are values taken from the request and the registry's state, not from any one run.

Emulator: the replay is cut off at the harness per-check budget ('Check timed out after 60.0s') with no verdict reached. The first observable the check waits on is an 'ECR Image Scan' message for the first pushed digest (a 200 s absence poll), and the graded observable is the same event for the second digest after the rule is wired to the queue (a 240 s poll). Nothing is ever delivered, so both polls run to exhaustion and the check never gets to assert either the absence or the delivered event's scan-status / repository-name. Hypothesis: the scan-on-push side effect of PutImage and its publication to EventBridge are simply absent in the emulator, which is the same class of gap that the open issue 20261024T014332Z-ecr-asynchronous-effects-never-occur-and-several-enforcement.md records for ECR's asynchronous effects under service token 'ecr'; that issue does not carry this check's replay key, so this finding is filed separately and should be reconciled with it.

Why: a client that gates promotion on scan results — a CI job or an EventBridge rule that fans scan outcomes to a queue, Lambda or pipeline — waits forever against the emulator. Worse, the negative case (rule with no target) is indistinguishable from the feature being missing, so emulated test suites that assert 'no event was delivered' pass for the wrong reason.

Fix: the ECR PutImage handler's scan-on-push effect (it must advance an image scan to a terminal ScanStatus) and the ECR→EventBridge publication of the 'ECR Image Scan' detail-type on the default bus, plus the EventBridge rule-matching/target-dispatch path to SQS that carries it. The effect must settle promptly rather than never, so the differential can be graded inside a client budget.

Traces: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered. Note for the fixer: the check's own polls (200 s + 240 s) exceed the 60 s per-check budget, so the only replay signal available is budget exhaustion plus the never-satisfied observable named above; confirm the fix by checking that an 'ECR Image Scan' event with scan-status FAILED and the pushed repository-name/image-digest lands in the wired queue promptly after PutImage.

## Evidence
Suite report, ### cloudwatch__ecr__ecs: '[mismatch] cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered / Error: Check timed out after 60.0s'. Expected: after events.put_targets(Rule=rule, Targets=[{Id:'t1', Arn:<queue arn>}]) and a second PutImage into a scanOnPush repository, an SQS message whose body has detail-type == 'ECR Image Scan', detail.image-digest == the digest returned by PutImage, detail.scan-status == 'FAILED' and detail.repository-name == the pushed repository name. Actual: no such message ever arrives; the check is killed at the 60 s budget with no assertion reached. The preceding negative control (rule with zero targets, asserted via list_targets_by_rule returning []) likewise observes nothing, so it cannot be distinguished from the missing effect.

## Steps to Reproduce
1. ecr.create_repository(repositoryName=R, imageScanningConfiguration={'scanOnPush': True}).
2. sqs.create_queue(QueueName=Q); read its QueueArn.
3. events.put_rule(Name=N, State='ENABLED', EventPattern={'source':['aws.ecr'],'detail-type':['ECR Image Scan'],'detail':{'repository-name':[R]}}).
4. Push a minimal single-layer image into R with initiate_layer_upload/upload_layer_part/complete_layer_upload + put_image (tag 'no-target'); poll the queue — nothing should arrive (rule has no target).
5. sqs.set_queue_attributes(Policy allowing events.amazonaws.com sqs:SendMessage on the queue for the rule ARN); events.put_targets(Rule=N, Targets=[{'Id':'t1','Arn':<queue arn>}]).
6. Push a second distinct image (tag 'with-target') and poll the queue: AWS delivers an 'ECR Image Scan' event for the new digest with scan-status 'FAILED'; the emulator delivers nothing.
