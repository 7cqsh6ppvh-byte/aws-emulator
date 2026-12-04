// SPDX-License-Identifier: CC0-1.0

//! The IAM authorization AWS takes in FRONT of this control plane, end to end over
//! the awsQuery wire.
//!
//! RULE: every action of this service is authorized at the IAM layer BEFORE the
//! handler resolves anything the request named — the identity the signing
//! credential speaks for must hold an identity-based policy allowing
//! `redshift:<OperationName>`, and a request no such policy allows is refused HTTP
//! 403 `AccessDenied` with IAM's own sentence, naming the caller's ARN, the action
//! and the ARN of the resource the request was made on, whether or not that
//! resource exists. A grant written afterwards admits the identical call, and an
//! explicit `Deny` refuses it again.
//!
//! The rows span what the rule generalises over: the OPERATION asked for (a
//! failover, a report, a delete, a tag write), the KIND of resource the request
//! addresses (a cluster, a parameter group, a resource named by ARN outright, and a
//! request that addresses no resource of this service at all), the KIND of identity
//! that signed (an IAM user's own long-term key, a session assumed on a role), and
//! the SHAPE of the grant in force (none at all, one about another action, one about
//! this action, one scoped to a resource, and an explicit deny).
//!
//! The identities are real: each is made with IAM's and AWS STS's own operations
//! over the same engine, so the policies this gate reads are the documents
//! `iam:PutUserPolicy` and `iam:PutRolePolicy` wrote.
//!
//! The harness is shared with [`crate::cluster_lifecycle`], which owns it.

use service_com_amazonaws_redshift_redshiftserviceversion20121201::state;

use crate::cluster_lifecycle::{Answer, Emulator, DEFAULT_ACCESS_KEY_ID, REGION};

/// The error code the authorization layer refuses an unauthorized caller with, and
/// the status it answers.
const ACCESS_DENIED: &str = "AccessDenied";
const ACCESS_DENIED_STATUS: u16 = 403;

/// A trust policy granting the account permission to assume a role, so a role
/// session can be minted at all.
const TRUST_POLICY: &str = concat!(
    r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","#,
    r#""Principal":{"AWS":"arn:aws:iam::000000000000:root"},"Action":"sts:AssumeRole"}]}"#
);

/// One IAM or AWS STS call of a fixture, which must succeed.
async fn fixture(
    emulator: &Emulator,
    case: &str,
    signing_name: &str,
    version: &str,
    action: &str,
    params: &[(&str, &str)],
) -> Answer {
    let answer = emulator
        .call_query_as(DEFAULT_ACCESS_KEY_ID, signing_name, version, action, params)
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: the fixture {action} must succeed, got {} with body {}",
        answer.status, answer.body
    );
    answer
}

/// The text of `member` in a fixture answer.
fn member(case: &str, answer: &Answer, name: &str) -> String {
    answer
        .text(name)
        .unwrap_or_else(|| panic!("case {case:?}: the answer carries no {name}: {}", answer.body))
}

/// An IAM user carrying a long-term access key and NO policy at all, as a client
/// makes one: answers the user's ARN and the key id.
async fn user_with_no_policy(emulator: &Emulator, case: &str, user_name: &str) -> (String, String) {
    let created = fixture(
        emulator,
        case,
        "iam",
        "2010-05-08",
        "CreateUser",
        &[("UserName", user_name)],
    )
    .await;
    let minted = fixture(
        emulator,
        case,
        "iam",
        "2010-05-08",
        "CreateAccessKey",
        &[("UserName", user_name)],
    )
    .await;
    (
        member(case, &created, "Arn"),
        member(case, &minted, "AccessKeyId"),
    )
}

/// Write `document` as an inline policy of the IAM user `user_name`.
async fn put_user_policy(emulator: &Emulator, case: &str, user_name: &str, document: &str) {
    fixture(
        emulator,
        case,
        "iam",
        "2010-05-08",
        "PutUserPolicy",
        &[
            ("UserName", user_name),
            ("PolicyName", "redshift-grant"),
            ("PolicyDocument", document),
        ],
    )
    .await;
}

