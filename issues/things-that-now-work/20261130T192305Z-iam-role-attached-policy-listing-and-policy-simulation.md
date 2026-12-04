Issue-Source: trace-sweep-divergence
Issue-Trace: iam-acquire-role-backup-service-lifecycle
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: iam-acquire-role-backup-service-lifecycle iam-role-policies-pagination iam-ebecs-events-role-run-task-pass-role-simulation
Issue-Shape-Id: com.amazonaws.iam#AWSIdentityManagementV20100508
Issue-Key: iam|ListAttachedRolePolicies|2xx->2xx|$.ListAttachedRolePoliciesResponse.ListAttachedRolePoliciesResult.AttachedPolicies.member[*].PolicyArn
Issue-Key: iam|ListAttachedRolePolicies|2xx->2xx|$.ListAttachedRolePoliciesResponse.ListAttachedRolePoliciesResult.AttachedPolicies.member[*].PolicyName
Issue-Key: iam|ListAttachedRolePolicies|2xx->2xx|$.ListAttachedRolePoliciesResponse.ListAttachedRolePoliciesResult.AttachedPolicies.member[*]
Issue-Key: iam|SimulatePrincipalPolicy|2xx->2xx|$.SimulatePrincipalPolicyResponse.SimulatePrincipalPolicyResult.EvaluationResults.member[*].EvalResourceName
Issue-Commit: bc83987fcdf03d7311a2589b04471b3215da6fcf

# iam: role attached-policy listing and policy simulation answer with wrong values

