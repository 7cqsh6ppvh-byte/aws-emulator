// SPDX-License-Identifier: CC0-1.0

//! WHERE a cluster's policy version sequence starts, and therefore what a policy write
//! answers.
//!
//! `PutClusterPolicyOutput$policyVersion` is "the version of the policy after it has
//! been updated or created" and `GetClusterPolicyOutput$policyVersion` "the version of
//! the policy document. This version number is incremented each time the policy is
//! updated" (`smithy_query(query="doc", shape="GetClusterPolicyOutput",
//! member="policyVersion")`), and `PutClusterPolicyInput$expectedPolicyVersion` names
//! one back to make a conditional write. So a version is a decimal POSITION in one
//! cluster's own change sequence:
//!
//! * the sequence belongs to the cluster and starts where the cluster itself does, so
//!   the first version a cluster issues is a point in that cluster's history and not the
//!   number of policy writes the cluster has taken;
//! * every write that lands advances it by one, a removal gives no position back, and
//!   the version a write answers is the exact string `GetClusterPolicy` reports and
//!   `expectedPolicyVersion` is compared against.
//!
//! The sibling suites walk the sequence over the calls that do and do not land a
//! document (`tests/all/policy_version_token_class.rs`, whose helpers this suite shares,
//! `tests/all/policy_version_counts_landed_writes.rs` and
//! `tests/all/policy_version_counts_only_policy_writes.rs`); what is asserted here is
//! where that sequence starts, which is what a client cannot tell from a count of
//! writes.
//!
//! Every case drives the real request path through the `Dsql` harness in
//! `tests/all/harness.rs`, this crate's one test client.

use serde_json::json;

use crate::harness::{policy_document, Answer, Dsql};
use crate::policy_version_conflict_and_lockout::benign_document;
use crate::policy_version_token_class::{put, settled, version_number, VersionSequence};

/// How far above its cluster's creation point the cluster's first policy version may
/// sit when it is asserted against that point.
///
/// `CreateCluster` answers `creationTime` as a timestamp (`smithy_query(query=
/// "operation", operation="CreateCluster")`), which travels as a JSON number and comes
/// back finer than a millisecond but not to the exact microsecond — so the window a
/// first version is held to is wider than that reading's resolution, and still orders of
/// magnitude narrower than the small ordinals a count of a cluster's writes would
/// answer.
const CREATION_POINT_SLACK: u64 = 2_000;

/// The position in a cluster's change sequence the cluster's creation stands at, read
/// off the `creationTime` its create answered: that instant in microseconds.
fn creation_point(case: &str, created: &Answer) -> u64 {
    let seconds = created
        .get("creationTime")
        .as_f64()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: CreateCluster must answer a creationTime, got {:?}",
                created.body
            )
        });
    assert!(
        seconds > 0.0,
        "case {case:?}: creationTime must name an instant after the epoch, got {seconds}"
    );
    (seconds * 1_000_000.0).round() as u64
}

/// One call a row makes on its cluster's policy after the create.
enum Step {
    /// `PutClusterPolicy` with a document of its own, which lands.
    Write,
    /// `DeleteClusterPolicy` conditioned on the attached version, which removes the
    /// document and takes no position of its own.
    Remove,
}

/// One cluster of the table: how its first document arrives, and the policy calls made
/// on it afterwards.
struct Row {
    name: &'static str,
    /// Whether `CreateCluster` carries the first document INLINE — the one attach that
    /// happens before the cluster is in the store — rather than `PutClusterPolicy`
    /// attaching it.
    inline_first: bool,
    steps: &'static [Step],
}

/// The rows span what the rule generalises over: the entry point the cluster's FIRST
/// version is drawn by, how many writes land on one cluster, and whether a removal
/// interrupts the sequence.
fn rows() -> Vec<Row> {
    vec![
        Row {
            name: "one put onto a cluster created without a policy",
            inline_first: false,
            steps: &[Step::Write],
        },
        Row {
            name: "a policy attached inline at create and never replaced",
            inline_first: true,
            steps: &[],
        },
        Row {
            name: "four successive puts onto one cluster",
            inline_first: false,
            steps: &[Step::Write, Step::Write, Step::Write, Step::Write],
        },
        Row {
            name: "a put, a removal, and a put again",
            inline_first: false,
            steps: &[Step::Write, Step::Remove, Step::Write],
        },
        Row {
            name: "an inline policy removed and replaced",
            inline_first: true,
            steps: &[Step::Remove, Step::Write],
        },
    ]
}