/// Remove that inline policy again, so the grant it carried is lifted.
async fn delete_user_policy(emulator: &Emulator, case: &str, user_name: &str) {
    fixture(
        emulator,
        case,
        "iam",
        "2010-05-08",
        "DeleteUserPolicy",
        &[("UserName", user_name), ("PolicyName", "redshift-grant")],
    )
    .await;
}

/// A session assumed on a role carrying `document` as its only inline policy (none
/// when `document` is `None`): answers the session's ARN and its access key id.
async fn role_session(
    emulator: &Emulator,
    case: &str,
    role_name: &str,
    document: Option<&str>,
) -> (String, String) {
    let created = fixture(
        emulator,
        case,
        "iam",
        "2010-05-08",
        "CreateRole",
        &[
            ("RoleName", role_name),
            ("AssumeRolePolicyDocument", TRUST_POLICY),
        ],
    )
    .await;
    let role_arn = member(case, &created, "Arn");
    if let Some(document) = document {
        fixture(
            emulator,
            case,
            "iam",
            "2010-05-08",
            "PutRolePolicy",
            &[
                ("RoleName", role_name),
                ("PolicyName", "redshift-grant"),
                ("PolicyDocument", document),
            ],
        )
        .await;
    }
    let assumed = fixture(
        emulator,
        case,
        "sts",
        "2011-06-15",
        "AssumeRole",
        &[
            ("RoleArn", role_arn.as_str()),
            ("RoleSessionName", "authorization-probe"),
        ],
    )
    .await;
    (
        member(case, &assumed, "Arn"),
        member(case, &assumed, "AccessKeyId"),
    )
}

/// A policy document allowing `action` on `resource`.
fn allow(action: &str, resource: &str) -> String {
    format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow",
         "Action":"{action}","Resource":"{resource}"}}]}}"#
    )
}

/// A policy document that allows `action` on `*` and denies it again.
fn allow_then_deny(action: &str) -> String {
    format!(
        r#"{{"Version":"2012-10-17","Statement":[
         {{"Effect":"Allow","Action":"{action}","Resource":"*"}},
         {{"Effect":"Deny","Action":"{action}","Resource":"*"}}]}}"#
    )
}

/// The sentence IAM refuses a call no identity-based policy allows with, for a
/// request that was made ON `resource`.
fn denied_over(principal: &str, action: &str, resource: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} on resource: {resource} \
         because no identity-based policy allows the {action} action"
    )
}

/// The same sentence for a request that addressed no resource of this service, which
/// names none.
fn denied_over_everything(principal: &str, action: &str) -> String {
    format!(
        "User: {principal} is not authorized to perform: {action} \
         because no identity-based policy allows the {action} action"
    )
}

/// Assert `answered` is the authorization layer's refusal carrying `message`.
fn assert_denied(case: &str, answered: &Answer, message: &str) {
    assert_eq!(
        (
            answered.status,
            answered.error_code().as_deref(),
            answered.text("Message").as_deref()
        ),
        (ACCESS_DENIED_STATUS, Some(ACCESS_DENIED), Some(message)),
        "case {case:?}: expected {ACCESS_DENIED_STATUS} {ACCESS_DENIED} with {message:?}, got \
         {} / {:?} with body {}",
        answered.status,
        answered.error_code(),
        answered.body
    );
}

