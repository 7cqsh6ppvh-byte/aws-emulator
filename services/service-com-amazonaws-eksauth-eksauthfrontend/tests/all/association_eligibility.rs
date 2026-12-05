// SPDX-License-Identifier: CC0-1.0

//! THE ELIGIBILITY RULE a pod identity association entry is admitted on, driven through
//! BOTH registration seams the state module offers:
//!
//! * `associate_pod_identity`, the seam a caller with no control plane behind it drives,
//!   which refuses an ineligible entry with the reason it is refused for;
//! * `program_pod_identity_associations`, the seam a control plane publishing its whole
//!   set drives, which skips an ineligible entry and holds the rest.
//!
//! One rule decides both: an entry is admitted when its `roleArn` is the ARN of an IAM
//! role, its namespace is a Kubernetes DNS label and its service account name is a
//! Kubernetes DNS subdomain. The rows below span what that rule generalises over — which
//! member is outside it, the character that puts it outside, and each published length
//! bound with one value past it — and every row is put through both seams, so a seam that
//! came to admit what its twin refuses is caught here rather than in whatever
//! `AssumeRoleForPodIdentity` then reports.
//!
//! The second test closes the loop over the operation itself: the exchange for a pair is
//! answered identically whichever seam the entry was registered through — the vended
//! session for an admitted entry, and the modelled not-found for an entry neither seam
//! records.

use service_com_amazonaws_eksauth_eksauthfrontend::state::{
    service_state, AssociationRefusal, ComAmazonawsEksauthEksauthfrontendState,
    ProgrammedAssociation, ServiceAccountTokenRequest, DEFAULT_REGION,
};

use crate::assume_role_for_pod_identity::Harness;

/// The cluster the entries of [`rows`] are registered into through
/// `associate_pod_identity` — its own, so the shared harness's seeded clusters are left
/// exactly as they were.
const REGISTERED_CLUSTER: &str = "eligibility-registered-cluster";
/// The cluster the same entries are programmed into through
/// `program_pod_identity_associations`.
const PROGRAMMED_CLUSTER: &str = "eligibility-programmed-cluster";

/// What the operation answers for a (namespace, service account) pair the addressed
/// cluster holds no association for — the state an entry neither seam recorded leaves.
const NO_ASSOCIATION_MESSAGE: &str =
    "The token included in the request has no service account role association for it.";

/// One candidate association entry and the reason the eligibility rule refuses it, or
/// `None` for an entry both seams admit.
#[derive(Debug, Clone)]
struct Row {
    case: &'static str,
    namespace: String,
    service_account: String,
    role_arn: String,
    refusal: Option<AssociationRefusal>,
}

impl Row {
    /// Whether this entry's Kubernetes identity is one a cluster's API server would issue
    /// a token for, which is what decides whether the row can be driven through the
    /// operation: a namespace or service account name Kubernetes would not accept names no
    /// pod that could present a token, so only the rows whose eligibility turns on the
    /// `roleArn` reach the exchange alongside the admitted ones.
    fn is_token_issuable(&self) -> bool {
        matches!(self.refusal, None | Some(AssociationRefusal::RoleArn))
    }
}

fn row(
    case: &'static str,
    namespace: &str,
    service_account: &str,
    role_arn: &str,
    refusal: Option<AssociationRefusal>,
) -> Row {
    Row {
        case,
        namespace: namespace.to_string(),
        service_account: service_account.to_string(),
        role_arn: role_arn.to_string(),
        refusal,
    }
}

/// The ARN of an IAM role of the emulator's own account, which is the form the rule
/// admits.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{}:role/{name}", engine::emulator_account_id())
}

