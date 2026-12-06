// SPDX-License-Identifier: CC0-1.0

//! WHICH calls move a cluster's policy version, and by how much.
//!
//! `GetClusterPolicyOutput$policyVersion` is "the version of the policy document. This
//! version number is incremented each time the policy is updated"
//! (`smithy_query(query="doc", shape="GetClusterPolicyOutput", member="policyVersion")`),
//! so the member advances with the policy writes that LANDED on one cluster. Two
//! consequences a client depends on, and neither is pinned by the sibling suites:
//!
//! * a call that changes nothing takes no version of its own — a refused conditional
//!   write, a refused conditional delete, a document the service will not apply, a
//!   `clientToken` retry the service replays, and a write that lands on ANOTHER
//!   cluster all leave this cluster's sequence where it was, so the next write that does
//!   land answers the attached version advanced by one and nothing in between is
//!   skipped;
//! * a removal does not rewind the sequence: the write after it answers the removed
//!   version advanced by one, so a version a cluster has issued names at most one
//!   document it ever held and a client comparing two versions can always tell which
//!   document is newer.
//!
//! `tests/all/policy_version_token_class.rs` pins the sequence over the writes that DO
//! land (and shares this suite's helpers); `tests/all/cluster_policy.rs` pins that a
//! version is never issued twice; `tests/all/policy_version_conflict_and_lockout.rs`
//! pins the WORDING of the refusals a claim earns, whose sentence this suite reuses.
//!
//! Every case drives the real request path through the `Dsql` harness in
//! `tests/all/harness.rs`, this crate's one test client.

use serde_json::json;

use crate::harness::{policy_document, Dsql};
use crate::policy_version_conflict_and_lockout::{benign_document, version_message};
use crate::policy_version_token_class::{assert_version, put, settled, version_number, VersionSequence};

/// A document that is no policy document at all, so the service will not apply it —
/// the form `tests/all/fixed_refusal_sentences.rs` pins the refusal of.
const UNREADABLE_DOCUMENT: &str = "not a policy";

/// The version `version` denotes, `ahead` writes later: how a client names a version
/// its cluster has not reached, which is the arithmetic a decimal version number is
/// what makes possible. A version that is no decimal number fails here, where it is
/// read, rather than quietly turning the claim into a number of its own.
fn version_ahead(version: &str, ahead: u64) -> String {
    (version_number("the claim", "the attached version", version) + ahead).to_string()
}

/// The call a row makes between the write that landed and the write that follows it.
/// None of them may leave a document attached to the cluster, and none of them may
/// take a version of that cluster's policy.
enum Attempt {
    /// A conditional `PutClusterPolicy` whose `expectedPolicyVersion` claim is drawn
    /// from the versions this cluster has issued so far.
    ConditionalPut(fn(&[String]) -> String),
    /// A conditional `DeleteClusterPolicy`, whose claim is drawn the same way and
    /// travels in the `expected-policy-version` query parameter.
    ConditionalDelete(fn(&[String]) -> String),
    /// A `PutClusterPolicy` carrying a value that is no policy document.
    UnreadableDocument,
    /// The very same `PutClusterPolicy` request again, `clientToken` included, which
    /// the service replays rather than applying a second time.
    TokenRetry,
    /// A `PutClusterPolicy` that lands — on ANOTHER cluster.
    AnotherClustersWrite,
}

/// The version the last write that landed answered — the one a row's claim is drawn
/// from.
fn attached_version(issued: &[String]) -> &str {
    issued
        .last()
        .map(String::as_str)
        .expect("every row lands at least one write before its attempt")
}

/// One row of the table: how many documents land on the cluster first, and the call
/// that must leave its counter alone.
struct Row {
    name: &'static str,
    /// Documents `PutClusterPolicy` attaches before the attempt, each with its own
    /// `clientToken`.
    landed: u64,
    attempt: Attempt,
}

