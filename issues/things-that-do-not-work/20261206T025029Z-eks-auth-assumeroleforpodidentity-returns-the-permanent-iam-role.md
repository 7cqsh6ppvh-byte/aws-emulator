Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: eks-auth.pod-identity-native-round-trip-success eks-auth.pod-identity-no-matching-association-rejected eks-auth.pod-identity-wrong-audience-token-rejected eks-auth.pod-identity-association-deleted-rejected eks-auth.pod-identity-association-role-update-takes-effect eks-auth.pod-identity-concurrent-valid-token-all-succeed eks-auth.pod-identity-target-role-chain-binds-to-the-generated-external-id eks-auth.pod-identity-repeated-calls-issue-fresh-credentials eks-auth.pod-identity-credentials-scoped-to-role-permissions-rejected eks-auth.pod-identity-association-policy-intersects-the-role-permissions
Issue-Shape-Id: com.amazonaws.eksauth#EKSAuthFrontend
Issue-Key: eks-auth.pod-identity-native-round-trip-success|run#12|AssertionError|assert assumed_arn.startswith(expected_assumed_prefix), (
Issue-Key: eks-auth.pod-identity-no-matching-association-rejected|run#9|AssertionError|assert good_arn.startswith(expected_prefix), f"EXPECTED_PREFIX={expected_prefix!r} GOT={good_arn!r}"
Issue-Key: eks-auth.pod-identity-wrong-audience-token-rejected|run#13|AssertionError|assert resp["assumedRoleUser"]["arn"].startswith(expected_prefix), (
Issue-Key: eks-auth.pod-identity-association-deleted-rejected|run#10|AssertionError|assert before["assumedRoleUser"]["arn"].startswith(expected_prefix), (
Issue-Key: eks-auth.pod-identity-association-role-update-takes-effect|run#12|AssertionError|assert first["assumedRoleUser"]["arn"].startswith(expected_prefix_1), (
Issue-Key: eks-auth.pod-identity-concurrent-valid-token-all-succeed|run#12|AssertionError|assert r["assumedRoleUser"]["arn"].startswith(expected_prefix), (
Issue-Key: eks-auth.pod-identity-target-role-chain-binds-to-the-generated-external-id|run#32|AssertionError|assert unchained["assumedRoleUser"]["arn"].startswith(expected_initial), (
Issue-Key: eks-auth.pod-identity-repeated-calls-issue-fresh-credentials|run#17|AssertionError|assert first_session != second_session, (
Issue-Key: eks-auth.pod-identity-credentials-scoped-to-role-permissions-rejected|run#17|AssertionError|assert message == expected, f"EXPECTED_MESSAGE={expected!r} GOT={message!r}"
Issue-Key: eks-auth.pod-identity-association-policy-intersects-the-role-permissions|run#42|AssertionError|assert message == expected, f"leg 1 DeleteObject: EXPECTED_MESSAGE={expected!r} GOT={message!r}"
Issue-Commit: f6769ba62df8777381c831afe2210536b528fc63

# eks-auth: AssumeRoleForPodIdentity returns the permanent IAM role ARN in assumedRoleUser.arn instead of the STS assumed-role session ARN, so every vended pod identity is misreported

> _Note: this issue was identified against the code base at commit `f6769ba62df8777381c831afe2210536b528fc63`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AssumeRoleForPodIdentity

## Description
Cause 1 of 1: `assumedRoleUser.arn` on a successful AssumeRoleForPodIdentity carries the association's permanent IAM role ARN (`arn:aws:iam::<account>:role/<role-name>`) rather than the STS assumed-role ARN of the session that was actually minted (`arn:aws:sts::<account>:assumed-role/<role-name>/<session-name>`). Failing checks: eks-auth.pod-identity-native-round-trip-success, eks-auth.pod-identity-no-matching-association-rejected, eks-auth.pod-identity-wrong-audience-token-rejected, eks-auth.pod-identity-association-deleted-rejected, eks-auth.pod-identity-association-role-update-takes-effect, eks-auth.pod-identity-concurrent-valid-token-all-succeed, eks-auth.pod-identity-target-role-chain-binds-to-the-generated-external-id, eks-auth.pod-identity-repeated-calls-issue-fresh-credentials, eks-auth.pod-identity-credentials-scoped-to-role-permissions-rejected, eks-auth.pod-identity-association-policy-intersects-the-role-permissions.

