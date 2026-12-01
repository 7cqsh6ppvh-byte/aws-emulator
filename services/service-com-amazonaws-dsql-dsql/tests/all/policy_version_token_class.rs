// SPDX-License-Identifier: CC0-1.0

//! The CLASS of value a cluster policy's `policyVersion` is, over every write that
//! mints one.
//!
//! `PolicyVersion` constrains nothing (`smithy_query(query="shape",
//! shape="PolicyVersion")`: a plain string with no length, pattern or enum), and the
//! only thing a caller ever does with the value is hand it straight back in
//! `expectedPolicyVersion` (`PutClusterPolicy`) or `expected-policy-version`
//! (`DeleteClusterPolicy`) — the members documented as the guard against concurrent
//! modification. So what the member IS is a per-write opaque token:
//!
//! * every policy write is stored under a token of its own, drawn fresh: unique
//!   across the writes of a cluster and across the clusters of the store, whichever
//!   entry point attached the document and whether or not two writes carry the same
//!   document;
//! * the token carries nothing a caller could have computed instead of reading it —
//!   it is not a position in a sequence, not derived from the cluster or the
//!   document, and two independent stores do not answer the same one for the same
//!   call; so a version a caller has not read cannot be claimed;
//! * it is the exact string `GetClusterPolicy` reports and the conditional write and
//!   delete are compared against.
//!
//! The refusal WORDING of a claim the cluster does not hold is pinned by
//! `tests/all/policy_version_conflict_and_lockout.rs`, whose sentence this suite
//! reuses; what is asserted here is which claims a caller can make at all.
//!
//! Every case drives the real request path through the `Dsql` harness in
//! `tests/all/harness.rs`, this crate's one test client.

use std::collections::BTreeSet;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

use crate::harness::{policy_document, Dsql};
use crate::policy_version_conflict_and_lockout::{benign_document, version_message};

/// Far past the span this service owes a cluster its `CREATING -> ACTIVE`
/// transition in, so a loaded or slow host still settles well inside it.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);

/// How often [`settled`] looks again while it waits for that transition.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// Wait for a cluster's `CREATING -> ACTIVE` transition by asking for the cluster's
/// status until it has moved — the CONDITION, never a fixed duration — bounded by
/// [`SETTLE_DEADLINE`].
async fn settled(dsql: &Dsql, case: &str, identifier: &str) {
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

/// Whether `token` belongs to the class a `PolicyVersion` this service issues
/// belongs to: an opaque high-entropy identifier, written in the canonical
/// hyphenated UUID text — five lowercase-hexadecimal groups of 8-4-4-4-12.
///
/// The shape is not a modelled constraint (`PolicyVersion` declares none), so what
/// this pins is the class rather than one spelling: a value of this form carries no
/// position, no ordering and no count, which a decimal sequence number would.
fn is_opaque_version_token(token: &str) -> bool {
    let groups: Vec<&str> = token.split('-').collect();
    groups.len() == 5
        && groups.iter().map(|group| group.len()).eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| {
            group
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        })
}

