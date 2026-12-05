Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered
Issue-Key: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered|_poll_for_event#15|Timeout|resp = sqs.receive_message(QueueUrl=queue_url, MaxNumberOfMessages=10, WaitTimeSeconds=remaining)
Issue-Commit: 5c61e8ee8ce1cc4d916c8623f704c9512c3c4ed4

# cloudwatch__ecr__ecs: the scan-on-push 'ECR Image Scan' EventBridge delivery check never reaches a verdict — no scan event is observable on a wired rule target

> _Note: this issue was identified against the code base at commit `5c61e8ee8ce1cc4d916c8623f704c9512c3c4ed4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutImage

## Description
One net-new root cause, grounded in the single failing behavioral check under the suite heading `cloudwatch__ecr__ecs` that the report does not mark as already filed or owned.

Cause 1 of 1: the ECR scan-on-push → EventBridge path produces no observable `ECR Image Scan` event, so the check that grades target-wiring (a matching rule with NO target delivers nothing; the SAME rule with a target delivers the scan event) burns its whole budget without ever reaching the leg that proves delivery works at all. Failing check: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered.

AWS: these events are AWS service behavior, not a modeled API shape — recorded behavior only (Amazon ECR User Guide, "ECR image scan events"; EventBridge rule/target semantics). On a repository created with imageScanningConfiguration.scanOnPush=true, every PutImage starts a basic scan, and when the scan reaches a terminal state ECR publishes one event onto the default EventBridge bus whose `source` is the fixed string `aws.ecr`, whose `detail-type` is the fixed string `ECR Image Scan`, and whose `detail` carries at least the member names `repository-name`, `image-digest`, `image-tags`, `scan-status` and `finding-severity-counts`. The fixed parts are those `source`/`detail-type` strings, the detail member names and the scan-status vocabulary (`COMPLETE` / `FAILED`); the repository name, digest and tag are values taken from the request and the emulator's own state, never literals from one run. A rule whose EventPattern matches that event but has NO target attached delivers nothing (ListTargetsByRule is `[]`); after PutTargets wires an SQS queue (with a queue policy allowing events.amazonaws.com for that rule ARN), the next push's terminal scan event is delivered verbatim to the queue. For a synthetic single-layer image uploaded through the raw layer-upload API, the scan terminates with scan-status `FAILED` (the check documents this as the real-AWS outcome, and grades scan-status, repository-name and image-digest against it).

Emulator: the check ends with `Error: Check timed out after 60.0s`. Nothing matching an `ECR Image Scan` event for the pushed digest is ever received on the subscribed queue, and the positive-control leg — wiring the target to the same rule and pushing a second image — never produces a delivered event either, so neither the absence leg nor the delivery leg obtains a verdict. Attribution note, stated plainly rather than overclaimed: this check's first leg is an ABSENCE proof that polls its own 200 s window before it can proceed, which already exceeds the 60 s ceiling this run granted it, so the cut-off itself is not by itself proof that the emulator published nothing — it is reported because this is the only non-owned failure in the family and because the same family's ECS task-state-change events are already known to be unpublished (open issue 20261201T043216Z-cloudwatch-ecr-ecs-a-fargate-task-s-lifecycle.md, which covers ECS Task State Change only and does not carry this check's replay key). A fixer should confirm by pushing to a scanOnPush repository and observing whether any terminal `ECR Image Scan` event reaches a wired rule target at all.

Why: scan-on-push notification is the supported way to react to image vulnerability results — gating deployments, opening tickets, failing pipelines. A client that subscribes a rule to `aws.ecr` / `ECR Image Scan` gets silence, so nothing fires on a finished or failed scan; worse, the negative contract ("a rule with no target delivers nothing") passes vacuously because nothing is ever delivered, so the target-wiring and pattern-matching behavior is untestable in either direction.

Fix: the ECR image-scan state machine's event publication — when a scan started by scanOnPush reaches a terminal state, emit one event onto the default EventBridge bus with source `aws.ecr`, detail-type `ECR Image Scan` and a detail built from the same image/scan record DescribeImageScanFindings serves (repository-name, image-digest, image-tags, scan-status, finding-severity-counts); the existing EventBridge rule-match and SQS target-dispatch path then carries it, and ListTargetsByRule/PutTargets must keep gating delivery on an attached target.

Traces: cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered.

## Evidence
Failing check cloudwatch__ecr__ecs.ecr-scan-finding-without-rule-target-not-delivered — `Error: Check timed out after 60.0s`.

Expected: (1) ListTargetsByRule on the freshly created rule returns `[]` and no `ECR Image Scan` event for the first pushed digest arrives on the queue; (2) after PutTargets wires the queue to the SAME rule, a second push yields a queue message whose body is an event with detail-type `ECR Image Scan`, detail.image-digest equal to the digest PutImage returned, detail.repository-name equal to the created repository's name, and detail.scan-status `FAILED` (the terminal status a synthetic raw-upload image deterministically produces).

Actual: no matching event is ever observable — the check is cut off while polling, and the delivery leg that would show an `ECR Image Scan` event being produced at all is never reached. The emulator serves the ECR/EventBridge/SQS calls that precede the poll (CreateRepository, InitiateLayerUpload/UploadLayerPart/CompleteLayerUpload, PutImage, PutRule, ListTargetsByRule, SetQueueAttributes, PutTargets) without error; only the event is missing.

## Steps to Reproduce
1. CreateRepository with imageScanningConfiguration={"scanOnPush": true}.
2. CreateQueue and read its QueueArn.
3. PutRule on the default bus with EventPattern {"source": ["aws.ecr"], "detail-type": ["ECR Image Scan"], "detail": {"repository-name": [<repo>]}}, State ENABLED. Confirm ListTargetsByRule returns [].
4. Push a minimal single-layer image with InitiateLayerUpload / UploadLayerPart / CompleteLayerUpload / PutImage.
5. Poll ReceiveMessage on the queue: nothing arrives (correct, no target wired).
6. SetQueueAttributes with a policy allowing events.amazonaws.com for the rule ARN, then PutTargets the queue on the same rule; ListTargetsByRule now shows 1 target.
7. Push a second, distinct image and poll ReceiveMessage for an event with detail-type `ECR Image Scan` and detail.image-digest equal to the new digest: no such event is ever delivered, so the positive control cannot distinguish "no target" from "no event".