/// The candidate entries, each naming a (namespace, service account) pair of its own so a
/// cluster can hold every admitted one at once.
///
/// The bounds come from the rule the crate states for each member: a namespace is an RFC
/// 1123 DNS label (1 to 63 characters), a service account name an RFC 1123 DNS subdomain
/// (up to 253 characters of labels joined by `.`), and a `roleArn` is
/// `arn:<partition>:iam::<twelve digit account>:role/<path and name>`.
fn rows() -> Vec<Row> {
    let account = engine::emulator_account_id();
    let longest_label = "n".repeat(63);
    let over_long_label = "n".repeat(64);
    // Four labels joined by `.`: 63 + 63 + 63 characters and a last label sized so the
    // whole name lands on the bound, and one character past it.
    let label = "s".repeat(63);
    let longest_subdomain = format!("{label}.{label}.{label}.{}", "s".repeat(61));
    let over_long_subdomain = format!("{label}.{label}.{label}.{}", "s".repeat(62));

    vec![
        // Admitted: the forms EKS accepts.
        row(
            "a plain role",
            "default",
            "eligible-sa",
            &role_arn("eligibility-plain-role"),
            None,
        ),
        row(
            "a role under a path",
            "team-a",
            "eligible-worker",
            &role_arn("path/to/eligibility-role"),
            None,
        ),
        row(
            "a dotted service account",
            "kube-system",
            "checkout.worker",
            &role_arn("eligibility-dotted-role"),
            None,
        ),
        row(
            "a namespace at the 63-character label bound",
            &longest_label,
            "eligible-label-bound-sa",
            &role_arn("eligibility-label-bound-role"),
            None,
        ),
        row(
            "a service account at the 253-character subdomain bound",
            "default",
            &longest_subdomain,
            &role_arn("eligibility-subdomain-bound-role"),
            None,
        ),
        row(
            "a role of another partition",
            "default",
            "eligible-gov-sa",
            &format!("arn:aws-us-gov:iam::{account}:role/eligibility-gov-role"),
            None,
        ),
        // Refused on the role: the value names no IAM role.
        row(
            "a value that is no ARN at all",
            "default",
            "role-arn-plain-sa",
            "not-an-arn",
            Some(AssociationRefusal::RoleArn),
        ),
        row(
            "an IAM user ARN",
            "default",
            "role-arn-user-sa",
            &format!("arn:aws:iam::{account}:user/someone"),
            Some(AssociationRefusal::RoleArn),
        ),
        row(
            "a role ARN carrying a region",
            "default",
            "role-arn-regioned-sa",
            &format!("arn:aws:iam:us-east-1:{account}:role/eligibility-regioned-role"),
            Some(AssociationRefusal::RoleArn),
        ),
        row(
            "a role ARN whose account is not twelve digits",
            "default",
            "role-arn-short-account-sa",
            "arn:aws:iam::12345:role/eligibility-short-account-role",
            Some(AssociationRefusal::RoleArn),
        ),
        row(
            "a role ARN with an empty partition",
            "default",
            "role-arn-no-partition-sa",
            &format!("arn::iam::{account}:role/eligibility-partitionless-role"),
            Some(AssociationRefusal::RoleArn),
        ),
        row(
            "a role ARN naming a path and no role name",
            "default",
            "role-arn-trailing-path-sa",
            &role_arn("eligibility/"),
            Some(AssociationRefusal::RoleArn),
        ),
        row(
            "a role ARN with no role name at all",
            "default",
            "role-arn-nameless-sa",
            &role_arn(""),
            Some(AssociationRefusal::RoleArn),
        ),
        row(
            "an ARN of another service",
            "default",
            "role-arn-other-service-sa",
            &format!("arn:aws:eks:{DEFAULT_REGION}:{account}:cluster/demo-cluster"),
            Some(AssociationRefusal::RoleArn),
        ),
        // Refused on the namespace: no Kubernetes namespace could carry the name.
        row(
            "an empty namespace",
            "",
            "namespace-empty-sa",
            &role_arn("eligibility-namespace-empty-role"),
            Some(AssociationRefusal::Namespace),
        ),
        row(
            "an uppercase namespace",
            "Default",
            "namespace-uppercase-sa",
            &role_arn("eligibility-namespace-uppercase-role"),
            Some(AssociationRefusal::Namespace),
        ),
        row(
            "a namespace ending in a dash",
            "default-",
            "namespace-dash-sa",
            &role_arn("eligibility-namespace-dash-role"),
            Some(AssociationRefusal::Namespace),
        ),
        row(
            "a dotted namespace",
            "team.a",
            "namespace-dotted-sa",
            &role_arn("eligibility-namespace-dotted-role"),
            Some(AssociationRefusal::Namespace),
        ),
        row(
            "a namespace one past the 63-character label bound",
            &over_long_label,
            "namespace-over-long-sa",
            &role_arn("eligibility-namespace-long-role"),
            Some(AssociationRefusal::Namespace),
        ),
        // Refused on the service account: no Kubernetes service account could carry it.
        row(
            "a service account with an underscore",
            "default",
            "service_account",
            &role_arn("eligibility-sa-underscore-role"),
            Some(AssociationRefusal::ServiceAccount),
        ),
        row(
            "a service account with an empty label",
            "default",
            "checkout..worker",
            &role_arn("eligibility-sa-empty-label-role"),
            Some(AssociationRefusal::ServiceAccount),
        ),
        row(
            "an empty service account",
            "default",
            "",
            &role_arn("eligibility-sa-empty-role"),
            Some(AssociationRefusal::ServiceAccount),
        ),
        row(
            "a service account one past the 253-character subdomain bound",
            "default",
            &over_long_subdomain,
            &role_arn("eligibility-sa-long-role"),
            Some(AssociationRefusal::ServiceAccount),
        ),
    ]
}