AWS: Smithy (com.amazonaws.eksauth) — AssumeRoleForPodIdentity output member `assumedRoleUser` targets `AssumedRoleUser` (required), whose members are `arn` (String, required) and `assumeRoleId` (String, required); HTTP 200 on POST /clusters/{clusterName}/assume-role-for-pod-identity. The model does not constrain the ARN's text, so the requirement here is recorded behavior: every one of the ten checks was measured against real AWS and records that the identity returned for a pod-identity exchange lives in the `sts` namespace as an assumed-role session, not in `iam` as a role. The general form is `arn:<partition>:sts:<region-field>:<account>:assumed-role/<role-name>/<session-name>`, where `<role-name>` is the last path element of the association's roleArn (the TARGET role when the association chains into one), and `<session-name>` is the per-call role session name EKS Pod Identity mints, `eks-<clusterName>-<podName>-<uuid>`. Only the fixed text `arn:`, `:sts:`, `:assumed-role/`, the `/` separator and the `eks-` prefix are part of the template; the partition, account, role name, cluster name, pod name and UUID all come from the request, the resolved association and the mint, and no single recorded value (e.g. `sim2real-eksa-podrole-6571a8882ebb`) is part of it. Consequently the session portion differs on every call for the same identity, while the role portion is stable.

Emulator: it returns the role ARN verbatim. services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs builds `AssumedRoleUser { arn: vended.role_arn, .. }` and the comment above it states the choice deliberately ("the PERMANENT half is this member ... The session's own `sts` assumed-role identity is not a role ARN at all"). Replay shows `arn:aws:iam::000000000000:role/<role>` where the check expected a value starting with `arn:aws:sts::000000000000:assumed-role/<role>`. The emulator does hold the correct value: the same handler mints `session_name = eks-<clusterName>-<podName>-<uuid>` and registers the session in the credential store, and when those vended credentials are used the emulator's OWN downstream denial messages name the session correctly, e.g. `User: arn:aws:sts::000000000000:assumed-role/<role>/eks-<cluster>-<pod>-<uuid> is not authorized to perform: iam:ListRoles ...`. So the divergence is purely in what this response member is populated with, and it is self-inconsistent with the principal the rest of the emulator attributes to the very credentials it just issued.

Three observable consequences, all one cause: (a) the ARN namespace/resource type is wrong (`iam`/`role/` instead of `sts`/`assumed-role/`); (b) the session name is absent, so two successive exchanges for the same service account report an identical `assumedRoleUser.arn` and a caller splitting the last `/` segment sees the ROLE NAME where the per-call session name belongs — `eks-auth.pod-identity-repeated-calls-issue-fresh-credentials` got `'sim2real-eksa-podrole-ba1c41bade5a'` as the "session" on both calls; (c) a client that composes an expected access-denied message from `assumedRoleUser.arn` disagrees with the principal the emulator itself puts in that message, which is exactly how eks-auth.pod-identity-credentials-scoped-to-role-permissions-rejected and eks-auth.pod-identity-association-policy-intersects-the-role-permissions fail (expected `User: arn:aws:iam::...:role/<role> ...`, got `User: arn:aws:sts::...:assumed-role/<role>/<session> ...` — the fixed text of that AWS message, `User: <principal> is not authorized to perform: <action> on resource: <resource> because no identity-based policy allows the <action> action`, matched; only the principal rendered from this member diverged).

