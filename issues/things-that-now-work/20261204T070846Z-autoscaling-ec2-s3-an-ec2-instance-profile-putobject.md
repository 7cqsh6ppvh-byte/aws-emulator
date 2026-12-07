Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: autoscaling__ec2__s3.asg-instance-role-scoped-to-one-prefix-is-denied-the-other-write
Issue-Key: autoscaling__ec2__s3.asg-instance-role-scoped-to-one-prefix-is-denied-the-other-write|run#14|AssertionError|assert denied_code.strip() == "AccessDenied", (
Issue-Commit: 3f3f3fc9fc3f62d283b3f5fa0915cc904fcdfcc0

# autoscaling__ec2__s3: an EC2 instance-profile PutObject outside the role policy's Resource scope is NOT refused with AccessDenied — the guest's forbidden write records no error code

> _Note: this issue was identified against the code base at commit `3f3f3fc9fc3f62d283b3f5fa0915cc904fcdfcc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutObject

## Description
One net-new root cause. The prior filing for this check, 20261108T093128Z-autoscaling-ec2-s3-an-asg-launched-instance-s-prefix-scoped-instance.md, reported that the scenario never converged (no guest ran, no object was ever written). The guest now DOES run: the permitted marker object lands and carries the ASG's own instance id, so the barrier that makes the rest evidence is satisfied. What diverges now is the authorization verdict, which that issue never graded.

Cause 1 of 1: S3 does not evaluate the instance role's identity-based policy Resource scope for a request signed with instance-profile credentials, so a PutObject to a key OUTSIDE the role's allowed prefix is not refused. Failing check: autoscaling__ec2__s3.asg-instance-role-scoped-to-one-prefix-is-denied-the-other-write.

AWS: Smithy (services/service-com-amazonaws-s3-amazons3/smithy-model/com-amazonaws-s3-amazons3.json) binds PutObject to `PUT /{Bucket}/{Key+}` with success code 200 and models only EncryptionTypeMismatch, InvalidRequest, InvalidWriteOffset and TooManyParts — authorization refusals are not modelled shapes, so this is recorded behavior only. In the recording, an instance whose instance-profile role carries one inline statement {Effect: Allow, Action: s3:PutObject, Resource: arn:aws:s3:::<bucket>/<allowed-prefix>/*} and no other grant is answered HTTP 403 with error code AccessDenied for a PutObject to <bucket>/<other-prefix>/<key>, because no identity-based policy allows s3:PutObject on that resource; the same credentials are answered HTTP 200 for a PutObject under <allowed-prefix>/. The AWS CLI surfaces that refusal as `An error occurred (AccessDenied) when calling the PutObject operation: …` on stderr and exits non-zero. The fixed part of the requirement is the status 403 and the code AccessDenied; the bucket, key, prefix, role name and instance id in any message are values taken from the request and the caller's identity.

Emulator: the forbidden write is not refused. The guest's own record of the error code for the out-of-scope PutObject is EMPTY — no `An error occurred (<Code>)` line was produced at all — so the request was answered as a success rather than with any error code. The check fails with `AssertionError: the write outside the role's Resource scope was not denied with AccessDenied: the instance recorded ''`. The checks that follow (non-zero CLI exit status for the forbidden call, and the absence of any object under the prefix the policy does not name) are therefore never reached.

Why: a client relying on AWS's behavior gets no containment from an instance role. A least-privilege instance profile is the standard way to bound what an EC2 workload may write; here every scoped role behaves as if it allowed s3:PutObject on the whole bucket. Negative tests that require a 403/AccessDenied see a success, so code that branches on AccessDenied never takes that path, and any scenario that asserts an object's ABSENCE as proof of a denial silently passes data through. Data lands at keys the policy forbids.

Fix: the S3 request-authorization path for a request signed with EC2 instance-profile (assumed-role) credentials — the identity-based policy evaluation that resolves the caller's role, loads its attached/inline policies and matches Action s3:PutObject against the statement's Resource ARN pattern, and the 403 AccessDenied rendering when no statement allows it. The IAM role/instance-profile wiring and the IMDS credential delivery are the inputs; the missing step is S3 consulting the role's policy Resource scope at all, rather than admitting the write.

