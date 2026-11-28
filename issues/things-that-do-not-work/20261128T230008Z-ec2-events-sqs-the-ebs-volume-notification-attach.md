Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__events__sqs.xsvc-ec2-1-attach-and-detach-emit-no-volume-notification-unlike-create
Issue-Key: ec2__events__sqs.xsvc-ec2-1-attach-and-detach-emit-no-volume-notification-unlike-create|_drain#28|Timeout|msgs = sqs.receive_message(QueueUrl=url, MaxNumberOfMessages=10,
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# ec2__events__sqs: the EBS Volume Notification attach/detach negative still never reaches a verdict — the check is killed by its 60 s bound

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateVolume

## Description
Cause 1 of 1: the EBS-volume eventing differential cannot be graded against this emulator — the check is terminated by the harness after 60.0 s with no frame reported, so none of the "EBS Volume Notification" requirements are ever evaluated. Failing check: ec2__events__sqs.xsvc-ec2-1-attach-and-detach-emit-no-volume-notification-unlike-create.

AWS: Smithy (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json) declares CreateVolume with `errors: []` and no event schema — AttachVolume/DetachVolume likewise — so the eventing contract is recorded behavior only. What the recording shows: CreateVolume publishes exactly ONE EventBridge envelope with source "aws.ec2" and detail-type "EBS Volume Notification", whose detail.event is "createVolume", detail.result is "available", detail.cause is the empty string and detail.request-id is the non-empty request id of that CreateVolume call, and whose `resources` list holds the volume's ARN. A SUCCESSFUL AttachVolume and a successful DetachVolume publish NO EBS Volume Notification at all: for a volume created, attached and detached, a rule matching only {source, detail-type} delivers exactly the set {createVolume}, while a rule additionally pinned to detail {"event": ["attachVolume"]} delivers nothing for that volume — and re-patterning that pinned rule to "createVolume" makes it start delivering, which is what proves the rule was live rather than broken.

Emulator: the replay's only signal is `Error: Check timed out after 60.0s`, with no traceback frame, so which barrier fails to clear is not determinable from the replay alone. The check's own barriers are generously budgeted (600 s for the instance reaching "running", 300 s for each delivery poll, 300 s for the attach/detach state transitions), so the whole scenario — VPC and subnet, a t3.micro launched from the AMI the SSM public parameter resolves, two queues and two rules, then create/attach/detach plus a barrier volume and the re-patterning repair — must complete inside the 60 s the harness allows, and against this emulator it does not. Consequently every requirement above (the single createVolume envelope, result "available", empty cause, non-empty request-id, the volume ARN in `resources`, the silence of attach and detach, the pinned rule's silence and its repair) is ungraded: the emulator's silence on attach/detach is indistinguishable from EBS volume eventing not working at all.

Why: a client that keys EBS automation off volume notifications waits forever for the createVolume event, and a client that relies on attach/detach being silent cannot verify that contract — a "no event was emitted" assertion passes vacuously for the wrong reason, which leaves the whole eventing surface untestable. A scenario that AWS completes in seconds not completing inside a minute is itself a fidelity defect for any caller driving this flow under a timeout.

Fix: EC2's volume-lifecycle event emission into the EventBridge bus and the latency of the path this flow drives — the CreateVolume handler must publish one "EBS Volume Notification" envelope (detail.event createVolume, result "available", empty cause, the call's request id, the volume ARN as the one entry of `resources`) while AttachVolume and DetachVolume publish none on success, and the create/attach/detach/instance-run barriers must settle quickly enough for the flow to reach its verdict.

Previously resolved issue covering this same check, which does NOT cover this failure: issues/things-that-now-work/20261116T003513Z-ec2-events-sqs-no-ebs-volume-notification-reaches.md was closed with a Resolution arguing the publication works in-tree and that the 60 s expiry is the check's own wall clock spent on long-polling receives of queues that can receive nothing further (replay key frame `_drain#28`, inside sqs.receive_message). The check still times out at 60.0 s in this replay, and the current report gives no frame, so that reading cannot be confirmed from the replay: a fixer should start from that Resolution's two in-tree reproductions, re-run this check id end to end under the 60 s bound, and either show every barrier clearing inside it or fix whichever one does not.

Traces: ec2__events__sqs.xsvc-ec2-1-attach-and-detach-emit-no-volume-notification-unlike-create.

## Evidence
From the behavioral replay (### ec2__events__sqs):

[mismatch] ec2__events__sqs.xsvc-ec2-1-attach-and-detach-emit-no-volume-notification-unlike-create
Error: Check timed out after 60.0s

Expected (recorded AWS behavior, as the check asserts it):
- Unpinned rule {"source":["aws.ec2"],"detail-type":["EBS Volume Notification"]}: for the subject volume the delivered set of detail.event values is exactly ["createVolume"] — the successful AttachVolume and DetachVolume add nothing.
- Every delivered envelope has (detail.event, detail.result, detail.cause) == ("createVolume", "available", "") and a non-empty detail.request-id, with the volume's ARN in `resources`.
- Rule pinned to detail {"event":["attachVolume"]}: delivers nothing for the volume; re-patterning it to "createVolume" makes it deliver.
- The whole flow reaches that verdict inside the check's 60 s harness bound (its internal budgets are 600 s for the instance reaching "running", 300 s per delivery poll and 300 s per attach/detach transition).

Actual (emulator): the check is killed by the harness at 60.0 s with no frame reported, so no envelope assertion, neither negative, and the re-patterning repair are graded at all. Hosts, ports, queue names, volume ids and request ids in this flow are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Create a VPC (10.93.0.0/16) and a subnet (10.93.1.0/24); launch a t3.micro from the AMI the SSM public parameter /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64 resolves and wait for "running".
2. Create two SQS queues and two ENABLED default-bus EventBridge rules, each targeting one queue with a queue policy allowing events.amazonaws.com sqs:SendMessage for that rule's ARN: rule A on {"source":["aws.ec2"],"detail-type":["EBS Volume Notification"]}, rule B on the same plus "detail": {"event": ["attachVolume"]}. Prove the pipeline is live.
3. CreateVolume in the instance's AZ and poll queue A for an envelope whose `resources` names the volume ARN and whose detail.event is "createVolume" (expect detail.result "available", empty detail.cause, non-empty detail.request-id).
4. AttachVolume it to the instance at /dev/sdf, wait for in-use/attached, DetachVolume and wait for "available".
5. Create a second (barrier) volume, poll queue A for its createVolume envelope, then drain both queues: queue A must hold exactly one createVolume envelope per volume and nothing for the attach or the detach; queue B must hold nothing until it is re-patterned to "createVolume".
6. Observe that the check does not reach any of these verdicts inside its 60 s harness bound.
Replay: ec2__events__sqs.xsvc-ec2-1-attach-and-detach-emit-no-volume-notification-unlike-create.