/// The rows span what the rule generalises over: the KIND of call that does not land
/// (a conditional write, a conditional delete, an inapplicable document, a replayed
/// retry, another cluster's write), the form of the claim it carries (the version
/// after the attached one, a version already superseded, a version several writes
/// ahead), and how many writes have landed before it.
fn rows() -> Vec<Row> {
    vec![
        Row {
            name: "a conditional write claiming the version after the attached one",
            landed: 1,
            attempt: Attempt::ConditionalPut(|issued| {
                version_ahead(attached_version(issued), 1)
            }),
        },
        Row {
            name: "a conditional write claiming a version already superseded",
            landed: 2,
            attempt: Attempt::ConditionalPut(|issued| {
                issued
                    .first()
                    .cloned()
                    .expect("the superseded row lands two writes first")
            }),
        },
        Row {
            name: "a conditional delete claiming a version several writes ahead",
            landed: 1,
            attempt: Attempt::ConditionalDelete(|issued| {
                version_ahead(attached_version(issued), 7)
            }),
        },
        Row {
            name: "a document the service will not apply",
            landed: 3,
            attempt: Attempt::UnreadableDocument,
        },
        Row {
            name: "the clientToken retry of the write that landed",
            landed: 2,
            attempt: Attempt::TokenRetry,
        },
        Row {
            name: "a write that lands on another cluster",
            landed: 1,
            attempt: Attempt::AnotherClustersWrite,
        },
    ]
}

