Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iam.op-contract-attach-user-policy
Issue-Shape-Id: com.amazonaws.iam#AWSIdentityManagementV20100508
Issue-Key: iam.op-contract-attach-user-policy|_error#10|AssertionError|raise AssertionError(f"expected a rejection, but the call SUCCEEDED and returned {result!r}")
Issue-Commit: 27d7fe77f882e5e17a45b9b52ec5ee77c98741ff

# iam AttachUserPolicy accepts a PolicyArn in the aws-managed namespace that names no policy — 200 instead of 404 NoSuchEntity 'Policy <arn> does not exist or is not attachable.'

> _Note: this issue was identified against the code base at commit `27d7fe77f882e5e17a45b9b52ec5ee77c98741ff`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachUserPolicy

## Description
One net-new root cause in the `iam` service.

Cause 1 of 1: AttachUserPolicy does not resolve its PolicyArn, so an ARN in the `iam::aws:policy` namespace that names no policy is attached instead of refused.

AWS: AttachUserPolicy resolves `PolicyArn` against the policy store (for `arn:<partition>:iam::aws:policy/...` that is AWS's catalog of AWS-managed policies, including the policy's path). When the ARN resolves to no attachable policy the call is refused — Smithy: iam `AttachUserPolicy` error `NoSuchEntityException`, errorKind client, httpError 404, awsQueryError code `NoSuchEntity` — and nothing is attached to the user, so a following `ListAttachedUserPolicies` still does not list it. The message for this class is `Policy <PolicyArn> does not exist or is not attachable.`: the fixed text is `Policy ` and ` does not exist or is not attachable.`, and the only variable part is the `PolicyArn` value copied from the request. (The sibling refusal class, a policy that exists but may not be attached to a user, is the separately modelled `PolicyNotAttachableException` / `PolicyNotAttachable`, httpError 400 — a different code, so the two must not be collapsed.) The success leg of the same operation, an existing AWS-managed policy ARN, must answer 200 and show up in `ListAttachedUserPolicies`; the emulator does that part correctly.

Emulator: the attach of a non-existent `arn:<partition>:iam::aws:policy/<name AWS does not publish>` answers HTTP 200 with an empty AttachUserPolicyResponse body and records the attachment. No error code and no message are produced at all.

Why: a client that mistypes a managed-policy name, or names a real policy without its `/service-role/` path segment, is told the grant succeeded. The user then carries an attachment to a policy that does not exist, so it has none of the permissions the caller believes it granted, and no response ever reveals it. Least-privilege tooling and IaC drift detection that key on the 404 NoSuchEntity refusal never fire, and the emulated account reaches a shape a real IAM account cannot hold.

Fix: the AWS-managed-policy / policy-store resolution that the `attach_user_policy` handler consults before it records an attachment — make it authoritative for the `iam::aws:policy` namespace (name AND path) and raise the existing NoSuchEntity refusal (404, `Policy <PolicyArn> does not exist or is not attachable.`) when the ARN resolves to nothing, writing no attachment.

Related already-filed issues, none of which carries this check's replay key: 20261127T173710Z-iam-five-refusals-the-control-plane-never-performs.md describes the same resolution gap for the AttachRolePolicy and AttachGroupPolicy entry points (its Cause 1) but is grounded in iam.attach-role-and-group-policy-unknown-aws-managed-arn-rejected, not in this check, and does not name the user entry point. 20261130T123411Z-iam-3-causes-attachuserpolicy-refuses-the-published-iamuserchangepassword.md is the opposite direction of the same catalog defect (a published policy wrongly refused 404). The resolved issue 20261029T192356Z-iam-10-net-new-validation-and-accept-reject.md carried this check id for a different leg of the handler (a reserved policy that must be refused `PolicyNotAttachable`/400); the leg failing now is the unresolvable-ARN leg, which answers 200 rather than being refused, so this is not a refusal that issue's fix left in place.

Traces: iam.op-contract-attach-user-policy.

## Evidence
From one replay of the behavioral suite, under service heading `### iam`.

[mismatch] iam.op-contract-attach-user-policy
  File "check_iam_op_contract_attach_user_policy.py", line 37, in run
    code, message = _error(lambda: iam.attach_user_policy(UserName=<user>, PolicyArn=<bogus-arn>))
  AssertionError: expected a rejection, but the call SUCCEEDED and returned {'ResponseMetadata': {'HTTPStatusCode': 200, 'HTTPHeaders': {'content-type': 'text/xml', 'content-length': '248', ...}, 'RetryAttempts': 0}}

Request: AttachUserPolicy(UserName=<a user just created by CreateUser>, PolicyArn="arn:aws:iam::aws:policy/<a name AWS does not publish>").

Expected (AWS): HTTP 404, Error Code `NoSuchEntity`, Error Message `Policy arn:aws:iam::aws:policy/<that same name> does not exist or is not attachable.` — fixed text `Policy ` + ` does not exist or is not attachable.`, variable part = the PolicyArn from the request — and the attachment must NOT be recorded.
Actual (emulator): HTTP 200, no Error member, attachment recorded.

Control leg in the same check that passes: AttachUserPolicy with arn:aws:iam::aws:policy/AmazonEC2ReadOnlyAccess answers 200 and the policy appears in ListAttachedUserPolicies — so the defect is specifically the absence of ARN resolution on the failure path, not the attach path as a whole. (The per-run user name, request id and date in the response are environment values and are not part of the requirement.)

## Steps to Reproduce
1. `iam create-user --user-name sim2real-user-<suffix>`.
2. `iam attach-user-policy --user-name sim2real-user-<suffix> --policy-arn arn:aws:iam::aws:policy/AmazonEC2ReadOnlyAccess`, then `iam list-attached-user-policies --user-name sim2real-user-<suffix>` — this leg must succeed and list the policy (it does today).
3. `iam attach-user-policy --user-name sim2real-user-<suffix> --policy-arn arn:aws:iam::aws:policy/sim2real-does-not-exist-policy` (any name in the `iam::aws:policy` namespace that AWS does not publish).
   Expected: HTTP 404 with Code `NoSuchEntity` and Message `Policy arn:aws:iam::aws:policy/sim2real-does-not-exist-policy does not exist or is not attachable.`
   Observed: HTTP 200 with an empty AttachUserPolicyResponse.
4. `iam list-attached-user-policies --user-name sim2real-user-<suffix>` — the non-existent policy must not be listed; against the emulator the attachment was recorded.
5. Variant covering the same resolution: pass a REAL AWS-managed policy's ARN without its `/service-role/` path segment; AWS gives the same 404 NoSuchEntity refusal, the emulator answers 200.
