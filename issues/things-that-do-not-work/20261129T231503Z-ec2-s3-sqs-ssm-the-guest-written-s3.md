Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__s3__sqs__ssm.instance-job-writes-objects-and-every-s3-event-lands-in-sqs-with-matching-etag-size-sequencer
Issue-Key: ec2__s3__sqs__ssm.instance-job-writes-objects-and-every-s3-event-lands-in-sqs-with-matching-etag-size-sequencer|_drain#7|Timeout|resp = sqs.receive_message(
Issue-Commit: dcb0807f5237a994ea8358a0bc9b0b1710b627de

# ec2__s3__sqs__ssm: the guest-written S3 event-notification scenario now hangs to the 60 s cap instead of reporting its failed RunShellScript invocation, so the eTag/size/sequencer differential reaches no verdict

> _Note: this issue was identified against the code base at commit `dcb0807f5237a994ea8358a0bc9b0b1710b627de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendCommand

## Description
ONE root cause, grounded in the failing check under the `ec2__s3__sqs__ssm` heading that this replay marks neither ALREADY FILED nor OWNED (the other six failures under the heading ARE owned and are skipped).

=== Cause 1 of 1: the in-VPC guest job that writes the objects under test never settles — the check makes no observable progress and is killed at the harness's 60 s cap ===

AWS: this scenario's only observation point is a managed node. SendCommand(DocumentName="AWS-RunShellScript", InstanceIds=[<id>], Parameters={"commands": [<script>]}, TimeoutSeconds=600) runs the script in the instance's real guest; GetCommandInvocation then reports Status `Success`, ResponseCode 0 and the program's stdout in StandardOutputContent (Smithy: GetCommandInvocation output members Status/CommandInvocationStatus, ResponseCode/integer, StandardOutputContent @length 0..24000, StandardErrorContent @length 0..8000, StatusDetails @length 0..100 — a script's success is the guest's, so no modelled error is involved and the per-shell wording of a diagnostic is recorded behavior only). The script, running through an S3 gateway VPC endpoint, reads `in/source` and writes 20 derived objects; S3 then sends ONE event notification per written key to the configured SQS queue carrying that object's eTag, size and sequencer as actually stored, an overwrite and a delete raise the sequencer for that key, and the queue configured for the `in/` prefix receives nothing. Recorded behavior only for the end-to-end convergence — no model states a deadline — but the recording completes: every awaited state (a terminal invocation with stdout, the per-key notifications, the raised sequencers) becomes observable well inside a client-sized budget.

Emulator: no awaited state becomes observable at all. The replay ends with `Check timed out after 60.0s` — the scenario stands up its VPC, private subnet, security groups, S3 gateway endpoint, bucket, queues, instance profile and instance, and then never reaches a verdict on any of the notification assertions. Notably this is a CHANGE from the behavior its nearest issue recorded for the same check: there the invocation reached a terminal `Failed`/ResponseCode 127 and the check failed fast on `assert lines` in `_json_line` (the guest reported no stdout); now nothing settles at all within the cap, so the check's replay key moved and the report no longer binds it to that issue. Which component stalls is not distinguishable from the report. Hypothesis: the guest execution behind AWS-RunShellScript (or the instance/managed-node readiness poll ahead of it) no longer reaches a terminal state promptly, so the S3/SQS half of the scenario is never exercised.

Why: a client that drives an in-VPC agent by shipping it a program — the standard way to act on anything only reachable from inside the VPC — gets neither its program's output and side effects nor a fast failure; the call hangs. Nothing the scenario grades is observable: whether an S3 event notification carries the eTag, size and sequencer of the bytes a guest actually wrote, whether an overwrite and a delete raise the sequencer, and whether a prefix-scoped queue is correctly withheld from `in/` writes all stay unknown, however faithful the S3 and SQS planes are.

Fix: the SSM guest-execution seam and the readiness path ahead of it — the in-process shell session reached through `ComAmazonawsEc2Amazonec2State::run_in_instance_guest` as read by services/service-com-amazonaws-ssm-amazonssm/src/state/guest_execution.rs, plus whatever the check waits on before SendCommand (the node reporting PingStatus=Online). Every invocation must reach a terminal status inside a client-sized budget, and a script that writes a program with a here-document and runs `python3` / the `aws` CLI must run it.

Related already-filed work: 20261114T172248Z-ec2-s3-sqs-ssm-aws-runshellscript-invocations-that.md lists THIS check id in its Issue-Trace-Ids and bound it by the replay key `…|_json_line#7|AssertionError|assert lines, (`. That key is no longer what this check produces — it now times out before reaching `_json_line` — so the replay reports the failure as neither ALREADY FILED nor OWNED and that issue's pointer no longer covers it. Closing this must be verified by re-replaying this check id, not by the invocation-level repro in that issue alone; the two plausibly share the guest-execution component, and the other six checks that issue owns still fail on the 127/empty-stderr symptom it describes.