Why: a client relying on AWS's behavior reads `assumedRoleUser.arn` to learn WHICH SESSION it is running as. Agents and sidecars that log, tag, or correlate the pod identity by its assumed-role ARN record a role instead of a session and cannot distinguish two concurrent or successive pods sharing one role; code that parses the session name out of the ARN (the documented `eks-<cluster>-<pod>-<uuid>`, which carries the pod name) extracts the role name instead and mis-attributes activity; and policy/trust reasoning that matches on `arn:aws:sts:...:assumed-role/...` (CloudTrail correlation, `aws:PrincipalArn` style comparisons, IAM condition keys) never matches, while comparing the member against the denial principal the emulator itself returns yields a contradiction. Because every successful exchange is affected, the misreport is not an edge case.

Fix: the AssumeRoleForPodIdentity handler's response construction in services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs — populate `assumedRoleUser.arn` from the vended session's assumed-role identity (the same principal the credential store already records for the minted access key, i.e. the role the chain ends at plus the `session_name` the handler generated) rather than from the association's role ARN, and correct the comment that justifies the current value. The session minting in crate::state::vend_pod_identity_session already produces both halves, so no new state is needed; `assumeRoleId` stays the unique-id half of the pair.

Traces: the ten failing checks listed above; handler citation services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs lines 362-370 (session name) and 453-462 (the response member). Open eks-auth issues 20261204T164543Z-eks-auth-assumeroleforpodidentity-error-response--r2.md (token-rejection verdict) and 20261205T130115Z-eks-auth-assumeroleforpodidentity-maintainability--r4.md (base64url codec) touch the same operation but neither covers this response member.

## Evidence
Expected (recorded against real AWS) vs actual (replay), same operation, HTTP 200 success path:

1. eks-auth.pod-identity-native-round-trip-success
   EXPECTED_PREFIX='arn:aws:sts::000000000000:assumed-role/sim2real-eksa-podrole-6571a8882ebb'
   GOT='arn:aws:iam::000000000000:role/sim2real-eksa-podrole-6571a8882ebb'

2. eks-auth.pod-identity-no-matching-association-rejected (positive leg)
   EXPECTED_PREFIX='arn:aws:sts::000000000000:assumed-role/sim2real-eksa-podrole-3ffbb845870c'
   GOT='arn:aws:iam::000000000000:role/sim2real-eksa-podrole-3ffbb845870c'

3. eks-auth.pod-identity-wrong-audience-token-rejected (positive control)
   expected prefix 'arn:aws:sts::000000000000:assumed-role/sim2real-eksa-podrole-022a71a8694a'
   GOT 'arn:aws:iam::000000000000:role/sim2real-eksa-podrole-022a71a8694a'

4. eks-auth.pod-identity-association-role-update-takes-effect
   "expected assumed role arn to start with 'arn:aws:sts::000000000000:assumed-role/sim2real-eksa-podrole-5aa16859fdbd', got 'arn:aws:iam::000000000000:role/sim2real-eksa-podrole-5aa16859fdbd'"

5. eks-auth.pod-identity-concurrent-valid-token-all-succeed
   "expected assumedRoleUser.arn to start with 'arn:aws:sts::000000000000:assumed-role/sim2real-eksa-podrole-dd6d43304543', got 'arn:aws:iam::000000000000:role/sim2real-eksa-podrole-dd6d43304543'"

6. eks-auth.pod-identity-association-deleted-rejected (positive control; the assertion message prints role_arn and the returned arn, which are byte-identical — that identity is the defect)
   "positive control did not assume 'arn:aws:iam::000000000000:role/sim2real-eksa-podrole-7f25b19f6169': 'arn:aws:iam::000000000000:role/sim2real-eksa-podrole-7f25b19f6169'"

7. eks-auth.pod-identity-target-role-chain-binds-to-the-generated-external-id
   "with no targetRoleArn the vended identity must be the initial role's; assumedRoleUser.arn is 'arn:aws:iam::000000000000:role/sim2real-chain-init-47804faadb55', expected a session under 'arn:aws:sts::000000000000:assumed-role/sim2real-chain-init-47804faadb55'"

8. eks-auth.pod-identity-repeated-calls-issue-fresh-credentials — the missing session segment surfaces directly
   "expected a fresh session name per call, got 'sim2real-eksa-podrole-ba1c41bade5a' twice"
   (the check takes the segment after the last '/' of assumedRoleUser.arn; with a role ARN that segment is the role name, identical on every call)