/// One call the rule is asserted over: the action, the parameters, and the ARN of
/// the resource the request is made on (`None` for a request that addresses no
/// resource of this service).
struct Call {
    case: &'static str,
    action: &'static str,
    params: Vec<(&'static str, String)>,
    resource: Option<String>,
}

/// The ARN of a resource of this service in the Region the harness signs for.
fn arn(segment: &str, name: &str) -> String {
    format!(
        "arn:aws:redshift:{REGION}:{}:{segment}:{name}",
        engine::emulator_account_id()
    )
}

/// The calls the rule is asserted over, spanning the operations and the kinds of
/// resource a request of this service addresses.
///
/// Every one of them names a resource the account does NOT hold, so the answer a
/// granted caller gets is the service layer's not-found fault — which is what makes
/// the ORDER visible: AWS refuses the caller before it looks the resource up.
fn calls() -> Vec<Call> {
    let cluster = "never-created-cluster";
    vec![
        Call {
            case: "a failover, which acts on the cluster it names",
            action: "FailoverPrimaryCompute",
            params: vec![("ClusterIdentifier", cluster.to_string())],
            resource: Some(arn("cluster", cluster)),
        },
        Call {
            case: "a report scoped to one cluster",
            action: "DescribeClusters",
            params: vec![("ClusterIdentifier", cluster.to_string())],
            resource: Some(arn("cluster", cluster)),
        },
        Call {
            case: "a report over every cluster, which addresses no resource",
            action: "DescribeClusters",
            params: Vec::new(),
            resource: None,
        },
        Call {
            case: "a parameter group delete",
            action: "DeleteClusterParameterGroup",
            params: vec![("ParameterGroupName", "never-created-group".to_string())],
            resource: Some(arn("parametergroup", "never-created-group")),
        },
        Call {
            case: "a tag write, which names its resource by ARN outright",
            action: "CreateTags",
            params: vec![
                ("ResourceName", arn("cluster", cluster)),
                ("Tags.Tag.1.Key", "team".to_string()),
                ("Tags.Tag.1.Value", "warehouse".to_string()),
            ],
            resource: Some(arn("cluster", cluster)),
        },
    ]
}

/// Make one of those calls as the caller `access_key_id` names.
async fn call_as(emulator: &Emulator, access_key_id: &str, call: &Call) -> Answer {
    let params: Vec<(&str, &str)> = call
        .params
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    emulator
        .call_as(access_key_id, call.action, &params)
        .await
}

/// RULE: a request whose signing identity holds no identity-based policy allowing
/// the action is refused 403 `AccessDenied` with IAM's sentence — naming the
/// caller, the action and the resource the request was made on — before the handler
/// resolves that resource, while the account's own credential is served.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_no_policy_allows_is_refused_before_the_resource_is_resolved() {
    let emulator = Emulator::with_identity_services();
    let (user_arn, user_key) =
        user_with_no_policy(&emulator, "a zero-policy IAM user", "rs-unprivileged").await;

    for call in calls() {
        let case = call.case;
        let action = format!("redshift:{}", call.action);

        // The control: the account's own published credential is served, so every
        // refusal below is about the CALLER and not about the request.
        let privileged = call_as(&emulator, DEFAULT_ACCESS_KEY_ID, &call).await;
        assert_ne!(
            privileged.error_code().as_deref(),
            Some(ACCESS_DENIED),
            "case {case:?}: the account's own credential must not be refused, got body {}",
            privileged.body
        );

        // The identical call signed by an identity holding no policy at all.
        let refused = call_as(&emulator, &user_key, &call).await;
        let expected = match &call.resource {
            Some(resource) => denied_over(&user_arn, &action, resource),
            None => denied_over_everything(&user_arn, &action),
        };
        assert_denied(case, &refused, &expected);
        // The refusal precedes resolution, so it discloses nothing about the
        // resource the request named.
        assert_eq!(
            refused.text("Cluster"),
            None,
            "case {case:?}: a refused call must report nothing of the resource, got body {}",
            refused.body
        );
    }
}

