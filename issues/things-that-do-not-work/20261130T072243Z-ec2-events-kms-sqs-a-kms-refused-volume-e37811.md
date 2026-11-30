Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__events__kms__sqs.xsvc-ec2-2-create-volume-under-disabled-key-emits-one-failed-notification-rejected
Issue-Key: ec2__events__kms__sqs.xsvc-ec2-2-create-volume-under-disabled-key-emits-one-failed-notification-rejected|_drain#21|Timeout|sqs.delete_message_batch(QueueUrl=url, Entries=[
Issue-Commit: 0fec142105e7e9be7135d2fbd328b8573f9e7fb3

# ec2__events__kms__sqs: a KMS-refused volume's withdrawal publishes no deleteVolume/deleted EBS Volume Notification, and the failed createVolume envelope omits the refusing KMS key ARN from resources (2 causes)

> _Note: this issue was identified against the code base at commit `0fec142105e7e9be7135d2fbd328b8573f9e7fb3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateVolume

## Description
Two net-new root causes in EC2's EBS Volume Notification publication, both reached by the one failing check ec2__events__kms__sqs.xsvc-ec2-2-create-volume-under-disabled-key-emits-one-failed-notification-rejected (the replay reports only `Error: Check timed out after 60.0s`, with no traceback frame).

NOTE on an open issue that looks similar but does NOT cover this failure: issues/things-that-do-not-work/20261128T054936Z-ec2-events-kms-sqs-a-kms-refused-volume.md describes the same two causes and even lists this check in its Issue-Trace-Ids, but the replay did NOT mark this check as OWNED by it — its Issue-Key is pinned to the frame `_drain#21|Timeout|return [json.loads(m["Body"]) for m in msgs]`, while this replay produces no frame at all, so the replay key no longer joins and the check is ungated. An older open issue 20261116T003513Z-ec2-events-kms-sqs-a-createvolume-under-a.md describes a yet earlier state in which NO "EBS Volume Notification" was published at all; that is no longer the behavior (the checkout does publish the createVolume outcome). A fixer closing this issue should confirm the 20261128T054936Z work item covers the same two causes rather than fixing them twice.

Cause 1 of 2 — the asynchronous WITHDRAWAL of a volume whose encryption key refused its data key publishes no notification at all. Failing check: ec2__events__kms__sqs.xsvc-ec2-2-create-volume-under-disabled-key-emits-one-failed-notification-rejected.
AWS: recorded behavior only. Smithy (services/service-com-amazonaws-ec2-amazonec2/smithy-model/com-amazonaws-ec2-amazonec2.json) declares CreateVolume with `errors: []` and no event schema (smithy_query query="operation" operation="CreateVolume" reports errors: []), and DescribeVolumes likewise with `errors: []`, so the eventing and refusal contracts here are recorded behavior. What the recording shows: CreateVolume(Encrypted=true, KmsKeyId=<a key whose KeyState is Disabled>) is ACCEPTED synchronously and answers a volume whose State is `creating` — the refusal is asynchronous. EBS then publishes onto the account's default EventBridge bus exactly ONE envelope with source `aws.ec2`, detail-type `EBS Volume Notification`, `account` equal to the caller's account and `region` equal to the request's Region, carrying detail.event `createVolume`, detail.result `failed` and detail.cause formed as the KMS key ARN taken from the request followed by the fixed text ` is disabled.`; AND a SECOND envelope that WITHDRAWS the volume, with detail.event `deleteVolume`, detail.result `deleted`, carrying the SAME detail.request-id as the failed createVolume envelope. After the withdrawal, DescribeVolumes on that volume id is refused with error code `InvalidVolume.NotFound` and the message `The volume '` + the requested volume id + `' does not exist.` — the quoted text is fixed and the id is the value from the request. A volume created under an ENABLED key is never withdrawn and publishes only createVolume with result `available` and detail.cause the empty string.
Emulator: the create's outcome IS published (one createVolume envelope) but the withdrawal is applied as a pure store sweep with no publication. services/service-com-amazonaws-ec2-amazonec2/src/ops/create_volume.rs settles a key-refused volume by setting `record.withdrawn_at = Some(record.available_at)` and then publishes "exactly ONE event per volume this call created"; the withdrawal itself is applied by crate::state's withdraw-due-unencryptable-volumes sweep, which removes the record and builds nothing — crate::state::VolumeNotification::of_delete is reached only from the caller-initiated DeleteVolume path. No deleteVolume/`deleted` envelope can therefore ever reach the rule's SQS target, so the check's first delivery barrier (createVolume for the enabled-key control volume PLUS createVolume AND deleteVolume for the disabled-key volume) is never satisfied and the harness kills the check at the 60 s cap, even though the check's own internal delivery budget is 300 s. Relatedly, VolumeNotification::of_delete mints a FRESH request id (`::service_common::query_error_envelope::new_request_id()`), so a withdrawal published through it as written could not carry the failed create's request-id the way AWS does; the identifier itself is a per-run value — what is required is that the two envelopes AGREE on it.
Why: a client that drives automation off a volume's fate — an alarm, a cleanup or remediation rule, a cost-inventory job — is told the volume FAILED but is never told it was withdrawn, and cannot correlate the two halves of one create by request-id. Code that waits for the deleteVolume/deleted event before releasing the KMS key or the volume's quota waits forever, even though the volume has in fact disappeared from DescribeVolumes.
Fix: EC2's volume-lifecycle event publication — the withdrawal path for a key-refused volume (crate::state's withdraw-due-withdrawals sweep together with the CreateVolume handler's settlement that owes it) must publish one deleteVolume/`deleted` EBS Volume Notification per withdrawn volume, reusing the request-id of that volume's createVolume outcome rather than minting a new one.

