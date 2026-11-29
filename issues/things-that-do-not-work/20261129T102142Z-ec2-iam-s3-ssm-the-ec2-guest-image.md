Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-withdrawn-after-disassociate-iam-instance-profile
Issue-Key: ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-withdrawn-after-disassociate-iam-instance-profile|run#19|AssertionError|assert p1["sts_rc"] == 0 and f"assumed-role/{role}/" in p1["sts_out"], (
Issue-Commit: 67a5a87400251f595d39acd4e3ca819cc8784d67

# ec2__iam__s3__ssm: the EC2 guest image ships no AWS CLI, so the in-guest credential-chain probe fails with `sh: aws: command not found` (rc=127)

> _Note: this issue was identified against the code base at commit `67a5a87400251f595d39acd4e3ca819cc8784d67`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RunInstances

## Description
Cause 1 of 1: the instance the emulator boots from the Amazon Linux 2023 AMI has no `aws` executable on its PATH, so any guest command that exercises the SDK/CLI default credential chain cannot run at all.
  AWS: recorded behavior only for the guest filesystem — an instance image is not Smithy-modelled. Smithy grounding for the control plane: EC2 `RunInstances` boots the AMI named by `ImageId`, and `AssociateIamInstanceProfile` / `DisassociateIamInstanceProfile` bind and unbind the `IamInstanceProfileSpecification` whose credentials the guest chain is supposed to resolve. AWS documents that the Amazon Linux 2023 AMI (the image behind the SSM public parameter /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64) ships AWS CLI v2 preinstalled (https://docs.aws.amazon.com/linux/al2023/ug/what-is-amazon-linux.html), so `aws sts get-caller-identity` run in the guest exits 0 and prints an Arn containing the fixed text `assumed-role/` followed by the associated role's name and the instance's session name — both values taken from the live instance-profile association, never fixed text.
  Emulator: the same command exits with rc=127 and stderr `sh: aws: command not found`, and stdout empty. No AWS call is ever made from inside the instance, so the whole instance-credentials lifecycle (role resolution, scope, and withdrawal after DisassociateIamInstanceProfile) is unobservable from the guest.
  Why: a client that models the normal EC2 pattern — a workload inside an instance calling AWS as its instance role through the default credential chain, or any user-data/SSM script that shells out to `aws` — cannot run against the emulator at all, and an operator gets no signal that removing an instance profile revokes the instance's credentials.
  Fix: the EC2 instance guest image/bootstrap for the Amazon Linux 2023 AMI, which must provide the `aws` CLI on the guest PATH (and have it resolve credentials from the instance's IMDS).
  Traces: ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-withdrawn-after-disassociate-iam-instance-profile. The open issue 20261123T215116Z-ec2-iam-s3-ssm-in-guest-imds-serves.md lists this check id, but its replay key is the earlier IMDS-listing assertion; the replay report does not mark this check as owned by it, and the failure has moved past that assertion to the CLI's absence, so this is a distinct, net-new cause.

## Evidence
ec2__iam__s3__ssm.xsvc-ec2-3-imds-credentials-withdrawn-after-disassociate-iam-instance-profile [mismatch]
  Expected: the guest's credential chain resolves to the instance role — `aws sts get-caller-identity` in the guest exits 0 and its output contains `assumed-role/<role-name>/`.
  Actual: AssertionError: "the guest's credential chain must resolve to the instance role; rc=127 out='' err='sh: aws: command not found\n'".
  Location: check_ec2__iam__s3__ssm_xsvc_ec2_3_imds_credentials_withdrawn_after_disassociate_iam_instance_profile.py, line 66 (assert p1["sts_rc"] == 0 and f"assumed-role/{role}/" in p1["sts_out"]).

## Steps to Reproduce
Create a VPC (10.94.0.0/16) with a subnet and internet gateway; create an IAM role with AmazonSSMManagedInstanceCore plus a prefix-scoped S3 policy, and an instance profile for it. Resolve the AL2023 AMI from SSM parameter /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64 and RunInstances a t3.micro with that instance profile; wait for DescribeInstanceInformation PingStatus 'Online'. Then run `aws sts get-caller-identity` in the guest (SSM SendCommand, document AWS-RunShellScript): the emulator's guest answers rc=127 with stderr `sh: aws: command not found` instead of exit 0 and an Arn containing `assumed-role/<role>/`.