Traces: autoscaling__ec2__s3.asg-instance-role-scoped-to-one-prefix-is-denied-the-other-write.

## Evidence
From the behavioral replay, autoscaling__ec2__s3.asg-instance-role-scoped-to-one-prefix-is-denied-the-other-write [mismatch]:

  File "check_autoscaling__ec2__s3_asg_instance_role_scoped_to_one_prefix_is_denied_the_other_write.py", line 107, in run
    assert denied_code.strip() == "AccessDenied", (
  AssertionError: the write outside the role's Resource scope was not denied with AccessDenied: the instance recorded ''

Setup, as the check performs it: an IAM role trusted by ec2.amazonaws.com with exactly one inline policy statement {"Effect":"Allow","Action":"s3:PutObject","Resource":"arn:aws:s3:::<bucket>/allowed/*"}, added to an instance profile; a launch template with that IamInstanceProfile and IMDSv2-only metadata options; an ASG of desired capacity 1. The guest's UserData reads its instance id over IMDSv2, attempts `aws s3api put-object --bucket <bucket> --key denied/id`, records that call's exit status and the error code grepped from its stderr, then writes those records plus its instance id under the `allowed/` prefix.

Barrier (passed, so the rest is evidence): the permitted object s3://<bucket>/allowed/id exists and its body equals the instance id the ASG reports as InService — the guest booted, got instance-profile credentials over IMDS and reached S3.

Expected (AWS): the out-of-scope `put-object --key denied/id` is answered HTTP 403 with Error.Code AccessDenied; the CLI exits non-zero; the object s3://<bucket>/denied/id does not exist and no key under `denied/` exists. So the recorded error code is the literal string "AccessDenied".

Actual (emulator): the recorded error code is the empty string — the forbidden PutObject produced no `An error occurred (<Code>)` line, i.e. it was not refused with any error code. The subsequent assertions (non-zero exit status for the forbidden call; HeadObject on denied/id returning 404; no keys under `denied/`) are never reached because the run stops at the error-code assertion.

## Steps to Reproduce
1. Boot the emulator. Create an S3 bucket <bucket>.
2. iam.create_role with a trust policy for Service ec2.amazonaws.com; iam.put_role_policy with a single statement {"Effect":"Allow","Action":"s3:PutObject","Resource":"arn:aws:s3:::<bucket>/allowed/*"}; iam.create_instance_profile and add the role to it.
3. ec2.create_launch_template with that IamInstanceProfile, IMDSv2-required metadata options, and UserData that reads the instance id over IMDSv2 and then runs, with the instance's own credentials: `aws s3api put-object --bucket <bucket> --key denied/id --body /tmp/iid` followed by `aws s3api put-object --bucket <bucket> --key allowed/denied-code --body <the error code grepped from the first call's stderr>` and `aws s3api put-object --bucket <bucket> --key allowed/id --body /tmp/iid`.
4. autoscaling.create_auto_scaling_group from that template with MinSize/MaxSize/DesiredCapacity 1 over usable subnets; wait for one InService instance.
5. Wait for s3://<bucket>/allowed/id and confirm its body equals that instance id (the barrier).
6. Read s3://<bucket>/allowed/denied-code. Observed: empty — the forbidden PutObject returned no error code. Expected: "AccessDenied" (the forbidden call answered HTTP 403, Error.Code AccessDenied, and exited non-zero).
7. HeadObject s3://<bucket>/denied/id and list the bucket. Expected: 404 and no key under `denied/`. Observed: the write was admitted, so the forbidden key is present.
8. Equivalent minimal check without the ASG: sts/IMDS-vended instance-profile credentials for that role, PutObject to <bucket>/denied/id — expect HTTP 403 AccessDenied, and HTTP 200 for <bucket>/allowed/x.
9. Re-replay autoscaling__ec2__s3.asg-instance-role-scoped-to-one-prefix-is-denied-the-other-write to confirm the fix.
