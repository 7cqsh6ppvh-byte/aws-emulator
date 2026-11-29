Issue-Severity: HIGH
Issue-Commit: dcb0807f5237a994ea8358a0bc9b0b1710b627de

# ec2__s3__sqs__ssm: a private instance's job never writes its objects, so no s3:ObjectCreated event ever reaches the configured SQS queue

> _Note: this issue was identified against the code base at commit `dcb0807f5237a994ea8358a0bc9b0b1710b627de`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunInstances

## Description
Cause 1 of 1: an EC2 instance launched in a private subnet (with interface endpoints for ssm/ssmmessages/ec2messages and an S3 gateway endpoint) never executes the job it was given, so none of the derived objects are written to the bucket, no s3:ObjectCreated notification is produced, and the bucket's notification target queue stays empty; the exercising check polls for those effects and exhausts its budget without ever reaching a verdict.
Failing check: ec2__s3__sqs__ssm.instance-job-writes-objects-and-every-s3-event-lands-in-sqs-with-matching-etag-size-sequencer.

AWS: recorded behavior only (no model statement covers guest execution). On AWS the launched instance reaches 'running' and becomes an SSM managed node through the interface endpoints; its job reads the source object through the S3 gateway endpoint and writes one derived object per work item; S3 then delivers exactly one s3:ObjectCreated event per written key to the configured SQS queue, each event carrying the object's eTag, size and a sequencer, with a later overwrite and a delete producing events whose sequencer is strictly greater; the prefix-filtered 'in/' queue receives nothing.
Emulator: none of this is observable. The replayed check's only detail is 'Error: Check timed out after 60.0s' — the polled conditions (the endpoints/instance becoming usable, the objects appearing in the bucket, and the event messages arriving on the queue) are never satisfied, so neither the eTag/size/sequencer agreement nor the sequencer ordering of overwrite/delete can be observed at all. The producer side of the pipeline is silent.
Why: any workload whose compute runs inside an EC2 instance is inert, and everything downstream of the bytes it writes — S3 event notifications, SQS fan-out, sequencer-based ordering, prefix filtering — is unverifiable. A client gets no error: it waits out its entire timeout with no signal that the instance never ran anything.
Fix: the EC2 instance runtime in the ec2 service crate (the component that must execute an instance's user data / SSM command document and let the guest's AWS calls reach the emulator through the VPC endpoints), together with the S3 event-notification publisher that must emit one s3:ObjectCreated/ObjectRemoved record per object mutation to the configured SQS target with eTag, size and a monotonically increasing sequencer.
Related but not covering this check: open issue 20261104T055008Z-ec2-s3-sqs-ssm-an-ec2-instance-never.md describes the same family of silence but does not carry this check's current replay key (the replay now times out at a different frame), and open issue 20261114T172248Z-ec2-s3-sqs-ssm-aws-runshellscript-invocations-that.md concerns AWS-RunShellScript invocations ending Failed with ResponseCode 127 — here the check never gets far enough to produce any invocation outcome.
Traces: ec2__s3__sqs__ssm.instance-job-writes-objects-and-every-s3-event-lands-in-sqs-with-matching-etag-size-sequencer.

## Evidence
Expected (AWS): after building the VPC, the interface endpoints (ssm/ssmmessages/ec2messages, each reaching 'available'), the S3 gateway endpoint, the bucket with an SQS notification configuration and the instance, the bucket holds one derived object per work item and the out-queue holds exactly one s3:ObjectCreated message per written key, whose eTag and size match the stored object and whose sequencer increases for a later overwrite and the delete; the 'in/'-filtered queue receives nothing.
Actual (emulator): the replay reports only 'Error: Check timed out after 60.0s'. No object and no notification message is ever produced, so every assertion downstream of the guest job is unreachable. The 60 s figure is this run's harness budget, not a requirement; the requirement is that the instance's job runs and that each object mutation yields exactly one notification with matching eTag/size and an increasing sequencer.

## Steps to Reproduce
1. Clone the repo and run the behavioral suite; replay ec2__s3__sqs__ssm.instance-job-writes-objects-and-every-s3-event-lands-in-sqs-with-matching-etag-size-sequencer.
2. Directly: create a VPC (10.72.0.0/16) with a private subnet, an instance security group and an endpoint security group allowing TCP 443 from the instance group; create interface VPC endpoints for com.amazonaws.<region>.{ssm,ssmmessages,ec2messages} with PrivateDnsEnabled and wait for 'available', plus a Gateway endpoint for com.amazonaws.<region>.s3 on the private route table.
3. CreateBucket, PutBucketNotificationConfiguration delivering s3:ObjectCreated:*/s3:ObjectRemoved:* to an SQS queue (and a second, 'in/'-prefix-filtered queue), and put the source object under in/source.
4. RunInstances into the private subnet with an instance profile carrying AmazonSSMManagedInstanceCore and a job that reads in/source and writes 20 derived objects.
5. Poll ListObjectsV2 on the bucket and ReceiveMessage on the out-queue — both stay empty; then overwrite one key and delete another and look for events with a greater sequencer: none arrive.