9. eks-auth.pod-identity-credentials-scoped-to-role-permissions-rejected — the member disagrees with the principal the emulator itself reports for the credentials it just vended
   EXPECTED_MESSAGE='User: arn:aws:iam::000000000000:role/sim2real-eksa-podrole-37ebc35ff801 is not authorized to perform: iam:ListRoles on resource: arn:aws:iam::000000000000:role/ because no identity-based policy allows the iam:ListRoles action. ...'
   GOT='User: arn:aws:sts::000000000000:assumed-role/sim2real-eksa-podrole-37ebc35ff801/eks-sim2real-eksauth-d5afb23a1ba9-sim2real-pod-c768564d4935-d8b6ff19-b732-4293-9bbd-ae66e67cc64c is not authorized to perform: iam:ListRoles ...'
   (expected side is composed from assumedRoleUser.arn; the GOT principal is the correctly-formed session ARN, proving the emulator holds the right value)

10. eks-auth.pod-identity-association-policy-intersects-the-role-permissions (leg 1 DeleteObject), same shape
    EXPECTED_MESSAGE='User: arn:aws:iam::000000000000:role/sim2real-sesspol-pod-2131650b23fe is not authorized to perform: s3:DeleteObject on resource: "arn:aws:s3:::<bucket>/<key>" because no identity-based policy allows the s3:DeleteObject action'
    GOT='User: arn:aws:sts::000000000000:assumed-role/sim2real-sesspol-pod-2131650b23fe/eks-sim2real-sesspol-f7fbf48da5e4-sim2real-sesspol-pod-1cb19870-4e22-4a04-af71-6e4a1e33449c is not authorized to perform: s3:DeleteObject ...'

Source of the divergence — services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs:453-462:
            assumed_role_user: AssumedRoleUser {
                // ... the PERMANENT half is this member ...
                arn: vended.role_arn,
                assume_role_id: vended.assume_role_id,
            },
and the session name that is minted but never reported, same file :366-370:
        let session_name = format!(
            "eks-{}-{pod_name}-{}",
            input.cluster_name,
            crate::state::random_uuid()
        );

Model: com.amazonaws.eksauth#AssumedRoleUser { arn: String (required), assumeRoleId: String (required) }; AssumeRoleForPodIdentity output requires assumedRoleUser. Account id 000000000000, cluster/role/pod names, UUIDs and the authorization id in the messages above are per-run values, not part of any requirement.

## Steps to Reproduce
1. Create an EKS cluster and a Pod Identity association binding namespace/serviceAccount "default"/"default" to an IAM role (CreatePodIdentityAssociation).
2. Mint a service-account token bound to a Pod object in that namespace (TokenRequest with boundObjectRef, audience pods.eks.amazonaws.com) so the token carries the kubernetes.io/pod claim.
3. Call eks-auth AssumeRoleForPodIdentity(clusterName=<cluster>, token=<token>). It answers HTTP 200.
4. Inspect assumedRoleUser.arn: it is `arn:aws:iam::<account>:role/<role-name>` (the association's roleArn verbatim). Real AWS returns `arn:aws:sts::<account>:assumed-role/<role-name>/eks-<cluster>-<pod>-<uuid>`.
5. Call step 3 again with a fresh token for the same identity and compare: assumedRoleUser.arn is byte-identical, so the per-call session name is unobservable (reproduces eks-auth.pod-identity-repeated-calls-issue-fresh-credentials).
6. Use the credentials returned in step 3 to call an action the role does not allow (e.g. iam:ListRoles, or s3:DeleteObject on an object in a bucket the role cannot delete from). The resulting AccessDenied message names `User: arn:aws:sts::<account>:assumed-role/<role-name>/eks-<cluster>-<pod>-<uuid>` — the session ARN that assumedRoleUser.arn should have carried in step 4 (reproduces the two message-mismatch checks).
7. Replay the ten checks in trace_ids to confirm.