/// Assert `token` is a token of that class, naming the write it came from.
fn assert_opaque(case: &str, write: &str, token: &str) {
    assert!(
        is_opaque_version_token(token),
        "case {case:?}: {write} must answer an opaque version token, got {token:?}"
    );
    assert!(
        token.parse::<u128>().is_err(),
        "case {case:?}: {write} must not answer a decimal sequence number, got {token:?}"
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
/// exists, answering the version it minted.
async fn put(dsql: &Dsql, case: &str, identifier: &str, document: &str) -> String {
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

/// The rows span what the rule generalises over: the entry point that mints the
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

/// RULE: every policy write is stored under a version token drawn for that write —
/// an opaque per-write identifier, unique across every write this store has served,
/// and the exact string `GetClusterPolicy` reports back.
#[tokio::test]
async fn every_policy_write_is_stored_under_a_fresh_opaque_version_token() {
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

    // Every token this store minted, so uniqueness is asserted across the whole
    // store and not merely within one cluster.
    let mut issued: BTreeSet<String> = BTreeSet::new();

    for (case, identifier) in cases.iter().zip(&clusters) {
        if case.inline_first {
            let read = dsql.get_policy(identifier).await;
            assert_eq!(
                read.status, 200,
                "case {:?}: the inline policy must be readable, got {} {:?}",
                case.name, read.status, read.body
            );
            let version = read.str("policyVersion");
            assert_opaque(case.name, "the inline attach", &version);
            assert!(
                issued.insert(version.clone()),
                "case {:?}: the inline attach re-issued {version:?}, which this store \
                 had already issued",
                case.name
            );
        }

        for (round, document_round) in case.put_rounds.iter().enumerate() {
            let document = benign_document(*document_round);
            let write = format!("write #{round} (document {document_round})");
            let version = put(&dsql, case.name, identifier, &document).await;
            assert_opaque(case.name, &write, &version);
            assert!(
                issued.insert(version.clone()),
                "case {:?}: {write} re-issued {version:?}, which this store had already \
                 issued",
                case.name
            );

            // The token is the string the READ reports, beside the document it was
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
    }

    let writes: usize = cases
        .iter()
        .map(|case| usize::from(case.inline_first) + case.put_rounds.len())
        .sum();
    assert_eq!(
        issued.len(),
        writes,
        "every one of the {writes} writes must carry a token of its own, got {:?}",
        issued
    );
}

/// RULE, the unpredictability half: the token is drawn for the write rather than
/// derived from it, so nothing a caller supplies or counts determines it — two
/// clusters handed the identical document in the identical order carry different
/// tokens, and so do the identical first writes of two independent stores.
#[tokio::test]
async fn a_version_token_is_not_computed_from_the_request_or_the_writes_position() {
    // Two stores, each driven through exactly the same calls: a cluster with an
    // inline policy and a cluster the same document is put onto.
    let mut answered: Vec<(String, String)> = Vec::new();
    for store in ["the first store", "the second store"] {
        let dsql = Dsql::new();
        let inline_cluster = create(&dsql, store, Some(benign_document(0))).await;
        let put_cluster = create(&dsql, store, None).await;
        settled(&dsql, store, &inline_cluster).await;
        settled(&dsql, store, &put_cluster).await;

        answered.push((
            format!("{store}: the inline attach"),
            dsql.get_policy(&inline_cluster).await.str("policyVersion"),
        ));
        answered.push((
            format!("{store}: the put of the same document"),
            put(&dsql, store, &put_cluster, &benign_document(0)).await,
        ));
    }

    for (index, (case, token)) in answered.iter().enumerate() {
        assert_opaque(case, "the write", token);
        for (other_case, other) in answered.iter().skip(index + 1) {
            assert_ne!(
                token, other,
                "case {case:?}: must not answer the token {other_case:?} answered, got {token:?}"
            );
        }
    }
}

/// One claim a caller makes WITHOUT having read the attached version, and how it is
/// named. The values are the ones a caller could produce on its own: the ordinals of
/// a dense sequence, what the request itself carries, and near-misses of a token it
/// has seen.
struct GuessCase {
    name: &'static str,
    /// The claim, given the cluster's identifier and the attached version.
    claimed: fn(&str, &str) -> String,
}

fn guess_cases() -> Vec<GuessCase> {
    vec![
        GuessCase {
            name: "the first ordinal of a dense sequence",
            claimed: |_, _| "1".to_string(),
        },
        GuessCase {
            name: "the ordinal after it",
            claimed: |_, _| "2".to_string(),
        },
        GuessCase {
            name: "an ordinal several writes along",
            claimed: |_, _| "7".to_string(),
        },
        GuessCase {
            name: "zero",
            claimed: |_, _| "0".to_string(),
        },
        GuessCase {
            name: "the cluster's own identifier",
            claimed: |identifier, _| identifier.to_string(),
        },
        GuessCase {
            name: "the attached token with its last character changed",
            claimed: |_, attached| {
                let mut near = attached[..attached.len() - 1].to_string();
                // Any hexadecimal character the token does not end on.
                near.push(if attached.ends_with('0') { '1' } else { '0' });
                near
            },
        },
        GuessCase {
            name: "the attached token spelled in uppercase",
            claimed: |_, attached| attached.to_uppercase(),
        },
        GuessCase {
            name: "the attached token's first group alone",
            claimed: |_, attached| attached.split('-').next().unwrap_or_default().to_string(),
        },
    ]
}

/// RULE, the consequence: because the token is not a value a caller can produce, a
/// conditional write or delete naming anything but the attached token is refused and
/// changes nothing — while the token the caller DID read is accepted, which is what
/// makes `expectedPolicyVersion` the concurrency check it is documented as.
#[tokio::test]
async fn a_version_token_a_caller_has_not_read_cannot_be_claimed() {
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
            assert_opaque(case.name, "the attach", &attached);
            let claimed = (case.claimed)(identifier, &attached);
            assert_ne!(
                claimed, attached,
                "case {:?} on {entry}: the row must claim something other than the \
                 attached token",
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
            // there, under the token the caller read.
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

            // The control row: the token the caller DID read is accepted on the very
            // same call, so the refusals above are about the claim and not about the
            // member.
            let served: Value = match entry {
                "PutClusterPolicy" => dsql
                    .put_policy(
                        identifier,
                        json!({
                            "policy": benign_document(1),
                            "expectedPolicyVersion": attached.clone(),
                        }),
                    )
                    .await
                    .body,
                _ => dsql
                    .delete_policy(identifier, &format!("?expected-policy-version={attached}"))
                    .await
                    .body,
            };
            let served_version = served
                .get("policyVersion")
                .and_then(Value::as_str)
                .unwrap_or_default();
            assert!(
                !served_version.is_empty(),
                "case {:?} on {entry}: a claim naming the attached token must be served, \
                 got {served:?}",
                case.name
            );
            assert_opaque(case.name, "the conditional call", served_version);
        }
    }
}