Cause 2 of 2 — a FAILED createVolume notification's `resources` omits the KMS key ARN. Failing check: ec2__events__kms__sqs.xsvc-ec2-2-create-volume-under-disabled-key-emits-one-failed-notification-rejected.
AWS: recorded behavior only (the model declares no event schema for CreateVolume). A createVolume notification whose detail.result is `failed` because of the encryption key carries TWO entries in the envelope's `resources`, in order: the volume's ARN, then the ARN of the KMS key that refused. A createVolume notification whose result is `available` carries only the volume's ARN.
Emulator: every volume notification carries exactly one resource. services/service-com-amazonaws-ec2-amazonec2/src/state/volume_notifications.rs holds only a single `volume_arn` field on VolumeNotification, and its publish() sets `.resources(&self.volume_arn)`, so the refusing key's ARN is absent from the event even on the failed path where of_create was handed the VolumeKeyRefusal. The key is then recoverable only by parsing the free-text detail.cause.
Why: a rule filtering on, or a remediation keyed on, the KMS key ARN in `resources` never matches, so a key-caused volume failure cannot be routed to the key's owner the way it is on AWS.
Fix: the volume-notification renderer (VolumeNotification and its publish() in state/volume_notifications.rs) must carry the refusing key's ARN beside the volume ARN and emit both in `resources`, volume first, for a failed create only.

Traces: ec2__events__kms__sqs.xsvc-ec2-2-create-volume-under-disabled-key-emits-one-failed-notification-rejected — cause 1 blocks the check at its first delivery barrier; cause 2 is the next assertion the same check makes on the failed envelope.

