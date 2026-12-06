// SPDX-License-Identifier: CC0-1.0

//! WHO THE EXCHANGE SAYS THE POD IS: `assumedRoleUser` is the ASSUMED-ROLE USER of the
//! session the exchange just minted (`AssumeRoleForPodIdentityResponse$assumedRoleUser`),
//! so both of its members name that session.
//!
//! RULE: for a session of a role, the assumed-role user's `arn` is
//! `arn:<partition>:sts::<account>:assumed-role/<role name>/<session name>` — the partition
//! and account of the role the credentials authenticate to, that role's own name (IAM
//! addresses a role by its name, so a path it sits under is no part of it) and the name of
//! the session that was minted — while `assumeRoleId` is that role's unique id, a colon and
//! the same session name. That is the identity every service resolves those credentials to,
//! so what the exchange reports and what a later refusal blames are one value, and the role
//! half is stable across calls while the session half is per call.
//!
//! The rows span what the rule generalises over: where the role's ARN comes from (a role IAM
//! holds a record of, and one it holds none of), the FORM of that ARN (a role at the root of
//! the account, a role under a path, a role of another partition) and which role is at the
//! end of the chain (the association's own, and the target role an association that chains
//! into one hands the pod).

use std::sync::Arc;

use service_com_amazonaws_eksauth_eksauthfrontend::state::{
    service_state, ProgrammedAssociation, ServiceAccountTokenRequest, DEFAULT_REGION,
};

use crate::assume_role_for_pod_identity::Harness;
use crate::assumed_role_user_id::{
    create_role, harness_with_iam, open_trust_policy, role_arn, session_name_of, xml_text,
};
use crate::identity_authorization::credential_scope;

/// The cluster these rows run in — its own, so the shared harness's seeded clusters are
/// left exactly as they were.
const CLUSTER: &str = "session-identity-cluster";

/// The Kubernetes namespace every row's service account lives in.
const NAMESPACE: &str = "default";

/// The role the chaining row's association binds: the role the chain assumes FROM, which
/// the pod is never handed and so never sees reported.
const CHAIN_SOURCE_ROLE: &str = "session-chain-source-role";

/// The role that chain ends at — the one the credentials really authenticate to.
const CHAIN_TARGET_ROLE: &str = "session-chain-target-role";

/// The ARN of the assumed-role user a session named `session_name` of the role `role_arn`
/// is: an `sts` identity of the role's own partition and account, naming the role by its
/// name and the session by its name.
///
/// Composed here from the association's record and the session name the answer reports, so
/// the expectation is built independently of the handler under test. `pub(crate)` because
/// the sibling suites that read this member compare against the same composition — every
/// module of `tests/all` is one test binary, so the rule is written once.
pub(crate) fn assumed_role_user_arn_of(role_arn: &str, session_name: &str) -> String {
    let fields: Vec<&str> = role_arn.splitn(6, ':').collect();
    assert_eq!(
        fields.len(),
        6,
        "an IAM role ARN has six colon-separated fields, got {role_arn:?}"
    );
    let (partition, account, resource) = (fields[1], fields[4], fields[5]);
    let name = resource
        .strip_prefix("role/")
        .and_then(|path_and_name| path_and_name.rsplit('/').next())
        .unwrap_or_else(|| panic!("an IAM role ARN names a role, got {role_arn:?}"));
    format!("arn:{partition}:sts::{account}:assumed-role/{name}/{session_name}")
}

/// One row: the association the control plane published, and the role at the end of its
/// chain — the role the session the answer reports must be a session OF.
#[derive(Debug, Clone)]
struct Row {
    case: &'static str,
    service_account: &'static str,
    /// The `roleArn` of the association, as the control plane published it.
    association_role_arn: String,
    /// The `targetRoleArn` of the association, where it chains into one.
    target_role_arn: Option<String>,
    /// The ARN of the role at the end of the chain, which the reported session is one of.
    vended_role_arn: String,
    /// The id IAM minted for that role, where IAM holds a record of it — the first half of
    /// `assumeRoleId`, which is how a row proves the ARN and the id name the SAME role.
    expected_role_id: Option<String>,
}

/// The pod every row's token is projected into, which the session name carries.
fn pod_name(service_account: &str) -> String {
    format!("{service_account}-pod")
}

/// Program `associations` onto [`CLUSTER`], registering it, and insist every one was
/// recorded.
fn program(harness: &Harness, associations: &[ProgrammedAssociation]) {
    let state = service_state(&*harness.engine).expect("the in-memory engine carries this state");
    let count = state
        .lock()
        .program_pod_identity_associations(CLUSTER, DEFAULT_REGION, associations);
    assert_eq!(
        count,
        associations.len(),
        "setup: every association must be programmed, got {count}"
    );
}