/// The association a cluster holds for `row`'s pair, as its id and the role it binds.
fn held(
    state: &engine::ServiceState<ComAmazonawsEksauthEksauthfrontendState>,
    cluster: &str,
    row: &Row,
) -> Option<(String, String)> {
    let guard = state.lock();
    guard
        .cluster(cluster)?
        .association_for(&row.namespace, &row.service_account)
        .map(|association| {
            (
                association.association_id.clone(),
                association.role_arn.clone(),
            )
        })
}

/// The role ARNs the service holds an id for, sorted — shared state a refused entry must
/// leave exactly as it was.
fn recorded_roles(
    state: &engine::ServiceState<ComAmazonawsEksauthEksauthfrontendState>,
) -> Vec<String> {
    let mut arns: Vec<String> = state.lock().role_ids.keys().cloned().collect();
    arns.sort();
    arns
}

/// `row` as the control plane would publish it.
fn published(cluster: &str, index: usize, row: &Row) -> ProgrammedAssociation {
    let association_id = format!("a-{index:017}");
    ProgrammedAssociation {
        association_arn: format!(
            "arn:aws:eks:{DEFAULT_REGION}:{}:podidentityassociation/{cluster}/{association_id}",
            engine::emulator_account_id()
        ),
        association_id,
        namespace: row.namespace.clone(),
        service_account: row.service_account.clone(),
        role_arn: row.role_arn.clone(),
        policy: None,
        target_role_arn: None,
        external_id: None,
        disable_session_tags: None,
        workload_identity_provider_arn: None,
    }
}

/// Both registration seams admit exactly the same entries, and record nothing at all —
/// not even the id of the role an entry names — for one they refuse.
#[tokio::test]
async fn both_registration_seams_admit_the_same_entries() {
    for (index, row) in rows().iter().enumerate() {
        // One harness per seam, so what each seam recorded for this row is read against
        // the shared role-id map as the OTHER seam left it alone.
        let registering = Harness::seeded();
        let programming = Harness::seeded();
        let one = service_state(&*registering.engine).expect("the engine carries this state");
        let two = service_state(&*programming.engine).expect("the engine carries this state");

        let roles_before_one = recorded_roles(&one);
        let roles_before_two = recorded_roles(&two);

        one.lock()
            .register_cluster(REGISTERED_CLUSTER, DEFAULT_REGION)
            .expect("the cluster name is one EKS accepts");
        let refusal = one
            .lock()
            .associate_pod_identity(
                REGISTERED_CLUSTER,
                &row.namespace,
                &row.service_account,
                &row.role_arn,
            )
            .map(|association| association.association_id.clone())
            .err();
        assert_eq!(
            refusal, row.refusal,
            "case {:?}: expected the registration seam to answer {:?}, got {refusal:?}",
            row.case, row.refusal
        );

        let entries = [published(PROGRAMMED_CLUSTER, index, row)];
        let programmed = two
            .lock()
            .program_pod_identity_associations(PROGRAMMED_CLUSTER, DEFAULT_REGION, &entries);
        let expected_programmed = usize::from(row.refusal.is_none());
        assert_eq!(
            programmed, expected_programmed,
            "case {:?}: expected {expected_programmed} entries programmed, got {programmed}",
            row.case
        );

        // The two seams hold the same verdict on the entry, and it is the rule's.
        let held_one = held(&one, REGISTERED_CLUSTER, row);
        let held_two = held(&two, PROGRAMMED_CLUSTER, row);
        assert_eq!(
            held_one.is_some(),
            held_two.is_some(),
            "case {:?}: the seams disagree — registered {held_one:?}, programmed {held_two:?}",
            row.case
        );
        assert_eq!(
            held_one.is_some(),
            row.refusal.is_none(),
            "case {:?}: expected held={}, got {held_one:?}",
            row.case,
            row.refusal.is_none()
        );
        for (seam, record) in [("registered", &held_one), ("programmed", &held_two)] {
            if let Some((association_id, role)) = record {
                assert_eq!(
                    role, &row.role_arn,
                    "case {:?}: the {seam} seam must bind {:?}, got {role:?} under \
                     {association_id:?}",
                    row.case, row.role_arn
                );
            }
        }

        // A refused entry records nothing the service shares; an admitted one records the
        // id of the role it binds.
        for (seam, state, before) in [
            ("registered", &one, &roles_before_one),
            ("programmed", &two, &roles_before_two),
        ] {
            let after = recorded_roles(state);
            let added: Vec<&String> = after.iter().filter(|arn| !before.contains(arn)).collect();
            let expected: Vec<&String> = if row.refusal.is_none() {
                vec![&row.role_arn]
            } else {
                Vec::new()
            };
            assert_eq!(
                added, expected,
                "case {:?}: expected the {seam} seam to record {expected:?} role ids, got \
                 {added:?}",
                row.case
            );
        }
    }
}