## Evidence
From the behavioral replay (### ec2__events__kms__sqs):

[mismatch] ec2__events__kms__sqs.xsvc-ec2-2-create-volume-under-disabled-key-emits-one-failed-notification-rejected
Error: Check timed out after 60.0s

Expected (recorded AWS behavior, as the check asserts it):
- CreateVolume(Encrypted=true, KmsKeyId=<disabled key ARN>) is ACCEPTED, and the synchronous State is "creating".
- One envelope: source "aws.ec2", detail-type "EBS Volume Notification", account == the caller's account, region == the request's Region, detail.event "createVolume", detail.result "failed", detail.cause == "<kms key arn> is disabled." (fixed text " is disabled." after the key ARN from the request), resources == ["<volume arn>", "<kms key arn>"].
- One further envelope: detail.event "deleteVolume", detail.result "deleted", detail.request-id IDENTICAL to the failed createVolume envelope's.
- Exactly ONE distinct createVolume envelope and exactly ONE distinct deleteVolume envelope for that volume on a settled queue.
- DescribeVolumes(VolumeIds=[<withdrawn volume>]) -> code "InvalidVolume.NotFound", message "The volume '<volume-id>' does not exist." (the quoted text is fixed; the id is the value from the request).
- Enabled-key control: one createVolume envelope, result "available", cause "" (empty string), resources == ["<volume arn>"], and never withdrawn.
- After EnableKey on the disabled key, the identical CreateVolume yields one createVolume/"available" envelope and DescribeVolumes reports Encrypted=true with KmsKeyId == that key.

Actual (emulator), from the checkout the replay ran against:
- services/service-com-amazonaws-ec2-amazonec2/src/ops/create_volume.rs sets `record.withdrawn_at = Some(record.available_at)` for the key-refused volume and publishes "exactly ONE event per volume this call created" (the createVolume outcome). The withdrawal is performed by crate::state's withdraw-due-unencryptable-volumes sweep, which removes the record and publishes nothing. No deleteVolume/"deleted" envelope ever reaches the rule's SQS target, so the check's first barrier never clears and the harness kills it at 60.0 s (the check's own delivery budget is 300 s).
- services/service-com-amazonaws-ec2-amazonec2/src/state/volume_notifications.rs: VolumeNotification carries a single `volume_arn` and publish() emits `.resources(&self.volume_arn)`, so a failed createVolume envelope's resources is ["<volume arn>"] where AWS sends ["<volume arn>", "<kms key arn>"]; VolumeNotification::of_delete mints a fresh request id via ::service_common::query_error_envelope::new_request_id() rather than reusing the create outcome's.

Hosts, ports, queue and key names, volume ids, request ids and timestamps in this flow are per-run values and are not part of the requirement; what is required is the status/code/message text above, the two envelopes' existence, and their agreement on one request-id.

## Steps to Reproduce
1. Create two KMS keys A and B. DisableKey on A and confirm DescribeKey reports KeyMetadata.KeyState == "Disabled".
2. Create an SQS queue. Create an ENABLED default-bus EventBridge rule with EventPattern {"source":["aws.ec2"],"detail-type":["EBS Volume Notification"]}. Set a queue policy allowing Principal {"Service":"events.amazonaws.com"} sqs:SendMessage on the queue ARN conditioned on ArnEquals aws:SourceArn == that rule's ARN. PutTargets the queue (FailedEntryCount must be 0).
3. CreateVolume(AvailabilityZone=<an available zone>, Size=1, VolumeType="gp3", Encrypted=true, KmsKeyId=<key B ARN>) — the control — then the identical call with KmsKeyId=<key A ARN> (disabled). Both must be accepted with State "creating".
4. Poll ReceiveMessage on the queue. Expect three envelopes: createVolume/"available" for the key-B volume, createVolume/"failed" for the key-A volume, and deleteVolume/"deleted" for the key-A volume sharing the failed envelope's detail.request-id. Observed: only the two createVolume envelopes — no deleteVolume/"deleted" ever arrives, so a consumer waiting on the withdrawal blocks and the check is killed at the 60 s harness cap.
5. Inspect the failed createVolume envelope's `resources`: expect ["<volume arn>", "<key A arn>"]. Observed: ["<volume arn>"] only.
6. DescribeVolumes on the key-A volume id: expect code InvalidVolume.NotFound with message "The volume '<id>' does not exist."
7. EnableKey on A and repeat the CreateVolume: expect exactly one createVolume/"available" envelope for it, and DescribeVolumes reporting Encrypted=true with KmsKeyId == key A.
Replay: ec2__events__kms__sqs.xsvc-ec2-2-create-volume-under-disabled-key-emits-one-failed-notification-rejected.
