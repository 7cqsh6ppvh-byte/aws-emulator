Issue-Severity: HIGH
Issue-Gap-Class: wrong-behavior
Issue-Commit: 1aa0f142fcc01b0e354e6520426c02d260d3074c

# Pod identity credentials are minted as a session of a role the IAM store does not hold, so the shared withdrawn-principal rule makes them speak for nobody

_Filed: 2026-11-29T20:40:16Z_
_Operation: AssumeRoleForPodIdentity | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `1aa0f142fcc01b0e354e6520426c02d260d3074c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AssumeRoleForPodIdentity` mints the credentials it returns through `sts_store::mint_role_session`, recording the session with `role_arn: Some(<the association's role ARN>)` and leaving `role_id` at its `None` default. The crate deliberately supports an association that names a role the account's IAM store holds NO record of — `resolved_role` says so in so many words and substitutes the id this crate minted for the role. But a session whose record carries a `role_arn` is judged by the tree's one shared rule `role_principal_is_withdrawn`, whose first arm answers `true` when the account holds no role at that ARN. Every service that resolves a temporary credential asks that question before it reads any policy (KMS, Secrets Manager and S3 all call `credential_principal_is_withdrawn`), so the 200 this operation answers hands the pod a credential those services refuse as speaking for nobody.

That is exactly the opposite of what this handler's own documentation promises for the value it returns: "They are minted through the emulator's credential store, so the session they identify is one the emulator will accept". The operation reports success and persists a `PodIdentitySession`, but the credential is dead on arrival for the common case the crate says it supports — an association pointing at a role the emulator's IAM was never asked to create (which is precisely how this crate's own test harness seeds every association).

Second symptom of the same defect: `resolved_role` DOES read IAM's `role_id` into `ResolvedRole.id` when the store holds the role, but `mint` never passes it as `NewSession.role_id`. The sts field it would fill exists for one reason — "a role deleted and created again under the same name is a different principal behind the same ARN" — so with `role_id: None` a pod identity session also survives its role being deleted and recreated, which `role_principal_is_withdrawn` documents as the case the id is carried for ("A session whose record carries no id (`minted_from` `None`) is withdrawn only by the role's absence").

## Evidence

The crate states it vends a session for a role IAM does not hold:

`services/service-com-amazonaws-eksauth-eksauthfrontend/src/state/role_session.rs:341-343`
```
/// An emulator whose IAM holds no record of the role still vends a session of it — the
/// association named it, and refusing here would make the exchange depend on a record EKS
/// does not require — with the id this service minted for the role standing in for IAM's.
```

and yet records that role ARN on the session, with no `role_id`:

`services/service-com-amazonaws-eksauth-eksauthfrontend/src/state/role_session.rs:293-300`
```
            external_id: plan.external_id.clone(),
            role_arn: Some(role.arn.clone()),
            ..sts_store::NewSession::new(
                identity,
                sts_store::SessionKind::AssumedRole,
                duration_seconds,
            )
```
(`NewSession::new` defaults `role_id: None` — `services/service-com-amazonaws-sts-awssecuritytokenservicev20110615/src/state.rs:376`.)

The shared rule that record is then judged by:

`services/service-com-amazonaws-sts-awssecuritytokenservicev20110615/src/state.rs:1517-1522`
```
    match resolve_role(iam, role_arn) {
        // The account holds no role at that ARN at all.
        None => true,
        // It holds one, but not the one this session was minted from.
        Some(held) => minted_from.is_some_and(|minted_from| minted_from != held.role_id),
    }
```
reached for any session carrying a `role_arn` via `Session::principal_is_withdrawn` (`state.rs:1390-1397`) and `credential_principal_is_withdrawn` (`state.rs:1544-1563`), described there as "The question every service that resolves a credential asks before it reads any policy, in ONE place" (`state.rs:1528-1530`). It is asked by:
- `services/service-com-amazonaws-kms-trentservice/src/service.rs:240`
- `services/service-com-amazonaws-secretsmanager-secretsmanager/src/service.rs:368`
- `services/service-com-amazonaws-s3-amazons3/src/service/withdrawn_credential.rs:56`

The handler promises the opposite about the same value:

`services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs:49-51`
```
//!    `AccessDeniedException` (400). They are minted through the emulator's credential
//!    store, so the session they identify is one the emulator will accept, and the
//!    session record is stored under its access key id with the instant it expires.
```

Nothing requires the role to exist in IAM for the association to be registered — `associate_pod_identity` only checks the ARN's SHAPE (`src/state.rs:281-283` calling `is_role_arn`, `src/state.rs:811`).

Test coverage: none. `Harness::seeded()` registers every association with a bare role ARN and never creates the role in IAM (`tests/all/assume_role_for_pod_identity.rs:93-106`, seeds at `:49`, `:56`, `:63`, `:70` — e.g. `role_arn: "arn:aws:iam::000000000000:role/pod-role"`), and no test in `tests/all/` ever signs a follow-up request with the credential the exchange returned, so the unusable credential is not pinned by anything.

## Steps to Reproduce

1. Mount EKS Auth, STS, IAM and KMS (or S3, or Secrets Manager) on one shared `engine::InMemoryEngine`.
2. Through the registration seam, `register_cluster("demo-cluster", "us-east-1")` and `associate_pod_identity("demo-cluster", "default", "app", "arn:aws:iam::000000000000:role/pod-role")` — exactly as `tests/all/assume_role_for_pod_identity.rs:93-106` does. Do NOT create `pod-role` in IAM (nothing asks you to: `associate_pod_identity` only checks the ARN's shape).
3. Issue a projected service account token for that pair with `Cluster::issue_service_account_token` and `POST /clusters/demo-cluster/assume-role-for-pod-identity` with it. Observe 200 and a `credentials` object.
4. Sign any KMS / S3 / Secrets Manager request with the returned `accessKeyId`. `sts_store::credential_principal_is_withdrawn` reads the session's `role_arn: Some("arn:aws:iam::000000000000:role/pod-role")`, `resolve_role` finds no such role, so `role_principal_is_withdrawn` returns `true` and the request is refused as a credential that speaks for nobody — contradicting the handler's "the session they identify is one the emulator will accept".
5. For the second symptom: create `pod-role` in IAM, run the exchange, delete the role and create it again under the same name with a new role id, then sign a request with the still-unexpired pod identity credential. Because `mint` never passed `NewSession.role_id`, `minted_from` is `None` and the recreated role revives the old session, which is the case `Session::role_id`'s documentation (sts `state.rs:262-270`) says that id is carried to prevent.