/// One association as the EKS control plane published it.
fn published(index: usize, row: &Row) -> ProgrammedAssociation {
    let account = engine::emulator_account_id();
    let association_id = format!("a-session{index:04}");
    ProgrammedAssociation {
        association_arn: format!(
            "arn:aws:eks:{DEFAULT_REGION}:{account}:podidentityassociation/{CLUSTER}\
             /{association_id}"
        ),
        association_id,
        namespace: NAMESPACE.to_string(),
        service_account: row.service_account.to_string(),
        role_arn: row.association_role_arn.clone(),
        policy: None,
        target_role_arn: row.target_role_arn.clone(),
        external_id: None,
        disable_session_tags: None,
        workload_identity_provider_arn: None,
    }
}

/// Exchange a token [`CLUSTER`] issues for `service_account`, projected into that service
/// account's own pod, and answer the parsed body of a served exchange.
async fn exchange(harness: &Harness, case: &str, service_account: &str) -> serde_json::Value {
    let token = harness.token_request(
        CLUSTER,
        ServiceAccountTokenRequest::for_pod(NAMESPACE, service_account, &pod_name(service_account)),
    );
    let (status, body) = harness.assume(CLUSTER, &token).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the exchange to be served, got {status} {body}"
    );
    body
}

/// The rows every test in this suite drives, and the ids IAM minted for the roles they name.
async fn rows(harness: &Harness) -> Vec<Row> {
    let account = engine::emulator_account_id();
    let root = format!("arn:aws:iam::{account}:root");

    // The role a chain assumes FROM has to exist before a trust policy may name it, and the
    // role it ends AT admits exactly that role.
    let _chain_source_id = create_role(harness, CHAIN_SOURCE_ROLE, &open_trust_policy(&root)).await;
    let chain_target_id = create_role(
        harness,
        CHAIN_TARGET_ROLE,
        &open_trust_policy(&role_arn(CHAIN_SOURCE_ROLE)),
    )
    .await;
    let held_role_id = create_role(harness, "session-held-role", &open_trust_policy(&root)).await;

    vec![
        Row {
            case: "a role at the root of the account, IAM holds no record of",
            service_account: "session-root-sa",
            association_role_arn: format!("arn:aws:iam::{account}:role/session-root-role"),
            target_role_arn: None,
            vended_role_arn: format!("arn:aws:iam::{account}:role/session-root-role"),
            expected_role_id: None,
        },
        Row {
            case: "a role under a path: IAM addresses it by its name",
            service_account: "session-path-sa",
            association_role_arn: format!(
                "arn:aws:iam::{account}:role/team/platform/session-path-role"
            ),
            target_role_arn: None,
            vended_role_arn: format!("arn:aws:iam::{account}:role/team/platform/session-path-role"),
            expected_role_id: None,
        },
        Row {
            case: "a role of another partition",
            service_account: "session-gov-sa",
            association_role_arn: format!("arn:aws-us-gov:iam::{account}:role/session-gov-role"),
            target_role_arn: None,
            vended_role_arn: format!("arn:aws-us-gov:iam::{account}:role/session-gov-role"),
            expected_role_id: None,
        },
        Row {
            case: "a role IAM holds a record of",
            service_account: "session-held-sa",
            association_role_arn: role_arn("session-held-role"),
            target_role_arn: None,
            vended_role_arn: role_arn("session-held-role"),
            expected_role_id: Some(held_role_id),
        },
        Row {
            case: "an association that chains into a target role: the END of the chain",
            service_account: "session-chain-sa",
            association_role_arn: role_arn(CHAIN_SOURCE_ROLE),
            target_role_arn: Some(role_arn(CHAIN_TARGET_ROLE)),
            vended_role_arn: role_arn(CHAIN_TARGET_ROLE),
            expected_role_id: Some(chain_target_id),
        },
    ]
}