Traces: ec2__s3__sqs__ssm.instance-job-writes-objects-and-every-s3-event-lands-in-sqs-with-matching-etag-size-sequencer.

## Evidence
Replay of simparity-behavioral-aws-v1 against the emulator built from this checkout: 1641/1931 passed (85.0%), 247 mismatched, 43 errored, 0 skipped, bootstrap_signal false. Per-service line `ec2__s3__sqs__ssm 1/8 (12%) 7 failed`; six of the seven are marked OWNED by 20261114T172248Z and skipped, this one is not.

[mismatch] ec2__s3__sqs__ssm.instance-job-writes-objects-and-every-s3-event-lands-in-sqs-with-matching-etag-size-sequencer
  Error: Check timed out after 60.0s

For contrast, in the same replay the OWNED sibling checks still fail fast with a concrete diagnosis, e.g. ec2__s3__sqs__ssm.s3pointer-guest-reduces-the-whole-multipart-object-to-a-verified-checksum-and-leaves-nothing-on-failure fails at `_json_line` line 899 on `assert lines, (` — i.e. a terminal Failed invocation with empty stdout. This check no longer gets that far.

EXPECTED (AWS): the shipped script (`aws s3api get-object --bucket <b> --key in/source /tmp/src` then `python3 - <<'GENEOF' … GENEOF`, N=20 derived objects, a 1 MiB source and a 4 KiB overwrite) ends with GetCommandInvocation reporting Status='Success', ResponseCode=0 and a JSON manifest line on stdout; the destination SQS queue then holds exactly one S3 event per written key whose s3.object.eTag, s3.object.size and s3.object.sequencer match the stored object, the overwrite and the delete deliver events with a strictly greater sequencer for that key, and the queue scoped to the `in/` prefix holds nothing.
ACTUAL (emulator): the check is cut off at the 60 s cap with none of these observations produced — no terminal invocation report, no notification assertions reached. Bucket/queue/instance/VPC ids, eTags, sizes and sequencers are per-run values; the requirement is that each awaited state becomes observable.

Everything before the wait is accepted: CreateVpc (+vpc_available waiter), ModifyVpcAttribute for DNS support/hostnames, CreateSubnet, CreateRouteTable, CreateSecurityGroup, the S3 gateway VPC endpoint, CreateBucket, CreateQueue, the instance role/profile carrying arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore, the AMI lookup via /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64 and RunInstances.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout, then replay simparity-behavioral-aws-v1 and re-run the check id in trace_ids (report heading `ec2__s3__sqs__ssm`). It must reach a verdict rather than being killed at the 60 s cap.
2. Or directly, against the emulator:
   a. Create a VPC (+DNS support/hostnames), a private subnet, a route table and an S3 gateway VPC endpoint on it; create an S3 bucket and two SQS queues, and put a bucket notification configuration sending ObjectCreated:*/ObjectRemoved:* for the derived prefix to one queue and for `in/` to the other.
   b. Create an IAM role + instance profile with arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore plus s3/sqs access; read the AMI from /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64 and RunInstances a t3.micro with that profile into the private subnet.
   c. Poll ssm DescribeInstanceInformation until PingStatus=Online. This poll must settle promptly.
   d. PutObject a 1 MiB `in/source`, then ssm SendCommand DocumentName=AWS-RunShellScript, TimeoutSeconds=600, commands=["aws s3api get-object --bucket <b> --key in/source /tmp/src\npython3 - <<'EOF'\n# write 20 derived objects, print one JSON manifest line\nEOF\n"].
   e. Poll ssm GetCommandInvocation to a terminal status. Expect Status='Success', ResponseCode=0 and the manifest line on StandardOutputContent — and expect the poll to terminate. Observed in the suite: the scenario produces no observation at all inside 60 s.
   f. Then drain the derived-prefix queue and assert one event per written key whose eTag/size/sequencer match HeadObject for that key; overwrite one key with 4 KiB and delete another, and assert each delivers an event with a strictly greater sequencer for that key; assert the `in/`-scoped queue is empty throughout.
3. Do not treat the invocation-level repro in 20261114T172248Z as sufficient: that issue's replay key for this check (`_json_line#7` / `assert lines`) is no longer the failure, so confirm the fix by re-replaying this check id end to end.