/// The operation answers the same whichever seam the entry was registered through: an
/// admitted entry's pair exchanges its token for a session of that entry's role, and a
/// pair whose entry the rule refuses is the modelled not-found, because neither seam
/// recorded it.
#[tokio::test]
async fn the_exchange_answers_the_same_whichever_seam_registered_the_entry() {
    let harness = Harness::seeded();
    let state = service_state(&*harness.engine).expect("the engine carries this state");
    let rows = rows();

    // Seam one: every entry offered to the cluster it registers into, one call each.
    state
        .lock()
        .register_cluster(REGISTERED_CLUSTER, DEFAULT_REGION)
        .expect("the cluster name is one EKS accepts");
    for row in &rows {
        let _ = state.lock().associate_pod_identity(
            REGISTERED_CLUSTER,
            &row.namespace,
            &row.service_account,
            &row.role_arn,
        );
    }

    // Seam two: the WHOLE set published at once, which is how a control plane states what
    // a cluster holds.
    let entries: Vec<ProgrammedAssociation> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| published(PROGRAMMED_CLUSTER, index, row))
        .collect();
    let programmed = state
        .lock()
        .program_pod_identity_associations(PROGRAMMED_CLUSTER, DEFAULT_REGION, &entries);
    let admitted = rows.iter().filter(|row| row.refusal.is_none()).count();
    assert_eq!(
        programmed, admitted,
        "expected the {admitted} admitted entries programmed, got {programmed}"
    );

    for row in rows.iter().filter(|row| row.is_token_issuable()) {
        for cluster in [REGISTERED_CLUSTER, PROGRAMMED_CLUSTER] {
            let token = harness.token_request(
                cluster,
                ServiceAccountTokenRequest::for_pod(
                    &row.namespace,
                    &row.service_account,
                    "eligibility-pod",
                ),
            );
            let (status, body) = harness.assume(cluster, &token).await;
            let record = held(&state, cluster, row);
            match &record {
                Some((association_id, role)) => {
                    assert_eq!(
                        status, 200,
                        "case {:?} on {cluster}: expected HTTP 200 for the association it \
                         holds, got {status} {body}",
                        row.case
                    );
                    assert_eq!(
                        body["podIdentityAssociation"]["associationId"].as_str(),
                        Some(association_id.as_str()),
                        "case {:?} on {cluster}: expected the held association, got {}",
                        row.case,
                        body["podIdentityAssociation"]
                    );
                    let role_id = state.lock().role_ids.get(role).cloned();
                    let reported = body["assumedRoleUser"]["assumeRoleId"]
                        .as_str()
                        .unwrap_or_default()
                        .split_once(':')
                        .map(|(id, _)| id.to_string());
                    assert_eq!(
                        reported, role_id,
                        "case {:?} on {cluster}: expected the id of {role:?}, got {reported:?}",
                        row.case
                    );
                }
                None => {
                    assert_eq!(
                        status, 404,
                        "case {:?} on {cluster}: expected the modelled not-found for a pair \
                         no entry was recorded for, got {status} {body}",
                        row.case
                    );
                    assert_eq!(
                        body["message"].as_str(),
                        Some(NO_ASSOCIATION_MESSAGE),
                        "case {:?} on {cluster}: expected the no-association refusal, got \
                         {status} {body}",
                        row.case
                    );
                }
            }
            // The verdict the rule reached is the same on both clusters, so neither seam
            // can serve a pair the other refuses.
            let other = if cluster == REGISTERED_CLUSTER {
                PROGRAMMED_CLUSTER
            } else {
                REGISTERED_CLUSTER
            };
            assert_eq!(
                record.is_some(),
                held(&state, other, row).is_some(),
                "case {:?}: {cluster} and {other} disagree on whether the pair is held",
                row.case
            );
        }
    }
}