/// RULE: a cluster's policy versions are positions in that cluster's own change
/// sequence — the sequence starts where the cluster was created, so the first version a
/// cluster issues is a point in its history rather than the number of writes it has
/// taken, and every write that lands advances it by one while a removal gives no
/// position back.
#[tokio::test]
async fn a_clusters_policy_versions_are_positions_in_its_own_change_sequence() {
    let dsql = Dsql::new();
    let rows = rows();

    // Every cluster is created up front, so the clock's CREATING -> ACTIVE transition
    // is waited for once rather than per row.
    let mut clusters = Vec::with_capacity(rows.len());
    for row in &rows {
        let mut body = json!({"deletionProtectionEnabled": false});
        if row.inline_first {
            body["policy"] = json!(benign_document(0));
        }
        let created = dsql.create(body).await;
        assert_eq!(
            created.status, 200,
            "case {:?}: CreateCluster must answer 200, got {} {:?}",
            row.name, created.status, created.body
        );
        clusters.push((created.str("identifier"), creation_point(row.name, &created)));
    }
    for (row, (identifier, _)) in rows.iter().zip(&clusters) {
        settled(&dsql, row.name, identifier).await;
    }

    for (row, (identifier, creation)) in rows.iter().zip(&clusters) {
        let case = row.name;
        let mut sequence = VersionSequence::default();
        // Every version this cluster issued, in order.
        let mut issued: Vec<String> = Vec::new();

        if row.inline_first {
            let read = dsql.get_policy(identifier).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: the inline policy must be readable, got {} {:?}",
                read.status, read.body
            );
            let version = read.str("policyVersion");
            sequence.advanced(case, "the inline attach", &version);
            issued.push(version);
        }

        for (index, step) in row.steps.iter().enumerate() {
            match step {
                Step::Write => {
                    let document = benign_document(index + 1);
                    let write = format!("the write of step #{index}");
                    let version = put(&dsql, case, identifier, &document).await;
                    sequence.advanced(case, &write, &version);
                    issued.push(version.clone());

                    let read = dsql.get_policy(identifier).await;
                    assert_eq!(
                        (read.status, read.str("policyVersion")),
                        (200, version.clone()),
                        "case {case:?}: after {write} the read must report {version:?}, \
                         got {} {:?}",
                        read.status,
                        read.body
                    );
                    assert_eq!(
                        policy_document(&read.str("policy")),
                        policy_document(&document),
                        "case {case:?}: after {write} the read must report the written \
                         document, got {:?}",
                        read.str("policy")
                    );
                }
                Step::Remove => {
                    let attached = issued
                        .last()
                        .cloned()
                        .expect("a row removes a document only after one was attached");
                    let answer = dsql
                        .delete_policy(identifier, &format!("?expected-policy-version={attached}"))
                        .await;
                    assert_eq!(
                        (answer.status, answer.str("policyVersion")),
                        (200, attached.clone()),
                        "case {case:?}: the removal of step #{index} must answer the version \
                         it removed, got {} {:?}",
                        answer.status,
                        answer.body
                    );
                    assert_eq!(
                        dsql.get_policy(identifier).await.status,
                        404,
                        "case {case:?}: after the removal of step #{index} the cluster must \
                         hold no policy"
                    );
                }
            }
        }

        // The cluster's FIRST version sits where the cluster itself was created: it is a
        // position in this cluster's history, so it is nowhere near the number of policy
        // writes the cluster has taken.
        let first = version_number(case, "the cluster's first policy write", &issued[0]);
        let written = issued.len() as u64;
        let floor = creation.saturating_sub(CREATION_POINT_SLACK);
        let ceiling = creation + written + CREATION_POINT_SLACK;
        assert!(
            (floor..=ceiling).contains(&first),
            "case {case:?}: the first version must sit at the cluster's creation point \
             {creation} (within {CREATION_POINT_SLACK}), got {first}"
        );
        assert!(
            first > written,
            "case {case:?}: the first version must be a position in the cluster's sequence \
             rather than the count of its {written} write(s), got {first}"
        );

        // No position names two documents of this cluster: a removal gave none back.
        let mut distinct = issued.clone();
        distinct.sort();
        distinct.dedup();
        assert_eq!(
            distinct.len(),
            issued.len(),
            "case {case:?}: every version this cluster issued must be its own, got {issued:?}"
        );

        // ... and the version a client last read is the one it names as the version it
        // replaces, which is what makes the conditional write expressible at all.
        let attached = issued
            .last()
            .cloned()
            .expect("every row leaves a document attached");
        let replacement = benign_document(7);
        let conditional = dsql
            .put_policy(
                identifier,
                json!({
                    "policy": replacement.clone(),
                    "expectedPolicyVersion": attached.clone(),
                }),
            )
            .await;
        assert_eq!(
            conditional.status, 200,
            "case {case:?}: a write naming the attached version {attached:?} must answer 200, \
             got {} {:?}",
            conditional.status,
            conditional.body
        );
        sequence.advanced(case, "the conditional write", &conditional.str("policyVersion"));
    }
}

/// RULE, the per-cluster half: each cluster's sequence starts at its OWN creation point,
/// so clusters created one after another report first versions in that same order and no
/// cluster's writes move another's sequence.
#[tokio::test]
async fn each_clusters_sequence_starts_at_its_own_creation_point() {
    let dsql = Dsql::new();
    let case = "three clusters created one after another";

    let mut clusters = Vec::with_capacity(3);
    for index in 0..3 {
        let created = dsql.create(json!({"deletionProtectionEnabled": false})).await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateCluster #{index} must answer 200, got {} {:?}",
            created.status, created.body
        );
        clusters.push((created.str("identifier"), creation_point(case, &created)));
    }
    for (identifier, _) in &clusters {
        settled(&dsql, case, identifier).await;
    }

    let mut firsts: Vec<u64> = Vec::with_capacity(clusters.len());
    for (index, (identifier, creation)) in clusters.iter().enumerate() {
        let version = put(&dsql, case, identifier, &benign_document(index)).await;
        let number = version_number(case, &format!("the write onto cluster #{index}"), &version);
        let floor = creation.saturating_sub(CREATION_POINT_SLACK);
        let ceiling = creation + 1 + CREATION_POINT_SLACK;
        assert!(
            (floor..=ceiling).contains(&number),
            "case {case:?}: cluster #{index}'s first version must sit at its own creation \
             point {creation} (within {CREATION_POINT_SLACK}), got {number}"
        );
        firsts.push(number);
    }

    // Each cluster was created after the one before it, so its sequence starts no
    // earlier: the positions are each cluster's own rather than draws from one counter
    // the store shares out.
    for window in firsts.windows(2) {
        assert!(
            window[0] <= window[1],
            "case {case:?}: a cluster created later must start no earlier, got {firsts:?}"
        );
    }
}
