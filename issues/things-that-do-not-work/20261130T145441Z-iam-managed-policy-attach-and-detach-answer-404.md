Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-core-list-network-connectors-ambient
Issue-Step: setup#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-core-list-network-connectors-ambient lambdacore-get-network-connector-by-name-id-and-arn-equivalent lambdacore-list-network-connector-versions-after-update-and-version-scoped-delete
Issue-Shape-Id: com.amazonaws.lambdacore#LambdaCoreApiService
Issue-Key: iam|AttachRolePolicy|2xx->4xx|status
Issue-Key: iam|DetachRolePolicy|2xx->4xx|status
Issue-Commit: fc7b0a7201f9988ef13f9761b30b50d691c2d49d

# iam managed-policy attach and detach answer 404 where AWS answers 200, so the Lambda network-connector operator role is never granted

> _Note: this issue was identified against the code base at commit `fc7b0a7201f9988ef13f9761b30b50d691c2d49d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AttachRolePolicy

## Description
TWO net-new root causes, both in IAM's `PolicyArn` resolution for an attachment/detachment on a role. Both must be closed before this issue is submitted. They are the first two steps of the operator-role provisioning that every lambda-core network-connector fixture in simparity-wire-aws-v1 performs, and because the attach never lands the rest of those fixtures never sees a connector at all (filed separately under lambda-core and lambda, see the cross-references at the end).

=== Cause 1 of 2: AttachRolePolicy answers HTTP 404 where AWS answers HTTP 200 with an empty body ===

AWS: Smithy (iam, awsQuery, com.amazonaws.iam#AWSIdentityManagementV20100508) AttachRolePolicy input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}; output Unit — an EMPTY body carried on HTTP 200. Modeled errors: InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), PolicyNotAttachableException (400/PolicyNotAttachable), UnmodifiableEntityException (400/UnmodifiableEntity), ServiceFailureException (500/ServiceFailure). AWS reserves the 404/NoSuchEntity refusal for a RoleName the account holds no role for or a PolicyArn that resolves to NO policy; attaching a policy AWS publishes in the arn:aws:iam::aws:policy/ namespace to a role that exists is a 200, after which ListAttachedRolePolicies reports the (PolicyArn, PolicyName) pair and the role's effective permissions include that policy's document. The recorded fixture step is AWS answering 200 for exactly this call, after the role it names was created in an earlier step of the same setup.

Emulator: the step answers HTTP 404. Recorded expectation was status 200; the replay reports `status: expected 200, got 404`. The 404 is one of the two the operation can produce, and NoSuchEntity is the only modeled error bound to 404, so the emulator is reporting the attach target as a missing entity. Hypothesis: the ARN is resolved against the emulator's AWS-managed-policy catalog constant (services/service-com-amazonaws-iam-awsidentitymanagementv20100508/src/state/managed_policy_catalog/published_policies.rs, AWS_MANAGED_POLICIES, read through `is_published_aws_managed_policy_arn` in state/managed_policy_catalog.rs), and an arn:aws:iam::aws:policy/ ARN that the catalog does not carry is refused as NoSuchEntity — i.e. catalog absence is reported as entity absence. The same class of refusal is already recorded on this catalog for other published ARNs (see cross-references), and the catalog's own doc comment states the rule outright.

Why: a client relying on AWS's behavior cannot grant a role a policy AWS publishes. A correct, published policy ARN is reported as nonexistent, which reads to the caller as its own typo; the role is left with no permissions at all, so everything downstream that proves the role is privileged refuses it. Any provisioning sequence (CLI, SDK, CloudFormation AWS::IAM::Role ManagedPolicyArns, CDK) that attaches an AWS-managed policy fails at that step.

Fix: the AWS-managed-policy catalog that AttachRolePolicy's PolicyArn resolution consults, and the AttachRolePolicy handler's refusal choice. The catalog must carry the published arn:aws:iam::aws:policy/ entries this fixture attaches (path plus friendly name plus document), and the handler must not report "AWS publishes this policy but this emulator's catalog has no entry" as 404 NoSuchEntity on a role that exists.

Traces: lambda-core-list-network-connectors-ambient#setup#6 (representative); cluster members lambdacore-get-network-connector-by-name-id-and-arn-equivalent#setup#5 and lambdacore-list-network-connector-versions-after-update-and-version-scoped-delete#setup#6.

=== Cause 2 of 2: DetachRolePolicy answers HTTP 404 where AWS answers HTTP 200 with an empty body ===

AWS: Smithy AttachRolePolicy's counterpart DetachRolePolicy input {RoleName required roleNameType @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required arnType @length 20-2048}; output Unit — EMPTY body on HTTP 200. Modeled errors: InvalidInputException (400/InvalidInput), LimitExceededException (409/LimitExceeded), NoSuchEntityException (404/NoSuchEntity), UnmodifiableEntityException (400/UnmodifiableEntity), ServiceFailureException (500/ServiceFailure). Detaching a policy that is attached to the named role is a 200, after which ListAttachedRolePolicies no longer reports the pair. The recorded teardown step is AWS answering 200.

Emulator: the step answers HTTP 404 — `status: expected 200, got 404`. Because 404/NoSuchEntity is the only 404 the operation models, the detach is likewise reporting a missing entity. Hypothesis: the same catalog resolution runs on the detach path, so the published ARN is unresolvable there too; the attach having failed (cause 1) also leaves nothing attached, which is a second, independent reason the emulator's detach path can reach NoSuchEntity. Both readings make the detach handler wrong in the same place: AWS's 404 for this call means "no such role, or that policy is not attached to it", and it must not be reached for a published ARN on an existing role whose attachment AWS would have accepted.

Why: a client cannot complete teardown. A caller unwinding its own provisioning gets a 404 on a call AWS answers 200, so cleanup scripts, CloudFormation stack deletes and CDK destroys abort or must be made to ignore a refusal that AWS does not give — and the role is then left behind with its attachments.

Fix: the same catalog and the DetachRolePolicy handler's refusal choice; the detach must resolve a published arn:aws:iam::aws:policy/ ARN exactly as the attach does and succeed with an empty 200 body when the pair is attached.

Traces: lambda-core-list-network-connectors-ambient#teardown#15 (representative); cluster members lambdacore-get-network-connector-by-name-id-and-arn-equivalent#teardown#13 and lambdacore-list-network-connector-versions-after-update-and-version-scoped-delete#teardown#21.

=== Relation to already-open issues ===
Open issues 20261130T131047Z-cloudformation-customer-profiles-ecs-iot-iam-attachrolepolicy-answers-404-nosuchentity-for-the-published.md (AWSCloudFormationReadOnlyAccess), 20261130T114614Z-codecommit-approval-state-checks-are-blocked-iam-attachrolepolicy.md (AWSCodeCommitPowerUser), 20261130T123411Z-cloudformation-iam-2-causes-the-aws-managed-policy.md, 20261130T123441Z-cloudformation-kms-s3-cdk-bootstrap-cannot-be-completed.md and 20261130T123411Z-iam-3-causes-attachuserpolicy-refuses-the-published-iamuserchangepassword.md describe the SAME catalog/refusal gap for other policy ARNs and other callers. NONE of them carries these fixture steps' replay keys — the replay reports both clusters with an empty `owned_by` and an empty `stub_path` — so none of them gates these steps, and a fixer closing them would never re-replay these fixtures. They are filed here so the wire steps are gated. Note also that cause 2 has NO prior issue of any kind: every open report on this catalog is about an attach.

## Evidence
One replay of trace_set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true, bootstrap_signal false, 9 fixtures replayed, 88 steps total, 53 passed, 12 mismatched, 0 errored, 23 blocked, score 60.2%, 5 divergence clusters. iam answers (earlier iam setup steps in the same fixtures pass), so this is a fidelity divergence and not a bootstrap gap.

Cause 1 — cluster divergence_key `service=iam|AttachRolePolicy|status=200->404|keys=status`:
  fixture_id: lambda-core-list-network-connectors-ambient
  step_key:   setup#6
  verdict:    mismatch
  detail:     status: expected 200, got 404
  Expected (AWS, recorded): HTTP 200, empty body.
  Actual (emulator):        HTTP 404. 404 is bound to exactly one modeled error for this operation, NoSuchEntityException (awsQueryError code `NoSuchEntity`, httpResponseCode 404); the fixture asserted only the status for this step, so the emulator's Error.Code/Error.Message text was not captured by the replay. The requirement this step states is the status: 200 with an empty body.
  affected (3): lambda-core-list-network-connectors-ambient#setup#6, lambdacore-get-network-connector-by-name-id-and-arn-equivalent#setup#5, lambdacore-list-network-connector-versions-after-update-and-version-scoped-delete#setup#6
  owned_by: [] ; stub_path: ""

Cause 2 — cluster divergence_key `service=iam|DetachRolePolicy|status=200->404|keys=status`:
  fixture_id: lambda-core-list-network-connectors-ambient
  step_key:   teardown#15
  verdict:    mismatch
  detail:     status: expected 200, got 404
  Expected (AWS, recorded): HTTP 200, empty body.
  Actual (emulator):        HTTP 404 (again NoSuchEntityException is the only 404 the operation models).
  affected (3): lambda-core-list-network-connectors-ambient#teardown#15, lambdacore-get-network-connector-by-name-id-and-arn-equivalent#teardown#13, lambdacore-list-network-connector-versions-after-update-and-version-scoped-delete#teardown#21
  owned_by: [] ; stub_path: ""

Downstream effect visible in the same replay (filed separately because they carry different service tokens): with the operator role left ungranted, lambda-core CreateNetworkConnector answers 400 instead of 202 (setup#7), and the subsequent ListNetworkConnectors reports an empty NetworkConnectors list (task#9). lambda-core's CreateNetworkConnector proves the OperatorRole against IAM over the in-process callback — services/service-com-amazonaws-lambdacore-lambdacoreapiservice/src/state/network.rs `unusable_operator_role`/`role_identity_documents` call ListAttachedRolePolicies, GetPolicy, GetPolicyVersion and ListRolePolicies and require ec2:CreateNetworkInterface and ec2:DeleteNetworkInterface to be Allowed — so an attach that never landed makes the role grant nothing.

Model grounding — smithy_query(query="operation", operation="AttachRolePolicy,DetachRolePolicy") on services/service-com-amazonaws-iam-awsidentitymanagementv20100508/smithy-model/com-amazonaws-iam-awsidentitymanagementv20100508.json:
  AttachRolePolicy: input {RoleName required @length 1-64 @pattern ^[\w+=,.@-]+$, PolicyArn required @length 20-2048}, output_shape Unit, errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/PolicyNotAttachable(400)/UnmodifiableEntity(400)/ServiceFailure(500).
  DetachRolePolicy: same input, output_shape Unit, errors InvalidInput(400)/LimitExceeded(409)/NoSuchEntity(404)/UnmodifiableEntity(400)/ServiceFailure(500).
  No message text is modelled for either, so no message wording is asserted here; the status is.

Catalog grounding — services/service-com-amazonaws-iam-awsidentitymanagementv20100508/src/state/managed_policy_catalog.rs documents the rule that produces this refusal: "An `arn:aws:iam::aws:policy/` ARN this catalog does not carry resolves to no policy, and a call addressed by such an ARN is refused as the missing entity `NoSuchEntityException` names" — and `is_published_aws_managed_policy_arn` is the single resolution every read, attachment and permissions-boundary put goes through. AWS_MANAGED_POLICIES in .../managed_policy_catalog/published_policies.rs is explicitly a partial list ("AWS's catalog runs to well over a thousand policies and this holds the entries this emulator knows of"), which is the gap.

## Steps to Reproduce
1. git_clone the repo, build and boot the emulator from the checkout.
2. Replay simparity-wire-aws-v1 (replay_wire_corpus). Observe the two iam clusters: `service=iam|AttachRolePolicy|status=200->404|keys=status` at lambda-core-list-network-connectors-ambient#setup#6 and `service=iam|DetachRolePolicy|status=200->404|keys=status` at lambda-core-list-network-connectors-ambient#teardown#15.
3. Minimal reproduction of cause 1: iam.CreateRole(RoleName='t-<unique>', AssumeRolePolicyDocument={Version:'2012-10-17',Statement:[{Effect:'Allow',Principal:{Service:'lambda.amazonaws.com'},Action:'sts:AssumeRole'}]}) -> 200. Then iam.AttachRolePolicy(RoleName='t-<unique>', PolicyArn=<the arn:aws:iam::aws:policy/ ARN the fixture's setup#6 attaches>).
   Expected: HTTP 200 with an empty body; iam.ListAttachedRolePolicies(RoleName='t-<unique>') then reports that (PolicyArn, PolicyName) pair.
   Observed: HTTP 404 (NoSuchEntity is the only 404 the operation models).
4. Minimal reproduction of cause 2: with that pair attached in AWS, iam.DetachRolePolicy(RoleName='t-<unique>', PolicyArn=<the same ARN>).
   Expected: HTTP 200 with an empty body; ListAttachedRolePolicies no longer reports the pair.
   Observed: HTTP 404.
5. To see which ARN the catalog is missing, call iam.GetPolicy(PolicyArn=<that ARN>) — the emulator reports it absent, which is the same catalog resolution the attach uses (`is_published_aws_managed_policy_arn`). Add the published entry (path, friendly name, PolicyId, DefaultVersionId, instants, IsAttachable, document) to AWS_MANAGED_POLICIES and make the attach/detach handlers resolve it.
6. Re-replay simparity-wire-aws-v1 and confirm BOTH lambda-core-list-network-connectors-ambient#setup#6 and lambda-core-list-network-connectors-ambient#teardown#15 pass, along with their cluster members in lambdacore-get-network-connector-by-name-id-and-arn-equivalent and lambdacore-list-network-connector-versions-after-update-and-version-scoped-delete. Note that these fixtures have 23 blocked steps behind the failing setup, so passing them may expose further divergences; those are separate findings, not this issue.