/// RULE: a cluster's `policyVersion` advances with the policy writes that LANDED on
/// that cluster, so a call that changes nothing takes no version of its own and the next
/// write that lands answers the attached version advanced by one.
#[tokio::test]
async fn a_call_that_changes_nothing_takes_no_version_of_the_policy() {
    let dsql = Dsql::new();
    let rows = rows();

    // One cluster per row, plus the one another cluster's write lands on. All are
    // created before the waiting starts, so the clock's CREATING -> ACTIVE
    // transition is waited for once rather than per row.
    let mut clusters = Vec::with_capacity(rows.len() + 1);
    for row in rows.iter().map(|row| row.name).chain(["the other cluster"]) {
        let created = dsql.create(json!({"deletionProtectionEnabled": false})).await;
        assert_eq!(
            created.status, 200,
            "case {row:?}: CreateCluster must answer 200, got {} {:?}",
            created.status, created.body
        );
        clusters.push(created.str("identifier"));
    }
    for identifier in &clusters {
        settled(&dsql, "the attempt table", identifier).await;
    }
    let other = clusters
        .last()
        .cloned()
        .expect("the table creates at least one cluster");
    // The cluster the one row that writes somewhere else writes to, followed on its
    // own: its sequence is its own, and the table sends it exactly one write.
    let mut other_sequence = VersionSequence::default();

    for (index, row) in rows.iter().enumerate() {
        let case = row.name;
        let identifier = &clusters[index];

        // The writes that land first: each takes the next position in this cluster's
        // own sequence, and each carries its own `clientToken` so the retry row can
        // repeat the last of them exactly.
        let mut sequence = VersionSequence::default();
        let mut issued: Vec<String> = Vec::new();
        let mut attached_document = String::new();
        let mut last_request = json!({});
        for round in 0..row.landed {
            let document = benign_document(round as usize);
            let request = json!({
                "policy": document.clone(),
                "clientToken": format!("landed-{index}-{round}"),
            });
            let answer = dsql.put_policy(identifier, request.clone()).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: the write #{round} that lands must answer 200, got {} {:?}",
                answer.status, answer.body
            );
            let version = answer.str("policyVersion");
            sequence.advanced(
                case,
                &format!("the write #{round} that lands"),
                &version,
            );
            issued.push(version);
            attached_document = document;
            last_request = request;
        }
        let attached = issued
            .last()
            .cloned()
            .expect("every row lands at least one write");

        // The call that must take no version.
        match &row.attempt {
            Attempt::ConditionalPut(claim) => {
                let claimed = claim(&issued);
                let answer = dsql
                    .put_policy(
                        identifier,
                        json!({
                            "policy": benign_document(9),
                            "expectedPolicyVersion": claimed.clone(),
                        }),
                    )
                    .await;
                assert_eq!(
                    (answer.status, answer.error.as_deref()),
                    (409, Some("ConflictException")),
                    "case {case:?}: claiming {claimed:?} must answer 409 ConflictException, \
                     got {} {:?}",
                    answer.status,
                    answer.body
                );
                assert_eq!(
                    answer.message(),
                    version_message(identifier, &claimed),
                    "case {case:?}: expected the request-derived sentence, got {:?}",
                    answer.message()
                );
            }
            Attempt::ConditionalDelete(claim) => {
                let claimed = claim(&issued);
                let answer = dsql
                    .delete_policy(identifier, &format!("?expected-policy-version={claimed}"))
                    .await;
                assert_eq!(
                    (answer.status, answer.error.as_deref()),
                    (404, Some("ResourceNotFoundException")),
                    "case {case:?}: claiming {claimed:?} must answer 404 \
                     ResourceNotFoundException, got {} {:?}",
                    answer.status,
                    answer.body
                );
                assert_eq!(
                    answer.message(),
                    version_message(identifier, &claimed),
                    "case {case:?}: expected the request-derived sentence, got {:?}",
                    answer.message()
                );
            }
            Attempt::UnreadableDocument => {
                let answer = dsql
                    .put_policy(identifier, json!({"policy": UNREADABLE_DOCUMENT}))
                    .await;
                assert_eq!(
                    (answer.status, answer.error.as_deref()),
                    (400, Some("ValidationException")),
                    "case {case:?}: a document that is no policy must answer 400 \
                     ValidationException, got {} {:?}",
                    answer.status,
                    answer.body
                );
            }
            Attempt::TokenRetry => {
                let answer = dsql.put_policy(identifier, last_request.clone()).await;
                assert_eq!(
                    (answer.status, answer.str("policyVersion")),
                    (200, attached.clone()),
                    "case {case:?}: the retry must replay version {attached:?}, got {} {:?}",
                    answer.status,
                    answer.body
                );
            }
            Attempt::AnotherClustersWrite => {
                let answer = dsql
                    .put_policy(&other, json!({"policy": benign_document(0)}))
                    .await;
                assert_eq!(
                    answer.status, 200,
                    "case {case:?}: the other cluster's write must answer 200, got {} {:?}",
                    answer.status, answer.body
                );
                other_sequence.advanced(
                    case,
                    "the other cluster's own first write",
                    &answer.str("policyVersion"),
                );
            }
        }

        // Nothing moved: the document and the version the caller read are still the
        // ones the last landed write stored.
        let read = dsql.get_policy(identifier).await;
        assert_eq!(
            (read.status, read.str("policyVersion")),
            (200, attached.clone()),
            "case {case:?}: the attached policy must still be {attached:?}, got {} {:?}",
            read.status,
            read.body
        );
        assert_eq!(
            policy_document(&read.str("policy")),
            policy_document(&attached_document),
            "case {case:?}: the attached document must be unchanged, got {:?}",
            read.str("policy")
        );

        // ... so the next write that DOES land takes the version right after the
        // attached one: the attempt skipped no number.
        let next = put(&dsql, case, identifier, &benign_document(5)).await;
        assert_version(
            case,
            "the write after the attempt",
            &next,
            version_number(case, "the attached version", &attached) + 1,
        );
        let read = dsql.get_policy(identifier).await;
        assert_eq!(
            (read.status, read.str("policyVersion")),
            (200, next.clone()),
            "case {case:?}: the read must report {next:?} after it, got {} {:?}",
            read.status,
            read.body
        );
    }

    // The other cluster took exactly the writes the table sent it — one — so a write
    // of one cluster never moved another cluster's sequence either.
    let read = dsql.get_policy(&other).await;
    assert_version(
        "the other cluster",
        "its only write",
        &read.str("policyVersion"),
        other_sequence.issued("the other cluster"),
    );
}

