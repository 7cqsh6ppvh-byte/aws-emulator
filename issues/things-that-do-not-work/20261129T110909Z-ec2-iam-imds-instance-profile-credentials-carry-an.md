Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__iam.instance-profile-role-swap-changes-the-credentials-imds-serves
Issue-Key: ec2__iam.instance-profile-role-swap-changes-the-credentials-imds-serves|run#13|AssertionError|assert first["akid_prefix"] == "ASIA", (
Issue-Commit: 2be4f5ca0893d88ecbca6ce7a9100715afe86670

# ec2__iam: IMDS instance-profile credentials carry an 'EMUL'-prefixed AccessKeyId instead of an STS temporary-credential 'ASIA' key, so a profile role swap is still ungraded

> _Note: this issue was identified against the code base at commit `2be4f5ca0893d88ecbca6ce7a9100715afe86670`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssociateIamInstanceProfile

## Description
Cause 1 of 1: the instance metadata service now serves an instance-profile credential document, but the AccessKeyId it mints is not in the STS temporary-credential class — its four-character prefix is 'EMUL' instead of 'ASIA'.

AWS: recorded behavior only for the wire itself — IMDS is an in-guest HTTP endpoint (169.254.169.254) and is not Smithy-modelled. Smithy grounding for the control plane that feeds it: EC2 AssociateIamInstanceProfile / ReplaceIamInstanceProfileAssociation / DisassociateIamInstanceProfile bind an IamInstanceProfileSpecification to an instance, and IAM AddRoleToInstanceProfile / RemoveRoleFromInstanceProfile decide which role a profile carries. AWS documents (https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/iam-roles-for-amazon-ec2.html and the IAM "unique identifier prefixes" reference) that GET /latest/meta-data/iam/security-credentials/<role-name> returns a JSON document with fixed field names Code, LastUpdated, Type, AccessKeyId, SecretAccessKey, Token, Expiration; Code is the literal 'Success', Type is the literal 'AWS-HMAC', and because instance-profile credentials are temporary STS session credentials their AccessKeyId is in the ASIA class — the literal four-character prefix 'ASIA' followed by per-session characters. Only that prefix is a requirement; the remaining characters, the secret, the token, the expiration and the role name in the path are values from the instance's current profile and from state.

Emulator: Code ('Success'), Type ('AWS-HMAC') and the listed role name are now correct, but the served AccessKeyId begins 'EMUL'. The replay fails at check_ec2__iam_instance_profile_role_swap_changes_the_credentials_imds_serves.py line 484 with: AssertionError: instance-profile credentials are temporary, so the AccessKeyId must carry the STS 'ASIA' prefix; got 'EMUL'. Because the check stops there, everything downstream stays ungraded: that the credentials actually authorize only role A's S3 prefix and are refused AccessDenied on the other, that ReplaceIamInstanceProfileAssociation re-mints a DIFFERENT credential for role B, and that the two prefix verdicts invert after the swap.

Why: a client that classifies a credential by its key-id class — the SDK/CLI credential chain and its diagnostics, policy and audit tooling that distinguishes long-lived user keys (AKIA) from temporary session keys (ASIA), any operator check that an instance is running under a role and not a static key — mis-identifies instance-profile credentials. The key id is the only part of the document that advertises the credential's kind, so an emulator-authored prefix makes every credential the emulator mints indistinguishable from every other.

Fix: the component that mints access-key ids for assumed-role/STS sessions, and the EC2 guest IMDS iam/security-credentials handler that serves the document built from the instance's current IamInstanceProfile association — a credential minted for an assumed role must carry an ASIA-class AccessKeyId.

Note: open issue 20261123T215116Z-ec2-iam-imds-serves-no-instance-profile-credential.md covers an earlier stage of this same check (the credentials document came back empty, Code ''). That stage now passes and the replay report does not mark this check as owned by that issue, so this is a distinct, net-new cause on the same path.

Traces: ec2__iam.instance-profile-role-swap-changes-the-credentials-imds-serves.

## Evidence
ec2__iam.instance-profile-role-swap-changes-the-credentials-imds-serves [mismatch]
  Expected: an in-guest IMDSv2 read of /latest/meta-data/iam/security-credentials/<role-name> on an instance launched with an instance profile returns Code='Success', Type='AWS-HMAC', a SecretAccessKey, a Token, an Expiration, and an AccessKeyId whose first four characters are the STS temporary-credential prefix 'ASIA'.
  Actual: Code, Type, the listed role and iam/info are right, but the AccessKeyId's first four characters are 'EMUL':
    File "run.py", line 461, in <lambda>
      body = calls.in_phase(calls.BODY, lambda: fn(ctx))
    File "check_ec2__iam_instance_profile_role_swap_changes_the_credentials_imds_serves.py", line 484, in run
      assert first["akid_prefix"] == "ASIA", (
    AssertionError: instance-profile credentials are temporary, so the AccessKeyId must carry the STS 'ASIA' prefix; got 'EMUL'
  Everything after this assertion is ungraded: the role-A-only S3 PutObject verdict, the AccessDenied refusal on the other prefix, the ReplaceIamInstanceProfileAssociation swap re-minting different credentials, and the inversion of the two prefix verdicts.

## Steps to Reproduce
1. Create a VPC 10.85.0.0/16 with a subnet 10.85.1.0/24, an internet gateway and a security group.
2. Create two IAM roles, each with AmazonSSMManagedInstanceCore plus an s3:PutObject policy scoped to its own prefix in one bucket, and an instance profile per role.
3. Resolve /aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64 via SSM GetParameter and RunInstances a t3.micro into the subnet with IamInstanceProfile={Name: <profile A>} and MetadataOptions={HttpTokens: 'required', HttpEndpoint: 'enabled'}.
4. Wait for the instance to reach 'running' and for SSM DescribeInstanceInformation to report PingStatus 'Online'.
5. Via SSM Run Command in the guest, PUT /latest/api/token with X-aws-ec2-metadata-token-ttl-seconds, then GET /latest/meta-data/iam/security-credentials/<role A name> with that token and inspect the JSON.
6. Compare AccessKeyId[:4]: AWS serves 'ASIA'; the emulator serves 'EMUL'.
