// SPDX-License-Identifier: CC0-1.0

//! What KIND of value a cluster policy's `policyVersion` is, over every write that
//! draws one.
//!
//! `GetClusterPolicyOutput$policyVersion` is "the version of the policy document. This
//! version number is incremented each time the policy is updated", and
//! `PutClusterPolicyOutput$policyVersion` "the version of the policy after it has been
//! updated or created"
//! (`smithy_query(query="doc",shape="GetClusterPolicyOutput",member="policyVersion")`).
//! So the member is a per-cluster VERSION NUMBER:
//!
//! * it is a decimal number, so a client can parse it and compare two of them to tell
//!   which document is newer;
//! * every write after a cluster's first answers the version before it advanced by one —
//!   whichever entry point attached the document and whether or not two writes carry the
//!   same document;
//! * a version is one CLUSTER's: the sequence a cluster's writes walk is its own, so two
//!   clusters walk their own and a version of one names nothing on the other;
//! * it is the exact string `GetClusterPolicy` reports and the conditional write and
//!   delete are compared against.
//!
//! WHERE a cluster's sequence starts — at the cluster's own creation point, so the first
//! version is a position in the cluster's history rather than a count of its writes — is
//! pinned by `tests/all/policy_version_change_sequence.rs`.
//!
//! The refusal WORDING of a claim the cluster does not hold is pinned by
//! `tests/all/policy_version_conflict_and_lockout.rs`, whose sentence this suite
//! reuses; what is asserted here is which claims a caller can make at all.
//!
//! Every case drives the real request path through the `Dsql` harness in
//! `tests/all/harness.rs`, this crate's one test client.

use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use crate::harness::{policy_document, Dsql};
use crate::policy_version_conflict_and_lockout::{benign_document, version_message};

/// Far past the span this service owes a cluster its `CREATING -> ACTIVE`
/// transition in, so a loaded or slow host still settles well inside it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How often [`settled`] looks again while it waits for that transition.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A cluster's policy version as a test follows it across that cluster's writes: the
/// version its last policy write answered, and what the next one must answer.
///
/// A version is a position in ONE cluster's change sequence, so a test learns where that
/// cluster's sequence stands by reading the first version the cluster issues and holds
/// every version after it to the one before it advanced by one. Shared with
/// `tests/all/policy_version_counts_landed_writes.rs` and
/// `tests/all/policy_version_counts_only_policy_writes.rs`, which walk the same sequence
/// over the calls that do NOT land a document.
#[derive(Debug, Default)]
pub(crate) struct VersionSequence {
    issued: Option<u64>,
}

impl VersionSequence {
    /// Follow `version`, which `write` answered, and assert it continues this cluster's
    /// sequence: the cluster's FIRST version is wherever its sequence stands, and every
    /// version after it is the one before it advanced by one.
    pub(crate) fn advanced(&mut self, case: &str, write: &str, version: &str) -> u64 {
        let number = version_number(case, write, version);
        match self.issued {
            None => assert!(
                number > 0,
                "case {case:?}: {write} must answer a position in the cluster's version \
                 sequence, got {version:?}"
            ),
            Some(issued) => assert_eq!(
                number,
                issued + 1,
                "case {case:?}: {write} must answer version {}, got {version:?}",
                issued + 1
            ),
        }
        self.issued = Some(number);
        number
    }

    /// The version this cluster's last policy write answered, or a panic when no write
    /// of it has been followed yet.
    pub(crate) fn issued(&self, case: &str) -> u64 {
        self.issued
            .unwrap_or_else(|| panic!("case {case:?}: no policy write of this cluster was followed"))
    }
}

