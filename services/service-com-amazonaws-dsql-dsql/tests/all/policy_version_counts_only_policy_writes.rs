// SPDX-License-Identifier: CC0-1.0

//! WHICH of a cluster's operations move its policy version, over the policy a
//! `CreateCluster` attached inline.
//!
//! `GetClusterPolicyOutput$policyVersion` is "the version of the policy document. This
//! version number is incremented each time the policy is updated", and
//! `PutClusterPolicyOutput$policyVersion` "the version of the policy after it has been
//! updated or created"
//! (`smithy_query(query="doc",shape="GetClusterPolicyOutput",member="policyVersion")`).
//! The member is therefore a decimal counter of the policy WRITES one cluster has
//! taken, which has two halves this suite asserts together:
//!
//! * the first document a cluster takes reads back under the first version as a decimal
//!   number a client can parse, including when `CreateCluster` attached it inline — the
//!   one entry point that stores a policy before the cluster is in the store;
//! * nothing but a policy write moves that number: a read of the policy, a read of the
//!   cluster or its endpoint service, an update of the cluster and a tag write all leave
//!   it where it is, so the next write that lands answers the version a client read
//!   incremented by one and a client can name the version it is replacing in
//!   `expectedPolicyVersion`.
//!
//! The sibling suites walk the counter over the POLICY calls: `tests/all/
//! policy_version_token_class.rs` over the writes that land (whose helpers this suite
//! shares) and `tests/all/policy_version_counts_landed_writes.rs` over the policy calls
//! that do not. What is new here is the rest of the cluster's surface: an operation that
//! stores no policy document — a reporting one or a mutation of something else — is not
//! a policy update and takes no version.
//!
//! Every case drives the real request path through the `Dsql` harness in
//! `tests/all/harness.rs`, this crate's one test client.

use serde_json::json;

use crate::harness::{percent_encode_label, policy_document, Dsql, TAG_MUTATION_SUCCESS_STATUS};
use crate::policy_version_conflict_and_lockout::benign_document;
use crate::policy_version_token_class::{assert_version, settled, version_number, FIRST_VERSION};

/// The tag a row's tag write puts on the cluster and takes off again. Inside
/// `TagKey`/`TagValue`'s published form (`smithy_query(query="shape",
/// shape="TagKey,TagValue")`), so the write itself is served rather than refused.
const TAG_KEY: &str = "purpose";
/// See [`TAG_KEY`].
const TAG_VALUE: &str = "policy-version-counter";

/// What a row does to the cluster between the two policy reads: a call, or a short run
/// of calls, that stores NO policy document on it.
enum Unrelated {
    /// The policy read itself, made this many times — a report of the version, which
    /// may not move the version it reports.
    RepeatedPolicyReads(usize),
    /// `GetCluster` followed by `ListClusters`.
    ClusterReads,
    /// `UpdateCluster` toggling `deletionProtectionEnabled` — a MUTATION of the
    /// cluster that touches no policy — awaited back into `ACTIVE`.
    ClusterUpdate,
    /// `TagResource` then `UntagResource` on the cluster's ARN: a mutation of another
    /// of the cluster's records.
    TagWrites,
    /// `GetVpcEndpointServiceName`, a read of a value derived from the cluster.
    EndpointServiceRead,
}

/// One row: the inline document the cluster is created with, and the call that must
/// leave its policy version alone.
struct Row {
    name: &'static str,
    /// The [`benign_document`] round `CreateCluster` carries inline, so rows differ in
    /// the document their counter is started by as well as in the call they make.
    document: usize,
    unrelated: Unrelated,
}

/// The rows span what the rule generalises over: the KIND of operation that is not a
/// policy write (a report of the very member, a report of the cluster, a collection
/// read, a mutation of the cluster itself, a mutation of its tags, a read of a derived
/// name), and the document the cluster's counter was started with.
fn rows() -> Vec<Row> {
    vec![
        Row {
            name: "three reads of the policy itself",
            document: 0,
            unrelated: Unrelated::RepeatedPolicyReads(3),
        },
        Row {
            name: "a read of the cluster and of the account's clusters",
            document: 1,
            unrelated: Unrelated::ClusterReads,
        },
        Row {
            name: "an update of the cluster that touches no policy",
            document: 2,
            unrelated: Unrelated::ClusterUpdate,
        },
        Row {
            name: "a tag written onto the cluster and removed again",
            document: 3,
            unrelated: Unrelated::TagWrites,
        },
        Row {
            name: "a read of the cluster's endpoint service name",
            document: 4,
            unrelated: Unrelated::EndpointServiceRead,
        },
    ]
}

