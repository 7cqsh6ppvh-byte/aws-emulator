Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 690f58edf65f95da08a4cb9eeda0cddac3492761

# assumedRoleUser.arn reports the STS session ARN, not the IAM role ARN the model documents

_Filed: 2026-12-05T02:34:59Z_
_Operation: AssumeRoleForPodIdentity | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `690f58edf65f95da08a4cb9eeda0cddac3492761`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model documents `AssumedRoleUser$arn` as the ARN of the permanent IAM role: "The ARN of the IAM role that the temporary credentials authenticate to", and the response member that carries it as "An object with the permanent IAM role identity and the temporary session name" — i.e. `arn` is the PERMANENT role identity and `assumeRoleId` is the temporary session half.

The handler instead puts the ARN of the SESSION in that member: `arn: vended.assumed_role_user_arn`, which `role_session.rs` builds as `arn:<partition>:sts::<account>:assumed-role/<role name>/<session name>`. That value is not the ARN of an IAM role at all (namespace `sts`, resource type `assumed-role`, and it carries the per-call random session name), so a client that reads `assumedRoleUser.arn` to learn which IAM role the credentials authenticate to gets a session identity instead, and the permanent role ARN — which the crate already holds on the association record (`PodIdentityAssociationRecord::role_arn`, used two lines earlier for the log line and for the session plan) — is never reported.

The handler's own comment and the test that pins the value justify the substitution only by a belief about AWS ("which is what AWS reports for an assumed-role identity"), which is exactly the reason the modelled sentence contradicts. Note also that the already-fixed bootstrap issue for this service specified `arn` as "the association's IAM role ARN" and its Resolution section lists only the token-decoding deviation as deliberate, so this is not a rule a fixed issue introduced.

## Evidence

Smithy model (`smithy_query(query="doc", shape="AssumedRoleUser", member="arn")`):
  "The ARN of the IAM role that the temporary credentials authenticate to."
Smithy model (`smithy_query(query="doc", shape="AssumeRoleForPodIdentityResponse", member="assumedRoleUser")`):
  "An object with the permanent IAM role identity and the temporary session name."

Handler — services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs:450-456:
```
            assumed_role_user: AssumedRoleUser {
                // The ARN of the SESSION, which is what AWS reports for an assumed-role
                // identity — the role's own ARN is the `roleArn` the caller already holds
                // on the association.
                arn: vended.assumed_role_user_arn,
                assume_role_id: vended.assume_role_id,
            },
```
What that value is — services/service-com-amazonaws-eksauth-eksauthfrontend/src/state/role_session.rs:323-328:
```
fn assumed_role_user_arn(role: &ResolvedRole, session_name: &str) -> String {
    format!(
        "arn:{}:sts::{}:assumed-role/{}/{session_name}",
        role.partition, role.account, role.name
    )
}
```
The permanent role ARN is in hand at that point — services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs:409 (`assumed_role_arn: association.role_arn.clone()`) and :433 (`role_arn = %association.role_arn`).

Test coverage that currently pins the session ARN, with the belief-about-AWS reason the model sentence contradicts — services/service-com-amazonaws-eksauth-eksauthfrontend/tests/all/assume_role_for_pod_identity.rs:336-353:
```
        // `assumedRoleUser.arn` is the ARN of the SESSION the exchange vended — what AWS
        // reports for an assumed-role identity — not the ARN of the role, which the
        // caller already holds on the association: ...
        assert_eq!(
            body["assumedRoleUser"]["arn"].as_str(),
            Some(
                format!("arn:aws:sts::000000000000:assumed-role/{role_name}/{session_name}")
```
(the same expectation is repeated at tests/all/identity_authorization.rs:526-535, tests/all/rejection_errors.rs:1311-1312 and tests/all/assumed_role_user_id.rs:492-496).

## Steps to Reproduce

1. Register a cluster `demo-cluster` through `ComAmazonawsEksauthEksauthfrontendState::register_cluster` and an association binding `default`/`my-sa` to `arn:aws:iam::000000000000:role/pod-role` (`Cluster::associate_pod_identity`).
2. Issue a projected service account token for that pair with `Cluster::issue_service_account_token` (`ServiceAccountTokenRequest::for_pod("default", "my-sa", "demo-pod")`).
3. POST /clusters/demo-cluster/assume-role-for-pod-identity with `{"token":"<that token>"}`.
4. Read `assumedRoleUser.arn` in the 200 response: it is `arn:aws:sts::000000000000:assumed-role/pod-role/eks-demo-cluster-demo-pod-<uuid>`.
5. Compare with the modelled member documentation, "The ARN of the IAM role that the temporary credentials authenticate to" / "the permanent IAM role identity": the expected value is the association's role ARN `arn:aws:iam::000000000000:role/pod-role`, while the session identity is already reported in `assumedRoleUser.assumeRoleId`.