> _Note: this issue was identified against the code base at commit `bc83987fcdf03d7311a2589b04471b3215da6fcf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListAttachedRolePolicies

## Description
THREE CAUSES in IAM's role read paths. All three answer 200 with the correct shape and the wrong contents. A fixer must close all three before submitting.

Cause 1 of 3 — ListAttachedRolePolicies re-orders the attached-policy list.
AWS: Smithy: ListAttachedRolePolicies -> ListAttachedRolePoliciesResponse.AttachedPolicies (attachedPoliciesListType of AttachedPolicy{PolicyName, PolicyArn}); the operation is @paginated on Marker/MaxItems, so the list order is part of the contract — a page boundary is only meaningful if the order is stable and reproducible. Recorded behavior only for the ordering rule: AWS returns the policies in the order they were attached to the role, so the role in this fixture lists AWSBackupServiceRolePolicyForRestores at member[0] and AWSBackupServiceRolePolicyForBackup at member[1].
Emulator: returns the same two policies in the opposite order — AWSBackupServiceRolePolicyForBackup at member[0], AWSBackupServiceRolePolicyForRestores at member[1]. Hypothesis: the handler sorts the attachment set (by policy name or by the backing map's iteration order) instead of preserving attachment order.
Why: a client that reads AttachedPolicies[0], or that pages with MaxItems=1 and then continues from the Marker, gets a different policy than on AWS, and a teardown that detaches in list order detaches in the wrong sequence.
Fix: the ListAttachedRolePolicies handler / the role state that records attachments — the attachment set must be stored and served in insertion order rather than re-sorted.
Traces: iam-acquire-role-backup-service-lifecycle#task#3 (its teardown#4 step shows the same inversion).

Cause 2 of 3 — ListAttachedRolePolicies omits an attached managed policy entirely.
AWS: as above: AttachedPolicies lists every managed policy currently attached to the role, one AttachedPolicy per attachment, with PolicyName and PolicyArn.
Emulator: for a role with four managed policies attached, the response carries only three members — member[3], the AttachedPolicy for arn:aws:iam::aws:policy/AmazonVPCReadOnlyAccess (PolicyName AmazonVPCReadOnlyAccess), is absent.
Why: a client enumerating a role's permissions under-reports them: a policy that is attached is invisible, so a permissions audit passes a role it should flag and a detach-then-delete teardown leaves the attachment behind.
Fix: the role state's managed-policy attachment set and the AttachRolePolicy path that populates it (an attach that the control plane refuses, or silently drops, leaves the listing short). This is adjacent to open issue 20261130T145441Z-iam-managed-policy-attach-and-detach-answer-404.md (AttachRolePolicy/DetachRolePolicy answering 404 where AWS answers 200) — that issue carries the AttachRolePolicy and DetachRolePolicy replay keys of this fixture but NOT this ListAttachedRolePolicies key, so the listing gap is not exercised by its replay and must be closed here.
Traces: iam-role-policies-pagination#task#10.

Cause 3 of 3 — SimulatePrincipalPolicy resolves EvalResourceName into a concrete ARN instead of returning the resource-type ARN template.
AWS: Smithy: SimulatePrincipalPolicy -> SimulatePolicyResponse.EvaluationResults (EvaluationResult). EvaluationResult.EvalResourceName is documented: 'The ARN template for the simulated resource type (for example, arn:${Partition}:s3:::${BucketName}/${KeyName}), or * if no ARN format is defined for the action. This is not a specific customer-provided resource ARN. To find the decision for a specific resource, use ResourceSpecificResults.' So the required value is the template for the action's resource type, with its ${...} placeholders intact — here arn:aws:iam::${Account}:${ResourceType}/${ResourceName} for the simulated iam:PassRole evaluation.
Emulator: returns 'arn:aws:iam::000000000000:role/' — it has substituted the account placeholder with the account id, substituted ${ResourceType} with a resource type, and dropped ${ResourceName} to the empty string, producing a concrete-looking ARN that names no resource.
Why: the documented contract is inverted — a client that reads EvalResourceName to learn which resource TYPE an evaluation applies to (and that is told explicitly not to read it as a specific resource) is handed a malformed per-resource ARN with an empty name, so resource-type-driven policy analysis mis-classifies the result.
Fix: the SimulatePrincipalPolicy handler's EvaluationResult serialisation — EvalResourceName must be emitted as the action's resource-type ARN template (placeholders unexpanded), or '*' when the action defines no ARN format; variable expansion belongs only in ResourceSpecificResults[].EvalResourceName.
Traces: iam-ebecs-events-role-run-task-pass-role-simulation#task#4.

## Evidence
Replayed against the emulator built from this checkout (emulator_up=true, 1836 steps, 61 mismatched). All three clusters report owned_by=[] and stub_path="".

Cause 1 — fixture iam-acquire-role-backup-service-lifecycle step task#3, ListAttachedRolePolicies, expected 200 got 200:
  $...AttachedPolicies.member[0].PolicyArn: expected 'arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForRestores', got 'arn:aws:iam::aws:policy/service-role/AWSBackupServiceRolePolicyForBackup'
  $...AttachedPolicies.member[0].PolicyName: expected 'AWSBackupServiceRolePolicyForRestores', got 'AWSBackupServiceRolePolicyForBackup'
  $...AttachedPolicies.member[1].PolicyArn: expected '...AWSBackupServiceRolePolicyForBackup', got '...AWSBackupServiceRolePolicyForRestores'
  $...AttachedPolicies.member[1].PolicyName: expected 'AWSBackupServiceRolePolicyForBackup', got 'AWSBackupServiceRolePolicyForRestores'
  Also affected: iam-acquire-role-backup-service-lifecycle#teardown#4 (same inversion).

Cause 2 — fixture iam-role-policies-pagination step task#10, ListAttachedRolePolicies, expected 200 got 200:
  $...AttachedPolicies.member[3]: missing — expected {'PolicyArn': 'arn:aws:iam::aws:policy/AmazonVPCReadOnlyAccess', 'PolicyName': 'AmazonVPCReadOnlyAccess'}, got None.

Cause 3 — fixture iam-ebecs-events-role-run-task-pass-role-simulation step task#4, SimulatePrincipalPolicy, expected 200 got 200:
  $...EvaluationResults.member[1].EvalResourceName: expected 'arn:aws:iam::${Account}:${ResourceType}/${ResourceName}', got 'arn:aws:iam::000000000000:role/'
  (Smithy doc for EvaluationResult.EvalResourceName states the value is the resource-type ARN template and 'is not a specific customer-provided resource ARN'.)

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Cause 1: replay fixture iam-acquire-role-backup-service-lifecycle and inspect step task#3 (ListAttachedRolePolicies on the backup role that had AWSBackupServiceRolePolicyForRestores attached first, then AWSBackupServiceRolePolicyForBackup). Compare AttachedPolicies member order with the recording — the emulator serves them inverted. Step teardown#4 shows the same.
3. Cause 2: replay fixture iam-role-policies-pagination and inspect step task#10 (ListAttachedRolePolicies after four managed policies were attached in setup). Count AttachedPolicies members: the emulator returns three; the AttachedPolicy for arn:aws:iam::aws:policy/AmazonVPCReadOnlyAccess is absent.
4. Cause 3: replay fixture iam-ebecs-events-role-run-task-pass-role-simulation and inspect step task#4 (SimulatePrincipalPolicy). Read EvaluationResults[1].EvalResourceName: the emulator returns a substituted ARN with an empty resource name instead of the ${...} resource-type template.