/// RULE: the outcome follows the documents in force at the instant of the call — a
/// grant written for the action admits the identical request, one about another
/// action does not, an explicit `Deny` refuses it again, and deleting the grant
/// restores the refusal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_outcome_follows_the_policies_in_force() {
    let emulator = Emulator::with_identity_services();
    let user_name = "rs-granted";
    let (user_arn, user_key) = user_with_no_policy(&emulator, "a granted IAM user", user_name).await;
    let cluster = "never-created-cluster";
    let failover = "redshift:FailoverPrimaryCompute";
    let cluster_arn = arn("cluster", cluster);
    let not_found = state::cluster_not_found_message(
        state::ClusterNotFoundWording::NotFoundThenIdentifier,
        cluster,
    );

    // (case, the document in force, whether the call must reach the service layer)
    let rows: Vec<(&str, String, bool)> = vec![
        (
            "a grant about another action of this service",
            allow("redshift:DescribeClusters", "*"),
            false,
        ),
        (
            "a grant about another service's action",
            allow("s3:GetObject", "*"),
            false,
        ),
        (
            "a grant of exactly this action on every resource",
            allow(failover, "*"),
            true,
        ),
        (
            "a grant of every action of this service",
            allow("redshift:*", "*"),
            true,
        ),
        (
            "a grant scoped to the cluster the request names",
            allow(failover, &cluster_arn),
            true,
        ),
        (
            "an explicit deny beside the allow",
            allow_then_deny(failover),
            false,
        ),
    ];

    for (case, document, reaches_the_service) in rows {
        put_user_policy(&emulator, case, user_name, &document).await;
        let answered = emulator
            .call_as(
                &user_key,
                "FailoverPrimaryCompute",
                &[("ClusterIdentifier", cluster)],
            )
            .await;
        if reaches_the_service {
            // Past authorization the call is answered exactly as the fully
            // privileged caller's is: the cluster does not exist.
            assert_eq!(
                (
                    answered.status,
                    answered.error_code().as_deref(),
                    answered.text("Message").as_deref()
                ),
                (404, Some("ClusterNotFound"), Some(not_found.as_str())),
                "case {case:?}: expected the service layer's 404 ClusterNotFound with \
                 {not_found:?}, got {} / {:?} with body {}",
                answered.status,
                answered.error_code(),
                answered.body
            );
        } else {
            assert_eq!(
                (answered.status, answered.error_code().as_deref()),
                (ACCESS_DENIED_STATUS, Some(ACCESS_DENIED)),
                "case {case:?}: expected {ACCESS_DENIED_STATUS} {ACCESS_DENIED}, got {} / {:?} \
                 with body {}",
                answered.status,
                answered.error_code(),
                answered.body
            );
        }
        delete_user_policy(&emulator, case, user_name).await;
    }

    // The grant is gone again, so the identical call falls back to IAM's default
    // deny — the decision is read per request rather than cached.
    let after = emulator
        .call_as(
            &user_key,
            "FailoverPrimaryCompute",
            &[("ClusterIdentifier", cluster)],
        )
        .await;
    assert_denied(
        "the grant deleted again",
        &after,
        &denied_over(&user_arn, failover, &cluster_arn),
    );
}

/// RULE: the permissions in force on a session assumed on a role are the ROLE's, so
/// a session of a role carrying no grant for the action is refused under the
/// session's own ARN and one of a granted role reaches the service layer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_role_session_is_judged_on_the_roles_policies() {
    let emulator = Emulator::with_identity_services();
    let cluster = "never-created-cluster";
    let failover = "redshift:FailoverPrimaryCompute";
    let cluster_arn = arn("cluster", cluster);
    let not_found = state::cluster_not_found_message(
        state::ClusterNotFoundWording::NotFoundThenIdentifier,
        cluster,
    );

    let ungranted = "a session of a role carrying no grant";
    let (ungranted_arn, ungranted_key) =
        role_session(&emulator, ungranted, "RsUngrantedRole", None).await;
    let refused = emulator
        .call_as(
            &ungranted_key,
            "FailoverPrimaryCompute",
            &[("ClusterIdentifier", cluster)],
        )
        .await;
    assert_denied(
        ungranted,
        &refused,
        &denied_over(&ungranted_arn, failover, &cluster_arn),
    );

    let granted = "a session of a role granted the action";
    let (_granted_arn, granted_key) = role_session(
        &emulator,
        granted,
        "RsGrantedRole",
        Some(&allow(failover, "*")),
    )
    .await;
    let answered = emulator
        .call_as(
            &granted_key,
            "FailoverPrimaryCompute",
            &[("ClusterIdentifier", cluster)],
        )
        .await;
    assert_eq!(
        (
            answered.status,
            answered.error_code().as_deref(),
            answered.text("Message").as_deref()
        ),
        (404, Some("ClusterNotFound"), Some(not_found.as_str())),
        "case {granted:?}: expected the service layer's 404 ClusterNotFound with {not_found:?}, \
         got {} / {:?} with body {}",
        answered.status,
        answered.error_code(),
        answered.body
    );
}