/// THE RULE: `assumedRoleUser.arn` is the `sts` assumed-role identity of the session the
/// exchange minted — the role at the end of the chain, named in that role's own partition
/// and account, followed by the session name the exchange generated — and never the IAM role
/// ARN the association carries.
#[tokio::test]
async fn the_reported_identity_is_the_sts_session_of_the_vended_role() {
    let harness = harness_with_iam();
    let rows = rows(&harness).await;
    let associations: Vec<ProgrammedAssociation> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| published(index, row))
        .collect();
    program(&harness, &associations);

    for row in &rows {
        let body = exchange(&harness, row.case, row.service_account).await;
        let reported = body["assumedRoleUser"]["arn"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        // The temporary half, and the two things it is made of: the role's own id and the
        // session name — which is the session the ARN has to name too.
        let assume_role_id = body["assumedRoleUser"]["assumeRoleId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let session_name = session_name_of(&assume_role_id);
        let expected_prefix = format!("eks-{CLUSTER}-{}-", pod_name(row.service_account));
        assert!(
            session_name.starts_with(&expected_prefix),
            "case {:?}: expected the session name {expected_prefix}<uuid>, got \
             {session_name:?}",
            row.case
        );
        if let Some(expected_role_id) = &row.expected_role_id {
            assert_eq!(
                assume_role_id,
                format!("{expected_role_id}:{session_name}"),
                "case {:?}: the id must name the same role the ARN does, got \
                 {assume_role_id:?}",
                row.case
            );
        }

        let expected = assumed_role_user_arn_of(&row.vended_role_arn, session_name);
        assert_eq!(
            reported, expected,
            "case {:?}: expected the assumed-role ARN {expected:?} of the session that was \
             minted, got {reported:?}",
            row.case
        );
        // What it is NOT: the permanent IAM role ARN of any role in the chain, which names
        // no session at all.
        assert_ne!(
            reported, row.vended_role_arn,
            "case {:?}: the reported identity must name the session, not the role",
            row.case
        );
        assert_ne!(
            reported, row.association_role_arn,
            "case {:?}: the reported identity must name the session, not the role",
            row.case
        );
    }
}

/// THE TWO HALVES OVER TIME: the role half of the reported identity is the same on every
/// exchange for one service account, and the session half — the segment after the last `/`,
/// where a caller reads WHICH session it is running as — is fresh on each one.
#[tokio::test]
async fn successive_exchanges_report_the_same_role_and_a_fresh_session() {
    let harness = harness_with_iam();
    let rows = rows(&harness).await;
    let associations: Vec<ProgrammedAssociation> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| published(index, row))
        .collect();
    program(&harness, &associations);

    for row in &rows {
        let mut reported = Vec::new();
        for call in 0..3 {
            let case = format!("{} (call {call})", row.case);
            let body = exchange(&harness, &case, row.service_account).await;
            reported.push(
                body["assumedRoleUser"]["arn"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
            );
        }
        let halves: Vec<(&str, &str)> = reported
            .iter()
            .map(|arn| {
                arn.rsplit_once('/').unwrap_or_else(|| {
                    panic!(
                        "case {:?}: an assumed-role ARN carries a session name, got {arn:?}",
                        row.case
                    )
                })
            })
            .collect();
        for (left, right) in [(0, 1), (0, 2), (1, 2)] {
            assert_eq!(
                halves[left].0, halves[right].0,
                "case {:?}: the role half must be stable, got {:?} and {:?}",
                row.case, halves[left].0, halves[right].0
            );
            assert_ne!(
                halves[left].1, halves[right].1,
                "case {:?}: calls {left} and {right} must report different sessions, got {:?}",
                row.case, halves[left].1
            );
        }
        // The session half is a session name, never the role's own name: a caller splitting
        // the last `/` learns which session it is, not which role.
        for (role_half, session_half) in &halves {
            assert!(
                session_half.starts_with(&format!("eks-{CLUSTER}-")),
                "case {:?}: expected a pod identity session name after the role {role_half:?}, \
                 got {session_half:?}",
                row.case
            );
        }
    }
}

/// THE SAME IDENTITY THE CREDENTIALS RESOLVE TO: the pair the exchange reports is what the
/// token service answers for the credentials it vended, so a caller comparing the two — or
/// composing the principal of a later refusal from the reported ARN — finds one value.
#[tokio::test]
async fn the_reported_identity_is_what_the_credentials_resolve_to() {
    let mut harness = harness_with_iam();
    harness.router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&harness.engine),
        ),
    );
    let rows = rows(&harness).await;
    let associations: Vec<ProgrammedAssociation> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| published(index, row))
        .collect();
    program(&harness, &associations);

    for row in &rows {
        let body = exchange(&harness, row.case, row.service_account).await;
        let reported = body["assumedRoleUser"]["arn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let assume_role_id = body["assumedRoleUser"]["assumeRoleId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let access_key_id = body["credentials"]["accessKeyId"]
            .as_str()
            .unwrap_or_default()
            .to_string();

        let (arn, user_id) = caller_identity(&harness, row.case, &access_key_id).await;
        assert_eq!(
            (arn.as_str(), user_id.as_str()),
            (reported.as_str(), assume_role_id.as_str()),
            "case {:?}: the exchange must report the identity its own credentials resolve \
             to, got arn={arn:?} userId={user_id:?}",
            row.case
        );
    }
}

/// What the token service answers for a request signed with `access_key_id`:
/// `sts:GetCallerIdentity`'s `Arn` and `UserId`, which is the identity every service
/// resolves that credential to.
async fn caller_identity(harness: &Harness, case: &str, access_key_id: &str) -> (String, String) {
    let request = http::Request::builder()
        .method("POST")
        .uri("https://sts.amazonaws.com/")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", credential_scope(access_key_id, "sts"))
        .body(bytes::Bytes::from(
            "Action=GetCallerIdentity&Version=2011-06-15",
        ))
        .expect("a well-formed awsQuery request");
    let response = harness.router.dispatch(request).await;
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: the credentials the exchange vended must resolve, got {status} {text}"
    );
    let arn = xml_text(&text, "Arn")
        .unwrap_or_else(|| panic!("case {case:?}: GetCallerIdentity answers an Arn, got {text}"));
    let user_id = xml_text(&text, "UserId")
        .unwrap_or_else(|| panic!("case {case:?}: GetCallerIdentity answers a UserId, got {text}"));
    (arn, user_id)
}