/// RULE, the removal half: a removal does not rewind the sequence — the write after it
/// answers the removed version advanced by one — so no version a cluster has issued
/// names a second document.
#[tokio::test]
async fn a_removal_does_not_rewind_the_version_sequence() {
    let dsql = Dsql::new();
    // One cluster per cycle count, so the rule is asserted over several numbers of
    // attach/remove cycles rather than one.
    let cycles = [1_u64, 2, 3];

    let mut clusters = Vec::with_capacity(cycles.len());
    for rounds in cycles {
        let created = dsql.create(json!({"deletionProtectionEnabled": false})).await;
        assert_eq!(
            created.status, 200,
            "case {rounds} cycles: CreateCluster must answer 200, got {} {:?}",
            created.status, created.body
        );
        clusters.push(created.str("identifier"));
    }
    for identifier in &clusters {
        settled(&dsql, "the removal table", identifier).await;
    }

    for (rounds, identifier) in cycles.iter().zip(&clusters) {
        let case = format!("{rounds} attach/remove cycles");
        let mut sequence = VersionSequence::default();
        let mut removed_versions: Vec<String> = Vec::new();

        for round in 0..*rounds {
            let document = benign_document(round as usize);
            let attached = put(&dsql, &case, identifier, &document).await;
            // Each cycle's attach continues the cluster's own sequence: the removals
            // before it took no version, and gave none back.
            sequence.advanced(&case, &format!("the attach of cycle #{round}"), &attached);

            let answer = dsql
                .delete_policy(identifier, &format!("?expected-policy-version={attached}"))
                .await;
            assert_eq!(
                (answer.status, answer.str("policyVersion")),
                (200, attached.clone()),
                "case {case:?}: the delete of cycle #{round} must report the version it \
                 removed, got {} {:?}",
                answer.status,
                answer.body
            );
            assert_eq!(
                dsql.get_policy(identifier).await.status,
                404,
                "case {case:?}: after the delete of cycle #{round} the cluster must hold no \
                 policy"
            );
            removed_versions.push(attached);
        }

        // The write after the last removal continues the sequence instead of
        // restarting it, and the version it answers is one no removed policy had.
        let document = benign_document(1);
        let reattached = put(&dsql, &case, identifier, &document).await;
        let last_removed = removed_versions
            .last()
            .cloned()
            .expect("every row runs at least one cycle");
        assert_version(
            &case,
            "the attach after the last removal",
            &reattached,
            version_number(&case, "the last removed version", &last_removed) + 1,
        );
        assert!(
            !removed_versions.contains(&reattached),
            "case {case:?}: {reattached:?} was already issued, removed {removed_versions:?}"
        );

        let read = dsql.get_policy(identifier).await;
        assert_eq!(
            (read.status, read.str("policyVersion")),
            (200, reattached.clone()),
            "case {case:?}: the read must report {reattached:?}, got {} {:?}",
            read.status,
            read.body
        );
        assert_eq!(
            policy_document(&read.str("policy")),
            policy_document(&document),
            "case {case:?}: the read must report the re-attached document, got {:?}",
            read.str("policy")
        );

        // A version the cluster has left names nothing afterwards: a write
        // conditioned on a removed version is refused, and the policy stays as it is.
        let stale = dsql
            .put_policy(
                identifier,
                json!({
                    "policy": benign_document(0),
                    "expectedPolicyVersion": last_removed.clone(),
                }),
            )
            .await;
        assert_eq!(
            (stale.status, stale.error.as_deref()),
            (409, Some("ConflictException")),
            "case {case:?}: a write conditioned on removed version {last_removed:?} must \
             answer 409 ConflictException, got {} {:?}",
            stale.status,
            stale.body
        );
        assert_eq!(
            dsql.get_policy(identifier).await.str("policyVersion"),
            reattached,
            "case {case:?}: the refused write must leave {reattached:?} attached"
        );
    }
}