/// Wait for a cluster's `CREATING -> ACTIVE` transition by asking for the cluster's
/// status until it has moved — the CONDITION, never a fixed duration — bounded by
/// [`SETTLE_DEADLINE`].
pub(crate) async fn settled(dsql: &Dsql, case: &str, identifier: &str) {
    let deadline = SystemTime::now() + SETTLE_DEADLINE;
    loop {
        let read = dsql.get(identifier).await;
        if read.status == 200 && read.str("status") == "ACTIVE" {
            return;
        }
        assert!(
            SystemTime::now() < deadline,
            "case {case:?}: cluster {identifier:?} must reach ACTIVE, last read {} {:?}",
            read.status,
            read.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// The version number `version` denotes, or a panic naming the write it came from: a
/// `policyVersion` is a decimal version number, so a client parses it.
pub(crate) fn version_number(case: &str, write: &str, version: &str) -> u64 {
    version.parse::<u64>().unwrap_or_else(|_| {
        panic!("case {case:?}: {write} must answer a decimal version number, got {version:?}")
    })
}

/// Assert `version` is the `expected` version of a cluster's policy, naming the write it
/// came from.
pub(crate) fn assert_version(case: &str, write: &str, version: &str, expected: u64) {
    let number = version_number(case, write, version);
    assert_eq!(
        number, expected,
        "case {case:?}: {write} must answer version {expected}, got {version:?}"
    );
}

/// `CreateCluster` for a cluster of a case, answering its identifier. The policy, if
/// the case attaches one inline, travels with the create.
async fn create(dsql: &Dsql, case: &str, inline_document: Option<String>) -> String {
    let mut body = json!({"deletionProtectionEnabled": false});
    if let Some(document) = inline_document {
        body["policy"] = json!(document);
    }
    let created = dsql.create(body).await;
    assert_eq!(
        created.status, 200,
        "case {case:?}: CreateCluster must answer 200, got {} {:?}",
        created.status, created.body
    );
    created.str("identifier")
}

/// One policy write, as a client makes it: `PutClusterPolicy` on a cluster that
/// exists, answering the version it drew.
pub(crate) async fn put(dsql: &Dsql, case: &str, identifier: &str, document: &str) -> String {
    let answer = dsql
        .put_policy(identifier, json!({"policy": document}))
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: PutClusterPolicy must answer 200, got {} {:?}",
        answer.status, answer.body
    );
    answer.str("policyVersion")
}

/// One cluster of the write table: how its FIRST policy arrives, and which further
/// documents `PutClusterPolicy` attaches afterwards.
struct WriteCase {
    name: &'static str,
    /// Whether `CreateCluster` carries the first document INLINE (the one attach
    /// that happens before the cluster is in the store) rather than
    /// `PutClusterPolicy` attaching it.
    inline_first: bool,
    /// The `benign_document` rounds `PutClusterPolicy` attaches, in order. A round
    /// that repeats attaches the very same document again.
    put_rounds: &'static [usize],
}

/// The rows span what the rule generalises over: the entry point that draws the
/// version, how many writes land on one cluster, whether two writes of a cluster
/// carry the same document, and whether two clusters carry the same document.
fn write_cases() -> Vec<WriteCase> {
    vec![
        WriteCase {
            name: "a policy attached inline at create and never replaced",
            inline_first: true,
            put_rounds: &[],
        },
        WriteCase {
            name: "one put onto a cluster created without a policy",
            inline_first: false,
            put_rounds: &[0],
        },
        WriteCase {
            name: "three successive puts of alternating documents",
            inline_first: false,
            put_rounds: &[0, 1, 2],
        },
        WriteCase {
            name: "two puts of the very same document",
            inline_first: false,
            put_rounds: &[0, 0],
        },
        WriteCase {
            name: "an inline policy replaced twice",
            inline_first: true,
            put_rounds: &[1, 1],
        },
        WriteCase {
            name: "the same first document as the other rows, on its own cluster",
            inline_first: false,
            put_rounds: &[0],
        },
    ]
}

/// RULE: a cluster's policy writes walk that cluster's own version sequence — every
/// write answers the version before it advanced by one — and the version a write answers
/// is the exact string `GetClusterPolicy` reports back beside the document it stored.
#[tokio::test]
async fn every_policy_write_takes_the_next_version_of_its_clusters_policy() {
    let dsql = Dsql::new();
    let cases = write_cases();

    // Every cluster is created up front, so the clock's CREATING -> ACTIVE
    // transition is waited for once rather than per case.
    let mut clusters = Vec::with_capacity(cases.len());
    for case in &cases {
        let inline = case.inline_first.then(|| benign_document(0));
        clusters.push(create(&dsql, case.name, inline).await);
    }
    for (case, identifier) in cases.iter().zip(&clusters) {
        settled(&dsql, case.name, identifier).await;
    }

    for (case, identifier) in cases.iter().zip(&clusters) {
        // The writes of this cluster, followed from the first one: each takes the
        // position after the one before it, whichever entry point made the write.
        let mut sequence = VersionSequence::default();
        let mut written = 0_u64;

        if case.inline_first {
            written += 1;
            let read = dsql.get_policy(identifier).await;
            assert_eq!(
                read.status, 200,
                "case {:?}: the inline policy must be readable, got {} {:?}",
                case.name, read.status, read.body
            );
            sequence.advanced(case.name, "the inline attach", &read.str("policyVersion"));
        }

        for (round, document_round) in case.put_rounds.iter().enumerate() {
            let document = benign_document(*document_round);
            let write = format!("write #{round} (document {document_round})");
            written += 1;
            let version = put(&dsql, case.name, identifier, &document).await;
            sequence.advanced(case.name, &write, &version);

            // The version is the string the READ reports, beside the document it was
            // stored with.
            let read = dsql.get_policy(identifier).await;
            assert_eq!(
                (read.status, read.str("policyVersion")),
                (200, version.clone()),
                "case {:?}: after {write} the read must report {version:?}, got {} {:?}",
                case.name,
                read.status,
                read.body
            );
            assert_eq!(
                policy_document(&read.str("policy")),
                policy_document(&document),
                "case {:?}: after {write} the read must report the written document, got {:?}",
                case.name,
                read.str("policy")
            );
        }

        assert!(
            written > 0,
            "case {:?}: the row must make at least one policy write",
            case.name
        );
    }
}

/// RULE, the per-cluster half: the sequence a cluster's policy writes walk is that
/// cluster's own, so two clusters driven through the same calls walk their own — and a
/// version drawn for one cluster is no claim about the other's policy.
#[tokio::test]
async fn a_version_counts_the_writes_of_one_cluster() {
    let dsql = Dsql::new();
    let case = "two clusters driven through the same calls";

    let first = create(&dsql, case, Some(benign_document(0))).await;
    let second = create(&dsql, case, None).await;
    settled(&dsql, case, &first).await;
    settled(&dsql, case, &second).await;

    // The inline attach of the first cluster and the put onto the second are each that
    // cluster's FIRST policy write, so each answers a position in its OWN sequence.
    let mut first_sequence = VersionSequence::default();
    let mut second_sequence = VersionSequence::default();
    let inline = dsql.get_policy(&first).await.str("policyVersion");
    first_sequence.advanced(case, "the inline attach", &inline);
    let attached = put(&dsql, case, &second, &benign_document(0)).await;
    second_sequence.advanced(case, "the put onto the second cluster", &attached);

    // ... and a write of one cluster does not move the other's sequence: the next write
    // of the first cluster takes the position after its own inline attach, and the
    // second cluster's policy stays where its own write left it.
    let replaced = put(&dsql, case, &first, &benign_document(1)).await;
    first_sequence.advanced(case, "the replacement on the first cluster", &replaced);
    let read = dsql.get_policy(&second).await;
    assert_eq!(
        (read.status, read.str("policyVersion")),
        (200, attached.clone()),
        "case {case:?}: the other cluster's policy must be untouched, got {} {:?}",
        read.status,
        read.body
    );
    assert_eq!(
        second_sequence.issued(case),
        version_number(case, "the second cluster's read", &read.str("policyVersion")),
        "case {case:?}: the second cluster must still stand where its own write left it"
    );
}

/// One claim a caller makes about a version the cluster does NOT hold, and how it is
/// named. The values span what a client can get wrong: a version the cluster has not
/// reached, one it has already left, zero, a value that is not a number at all, and the
/// attached version spelled with a leading zero.
struct GuessCase {
    name: &'static str,
    /// The claim, given the cluster's identifier and the attached version.
    claimed: fn(&str, &str) -> String,
}

fn guess_cases() -> Vec<GuessCase> {
    vec![
        GuessCase {
            name: "the version after the attached one",
            claimed: |_, attached| {
                let number = attached.parse::<u64>().unwrap_or_default();
                (number + 1).to_string()
            },
        },
        GuessCase {
            name: "a version several writes ahead",
            claimed: |_, attached| {
                let number = attached.parse::<u64>().unwrap_or_default();
                (number + 7).to_string()
            },
        },
        GuessCase {
            name: "zero, which no write takes",
            claimed: |_, _| "0".to_string(),
        },
        GuessCase {
            name: "the cluster's own identifier",
            claimed: |identifier, _| identifier.to_string(),
        },
        GuessCase {
            name: "the attached version with a leading zero",
            claimed: |_, attached| format!("0{attached}"),
        },
    ]
}

/// RULE, the consequence: a conditional write or delete naming any version but the one
/// attached is refused and changes nothing, while the version the caller DID read is
/// accepted — which is what makes `expectedPolicyVersion` the concurrency check it is
/// documented as.
#[tokio::test]
async fn a_conditional_write_naming_an_unattached_version_is_refused() {
    let dsql = Dsql::new();
    let cases = guess_cases();
    // One cluster per case and per entry point, so a refused claim is asserted
    // against a cluster nothing else has touched. All are created before the one
    // wait, so the clock's CREATING -> ACTIVE transition is waited for once.
    let mut clusters = Vec::with_capacity(cases.len() * 2);
    for _ in 0..cases.len() * 2 {
        clusters.push(create(&dsql, "the guess table", None).await);
    }
    for identifier in &clusters {
        settled(&dsql, "the guess table", identifier).await;
    }

    for (index, case) in cases.iter().enumerate() {
        for (entry, identifier) in [
            ("PutClusterPolicy", &clusters[index * 2]),
            ("DeleteClusterPolicy", &clusters[index * 2 + 1]),
        ] {
            let document = benign_document(0);
            let attached = put(&dsql, case.name, identifier, &document).await;
            let attached_number = version_number(case.name, "the attach", &attached);
            let claimed = (case.claimed)(identifier, &attached);
            assert_ne!(
                claimed, attached,
                "case {:?} on {entry}: the row must claim something other than the \
                 attached version",
                case.name
            );

            let answer = match entry {
                "PutClusterPolicy" => {
                    dsql.put_policy(
                        identifier,
                        json!({
                            "policy": benign_document(1),
                            "expectedPolicyVersion": claimed.clone(),
                        }),
                    )
                    .await
                }
                _ => {
                    dsql.delete_policy(identifier, &format!("?expected-policy-version={claimed}"))
                        .await
                }
            };

            // A claim about a version the cluster does not hold: a conflict on the
            // write, which replaces a policy that IS there, and an absent version on
            // the delete, which addresses the version it removes.
            let (expected_status, expected_error) = match entry {
                "PutClusterPolicy" => (409, "ConflictException"),
                _ => (404, "ResourceNotFoundException"),
            };
            assert_eq!(
                (answer.status, answer.error.as_deref()),
                (expected_status, Some(expected_error)),
                "case {:?} on {entry}: expected {expected_status} {expected_error}, got {} {:?}",
                case.name,
                answer.status,
                answer.body
            );
            assert_eq!(
                answer.message(),
                version_message(identifier, &claimed),
                "case {:?} on {entry}: expected the request-derived sentence, got {:?}",
                case.name,
                answer.message()
            );

            // The refused claim changed nothing: the attached document is still
            // there, under the version the caller read.
            let read = dsql.get_policy(identifier).await;
            assert_eq!(
                (read.status, read.str("policyVersion")),
                (200, attached.clone()),
                "case {:?} on {entry}: the attached policy must still be {attached:?}, \
                 got {} {:?}",
                case.name,
                read.status,
                read.body
            );
            assert_eq!(
                policy_document(&read.str("policy")),
                policy_document(&document),
                "case {:?} on {entry}: the attached document must be unchanged, got {:?}",
                case.name,
                read.str("policy")
            );

            // The control row: the version the caller DID read is accepted on the very
            // same call, so the refusals above are about the claim and not about the
            // member. A write takes the next version; a delete answers the version it
            // removed.
            let (served, expected_version): (Value, u64) = match entry {
                "PutClusterPolicy" => (
                    dsql.put_policy(
                        identifier,
                        json!({
                            "policy": benign_document(1),
                            "expectedPolicyVersion": attached.clone(),
                        }),
                    )
                    .await
                    .body,
                    attached_number + 1,
                ),
                _ => (
                    dsql.delete_policy(identifier, &format!("?expected-policy-version={attached}"))
                        .await
                        .body,
                    attached_number,
                ),
            };
            let served_version = served
                .get("policyVersion")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert_version(
                case.name,
                "the conditional call",
                served_version,
                expected_version,
            );
        }
    }
}
