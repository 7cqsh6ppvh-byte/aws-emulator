Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ec2__sts.instance-profile-session-userid-is-the-role-id-and-instance-id-composite
Issue-Key: ec2__sts.instance-profile-session-userid-is-the-role-id-and-instance-id-composite|run#11|AssertionError|assert probe["decoy_err"] == expected_denial, (
Issue-Commit: bec8f2975afe0f4437e2d77bf6b289cc3dc2347e

# An identity-based-policy denial of S3 PutObject made with instance-profile credentials carries no error message

> _Note: this issue was identified against the code base at commit `bec8f2975afe0f4437e2d77bf6b289cc3dc2347e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutObject

## Description
Cause 1 of 1: a request made from inside a guest with its instance-profile (assumed-role) credentials, denied because the role's identity-based policy does not allow the action, is refused with a non-zero result but an EMPTY error message — AWS's AccessDenied explanation is not produced.

AWS: recorded behavior only for the message template (the S3 model classifies the refusal but does not spell the sentence). AWS refuses such a call with HTTP 403 and error code `AccessDenied`, and the message follows AWS's fixed identity-based-denial template:
  "User: <caller-arn> is not authorized to perform: <action> on resource: <resource-arn> because no identity-based policy allows the <action> action"
Fixed text: "User: ", " is not authorized to perform: ", " on resource: ", " because no identity-based policy allows the ", " action". Variable parts, taken from the request and from state, not from any one run: <caller-arn> is the assumed-role ARN of the instance-profile session, arn:aws:sts::<account>:assumed-role/<role-name>/<ec2-instance-id>; <action> is the IAM action of the call (here s3:PutObject); <resource-arn> is the ARN of the targeted object, arn:aws:s3:::<bucket>/<key>. Surfaced through the AWS CLI the guest sees it as "An error occurred (AccessDenied) when calling the PutObject operation: <that message>". The account id, role name, instance id, bucket and key in the replay output are one run's values filling that template, not requirements.

Emulator: the call IS refused — the in-guest CLI exits non-zero, so the aws:userid condition is being evaluated and the deny takes effect — but it writes nothing: the guest captured an empty string for the command's stderr where AWS writes the AccessDenied line. The preceding assertions in the same check pass (GetCallerIdentity reports the correct <role-id>:<instance-id> composite, and the decoy write's exit status is non-zero), so the divergence is isolated to the refusal's error code/message not being serialized into the response at all.

Why: a client cannot tell WHY it was denied, or even that it was an authorization denial. Nothing distinguishes an IAM deny from a network error, a bad bucket, or a credential problem: SDK error handling branches on the `AccessDenied` code and operators and CI assertions read the "...is not authorized to perform: ... because no identity-based policy allows ..." sentence to identify the missing permission. With an empty message, retry/escalation logic mis-routes the failure and least-privilege debugging is impossible — and a test that asserts a least-privilege policy actually blocks an action cannot verify it blocked for the right reason.

Fix: the authorization-denial path that refuses the request — the deny decision's error construction and the serializer that writes it onto the response for this operation — must emit HTTP 403 with code `AccessDenied` and the templated message above, filling the caller ARN from the active assumed-role session, the action from the operation, and the resource ARN from the request target. The empty body suggests the refusal short-circuits before the error is serialized, so the serializer for the refusal is the component to repair, not the policy evaluation (which already denies correctly).

Traces: behavioral check `ec2__sts.instance-profile-session-userid-is-the-role-id-and-instance-id-composite`. The check attaches a role policy with twin statements whose aws:userid conditions name the launched instance and a decoy instance, then runs, via SSM AWS-RunShellScript in the guest, `aws s3api put-object` into both an allowed/ and a decoy/ prefix and reports each exit status and stderr. The allowed write succeeds and the decoy write exits non-zero; only the decoy write's error text is empty.

## Evidence
Check: ec2__sts.instance-profile-session-userid-is-the-role-id-and-instance-id-composite (verdict: mismatch)

Assertion from the replay:
  AssertionError: the refusal must be S3's exact authorization refusal 'aws: [ERROR]: An error occurred (AccessDenied) when calling the PutObject operation: User: arn:aws:sts::000000000000:assumed-role/sim2real-behav-userid-50c519547e20/i-0270cbd26aef7ea03 is not authorized to perform: s3:PutObject on resource: arn:aws:s3:::sim2real-behav-userid-ca4426e35d72/decoy/m-7f65aafb899c because no identity-based policy allows the s3:PutObject action'; the guest reported ''

Expected (AWS), as a template:
  HTTP 403
  Code:    AccessDenied
  Message: User: arn:aws:sts::<account>:assumed-role/<role-name>/<instance-id> is not authorized to perform: s3:PutObject on resource: arn:aws:s3:::<bucket>/<key> because no identity-based policy allows the s3:PutObject action
  Fixed text: "User: " / " is not authorized to perform: " / " on resource: " / " because no identity-based policy allows the " / " action".
  Variable, from the request and state: the assumed-role ARN of the instance-profile session, the IAM action, the target object ARN. (000000000000, sim2real-behav-userid-50c519547e20, i-0270cbd26aef7ea03, the bucket and the m-... key are ONE run's values, not requirements.)

Actual (emulator):
  The denied PutObject exits non-zero (the deny is in effect) but its error output is the empty string '' — no code, no message.

Assertions that already pass in the same check, bounding the cause:
  - the guest's GetCallerIdentity reports aws:userid as <role-id>:<instance-id> (correct)
  - the allowed/ write succeeds and HeadObject finds the object
  - the decoy/ write's exit status is non-zero (the condition is evaluated and denies)

## Steps to Reproduce
1. Create a VPC/subnet, an S3 bucket, and an IAM role with AmazonSSMManagedInstanceCore plus an inline policy holding two statements that allow s3:PutObject on <bucket>/allowed/* and on <bucket>/decoy/*, each gated by a StringEquals condition on aws:userid of "<role-id>:<instance-id>" — the allowed/ statement naming the real launched instance id, the decoy/ statement naming a different (decoy) instance id.
2. Launch a t3.micro with that instance profile and wait for the SSM agent to report online.
3. Via ssm.send_command with DocumentName=AWS-RunShellScript, run in the guest:
     aws s3api put-object --bucket <bucket> --key decoy/<marker> --region <region>
   capturing stderr and the exit status.
4. Observe: the command exits non-zero but stderr is empty. Expected: stderr carries the CLI rendering of AccessDenied — "An error occurred (AccessDenied) when calling the PutObject operation: User: arn:aws:sts::<account>:assumed-role/<role>/<instance-id> is not authorized to perform: s3:PutObject on resource: arn:aws:s3:::<bucket>/decoy/<marker> because no identity-based policy allows the s3:PutObject action".
5. Re-replay the behavioral check ec2__sts.instance-profile-session-userid-is-the-role-id-and-instance-id-composite to confirm.