/// Make the row's calls, asserting each one was served — a refused call would leave the
/// version alone for the wrong reason.
async fn exercise(dsql: &Dsql, case: &str, identifier: &str, arn: &str, unrelated: &Unrelated) {
    match unrelated {
        Unrelated::RepeatedPolicyReads(times) => {
            for round in 0..*times {
                let read = dsql.get_policy(identifier).await;
                assert_eq!(
                    read.status, 200,
                    "case {case:?}: policy read #{round} must answer 200, got {} {:?}",
                    read.status, read.body
                );
            }
        }
        Unrelated::ClusterReads => {
            let read = dsql.get(identifier).await;
            assert_eq!(
                read.status, 200,
                "case {case:?}: GetCluster must answer 200, got {} {:?}",
                read.status, read.body
            );
            let listed = dsql.list("").await;
            assert_eq!(
                listed.status, 200,
                "case {case:?}: ListClusters must answer 200, got {} {:?}",
                listed.status, listed.body
            );
        }
        Unrelated::ClusterUpdate => {
            let updated = dsql
                .update(identifier, json!({"deletionProtectionEnabled": true}))
                .await;
            assert_eq!(
                updated.status, 200,
                "case {case:?}: UpdateCluster must answer 200, got {} {:?}",
                updated.status, updated.body
            );
            // The update leaves the clock owing the cluster its way back into ACTIVE;
            // the policy write that follows needs a cluster that accepts a mutation.
            settled(dsql, case, identifier).await;
        }
        Unrelated::TagWrites => {
            let tagged = dsql
                .tag_resource(arn, json!({"tags": {TAG_KEY: TAG_VALUE}}))
                .await;
            assert_eq!(
                tagged.status, TAG_MUTATION_SUCCESS_STATUS,
                "case {case:?}: TagResource must answer {TAG_MUTATION_SUCCESS_STATUS}, \
                 got {} {:?}",
                tagged.status, tagged.body
            );
            let untagged = dsql
                .call(
                    "DELETE",
                    &format!("/tags/{}?tagKeys={TAG_KEY}", percent_encode_label(arn)),
                    None,
                )
                .await;
            assert_eq!(
                untagged.status, TAG_MUTATION_SUCCESS_STATUS,
                "case {case:?}: UntagResource must answer {TAG_MUTATION_SUCCESS_STATUS}, \
                 got {} {:?}",
                untagged.status, untagged.body
            );
        }
        Unrelated::EndpointServiceRead => {
            let named = dsql
                .call(
                    "GET",
                    &format!("/clusters/{identifier}/vpc-endpoint-service-name"),
                    None,
                )
                .await;
            assert_eq!(
                named.status, 200,
                "case {case:?}: GetVpcEndpointServiceName must answer 200, got {} {:?}",
                named.status, named.body
            );
        }
    }
}

/// RULE: a cluster's `policyVersion` is the decimal count of the policy writes that
/// landed on it — the inline attach at create reads back under the first version — and
/// an operation that stores no policy document takes no version, so the next write that
/// lands answers the version the caller read incremented by one.
#[tokio::test]
async fn only_a_policy_write_moves_a_clusters_policy_version() {
    let dsql = Dsql::new();
    let rows = rows();

    // One cluster per row, each carrying its own policy INLINE, and all created before
    // the waiting starts so the clock's CREATING -> ACTIVE transition is waited for
    // once rather than per row.
    let mut clusters = Vec::with_capacity(rows.len());
    for row in &rows {
        let created = dsql
            .create(json!({
                "deletionProtectionEnabled": false,
                "policy": benign_document(row.document),
            }))
            .await;
        assert_eq!(
            created.status, 200,
            "case {:?}: CreateCluster with an inline policy must answer 200, got {} {:?}",
            row.name, created.status, created.body
        );
        clusters.push((created.str("identifier"), created.str("arn")));
    }
    for (row, (identifier, _)) in rows.iter().zip(&clusters) {
        settled(&dsql, row.name, identifier).await;
    }

    for (row, (identifier, arn)) in rows.iter().zip(&clusters) {
        let case = row.name;
        let inline = benign_document(row.document);

        // The inline attach is this cluster's FIRST policy write, so the reader reports
        // the document it was given under the first version — a decimal number.
        let read = dsql.get_policy(identifier).await;
        assert_eq!(
            read.status, 200,
            "case {case:?}: the inline policy must be readable, got {} {:?}",
            read.status, read.body
        );
        let attached = read.str("policyVersion");
        assert_version(case, "the inline attach", &attached, FIRST_VERSION);
        assert_eq!(
            policy_document(&read.str("policy")),
            policy_document(&inline),
            "case {case:?}: the reader must report the inline document, got {:?}",
            read.str("policy")
        );

        exercise(&dsql, case, identifier, arn, &row.unrelated).await;

        // Nothing the row did was a policy update: the version and the document a later
        // caller reads are still the ones the inline attach stored.
        let read = dsql.get_policy(identifier).await;
        assert_eq!(
            (read.status, read.str("policyVersion")),
            (200, attached.clone()),
            "case {case:?}: the policy must still be version {attached:?}, got {} {:?}",
            read.status,
            read.body
        );
        assert_eq!(
            policy_document(&read.str("policy")),
            policy_document(&inline),
            "case {case:?}: the document must be unchanged, got {:?}",
            read.str("policy")
        );

        // ... so the next write that DOES land continues the cluster's own count from
        // the version the caller read, which it can name as the version it replaces.
        let replacement = benign_document(row.document + 1);
        let written = dsql
            .put_policy(
                identifier,
                json!({
                    "policy": replacement.clone(),
                    "expectedPolicyVersion": attached.clone(),
                }),
            )
            .await;
        assert_eq!(
            written.status, 200,
            "case {case:?}: a write conditioned on {attached:?} must be applied, got {} {:?}",
            written.status, written.body
        );
        let next = written.str("policyVersion");
        assert_version(
            case,
            "the write after the row's calls",
            &next,
            version_number(case, "the attached version", &attached) + 1,
        );

        let read = dsql.get_policy(identifier).await;
        assert_eq!(
            (read.status, read.str("policyVersion")),
            (200, next.clone()),
            "case {case:?}: the read must report {next:?} after the write, got {} {:?}",
            read.status,
            read.body
        );
        assert_eq!(
            policy_document(&read.str("policy")),
            policy_document(&replacement),
            "case {case:?}: the read must report the replacement document, got {:?}",
            read.str("policy")
        );
    }
}
