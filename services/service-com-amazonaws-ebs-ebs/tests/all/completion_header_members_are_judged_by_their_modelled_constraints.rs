// SPDX-License-Identifier: CC0-1.0

//! How `CompleteSnapshot` refuses a header member whose value violates nothing but the
//! constraints its model declares.
//!
//! RULE: a value of a `CompleteSnapshot` header member that breaks only a modelled
//! constraint of the shape the member targets — its `@length`, its `@pattern`, its `@range`
//! or, where that shape is an enum, the value set the enum declares — is refused as the
//! request boundary refuses it: HTTP 400 `ValidationException` whose `Message` is the
//! framework's constraint report (a clause per rejected value, naming the member
//! lower-camelled and the requirement it failed) and which carries NO `Reason` at all. A
//! `ValidationExceptionReason` classifies what a value MEANS to the service — an aggregate
//! that does not describe the snapshot's content, an id that resolves to nothing — and a
//! member the model itself rejects has nothing further to classify.
//!
//! Why it matters: a client branches on the presence of `Reason` and on that sentence. A
//! refusal worded by the service itself, or one carrying a reason for a plain constraint
//! violation, sends such a client down a different path for the very same request —
//! including for `ChecksumAlgorithm`, whose one enum value is part of the member's modelled
//! form here rather than a set this operation words a sentence about.
//!
//! Rows differ along what the rule generalises over: which member carries the rejected
//! value, which modelled constraint it breaks (a pattern, a length maximum, a range
//! minimum, an enum value set), how far outside it is, how many members and how many
//! constraints are broken at once, and — for the enum members — which admitted-looking
//! value was asked for.
//!
//! The controls at the end prove every refusal above touched nothing: the same snapshot
//! still takes the completion with each member inside its form, reports the status it was
//! in when that completion arrived, and reads back sealed through a later call.

use smithy_server_runtime::MultiServiceRouter;

// The clause, the envelope they travel in and the ceiling on how much of a rejected value
// a clause echoes are the ones `response_bodies_and_refusals` states for every constraint
// report of this service: one encoding per test binary, so no two suites can disagree about
// what the report looks like.
use crate::response_bodies_and_refusals::{
    assert_constraint_refusal, clause, constraint_report, echoed, enum_requirement,
    max_length_requirement, min_value_requirement, pattern_requirement, CHANGED_BLOCKS_COUNT_MIN,
    CHECKSUM_PATTERN, MAX_ECHOED_VALUE, SUPPORTED_ALGORITHM,
};
use crate::snapshot_block_loop::{complete_snapshot, member, router, send, start_snapshot, Reply};

/// The modelled `@length` maximum of `com.amazonaws.ebs#Checksum`
/// (`smithy_query(query="shape",shape="com.amazonaws.ebs#Checksum")`: `@length` 0..64 with
/// the pattern the shared helper states).
const CHECKSUM_MAX_LENGTH: usize = 64;

/// The modelled form of `com.amazonaws.ebs#ChecksumAlgorithm` and
/// `com.amazonaws.ebs#ChecksumAggregationMethod`
/// (`smithy_query(query="shape",shape="com.amazonaws.ebs#ChecksumAlgorithm")` and the same
/// query for the aggregation method: both `@length` 0..32 with this `@pattern`).
const ALGORITHM_PATTERN: &str = "^[A-Za-z0-9]+$";
const ALGORITHM_MAX_LENGTH: usize = 32;

/// The one aggregation method the modelled `ChecksumAggregationMethod` enum declares
/// (same query, member values).
const SUPPORTED_AGGREGATION_METHOD: &str = "LINEAR";

/// `CompleteSnapshot` with every header member this operation judges set to whatever the
/// row carries; an optional header a row leaves `None` is not sent at all.
async fn complete_with_headers(
    router: &MultiServiceRouter,
    snapshot_id: &str,
    changed_blocks_count: i32,
    checksum_value: Option<&str>,
    algorithm: Option<&str>,
    aggregation_method: Option<&str>,
) -> Reply {
    let mut headers = vec![(
        "x-amz-ChangedBlocksCount",
        changed_blocks_count.to_string(),
    )];
    if let Some(value) = checksum_value {
        headers.push(("x-amz-Checksum", value.to_string()));
    }
    if let Some(value) = algorithm {
        headers.push(("x-amz-Checksum-Algorithm", value.to_string()));
    }
    if let Some(value) = aggregation_method {
        headers.push(("x-amz-Checksum-Aggregation-Method", value.to_string()));
    }
    send(
        router,
        "POST",
        &format!("/snapshots/completion/{snapshot_id}"),
        &headers,
        Vec::new(),
    )
    .await
}

/// One row of the table: the request the case sends, and the clauses the report must state,
/// in the order the input shape declares its members.
struct Row {
    case: String,
    changed_blocks_count: i32,
    checksum: Option<String>,
    algorithm: Option<String>,
    aggregation_method: Option<String>,
    clauses: Vec<String>,
}

/// A pending snapshot of one GiB, which can be completed.
async fn pending_snapshot(router: &MultiServiceRouter) -> String {
    let started = start_snapshot(router, &serde_json::json!({ "VolumeSize": 1 })).await;
    assert_eq!(
        started.status, 201,
        "the fixture snapshot must start, got {} with body {}",
        started.status,
        String::from_utf8_lossy(&started.body)
    );
    member(&started, "SnapshotId")
}

/// The clause a value outside the one value `ChecksumAlgorithm`'s enum declares earns.
fn algorithm_enum_clause(value: &str) -> String {
    clause(
        &echoed(value),
        "checksumAlgorithm",
        &enum_requirement(&[SUPPORTED_ALGORITHM]),
    )
}

/// The clause a value outside the one value `ChecksumAggregationMethod`'s enum declares
/// earns.
fn method_enum_clause(value: &str) -> String {
    clause(
        &echoed(value),
        "checksumAggregationMethod",
        &enum_requirement(&[SUPPORTED_AGGREGATION_METHOD]),
    )
}

#[tokio::test]
async fn a_modelled_form_violation_is_reported_by_the_constraint_walk_alone() {
    let router = router();
    let snapshot_id = pending_snapshot(&router).await;

    let over_long_algorithm = "A".repeat(ALGORITHM_MAX_LENGTH + 1);
    let far_past_algorithm = "A".repeat(MAX_ECHOED_VALUE + 17);
    let over_long_checksum = "A".repeat(CHECKSUM_MAX_LENGTH + 1);
    let malformed_checksum = "not*a*checksum";

    let rows: Vec<Row> = vec![
        // The enum members: a value the length and the pattern admit, outside the one value
        // the enum declares. Each is refused by that modelled constraint, not by a sentence
        // the operation words.
        Row {
            case: "a ChecksumAlgorithm outside the one value its enum declares".to_string(),
            changed_blocks_count: 1,
            checksum: None,
            algorithm: Some("SHA1".to_string()),
            aggregation_method: Some(SUPPORTED_AGGREGATION_METHOD.to_string()),
            clauses: vec![algorithm_enum_clause("SHA1")],
        },
        Row {
            case: "a ChecksumAlgorithm differing from the admitted value only in case"
                .to_string(),
            changed_blocks_count: 0,
            checksum: None,
            algorithm: Some("sha256".to_string()),
            aggregation_method: None,
            clauses: vec![algorithm_enum_clause("sha256")],
        },
        Row {
            case: "a digit-only ChecksumAlgorithm".to_string(),
            changed_blocks_count: 0,
            checksum: None,
            algorithm: Some("0".to_string()),
            aggregation_method: None,
            clauses: vec![algorithm_enum_clause("0")],
        },
        Row {
            case: "a ChecksumAlgorithm at the modelled maximum length".to_string(),
            changed_blocks_count: 0,
            checksum: None,
            algorithm: Some("A".repeat(ALGORITHM_MAX_LENGTH)),
            aggregation_method: None,
            clauses: vec![algorithm_enum_clause(&"A".repeat(ALGORITHM_MAX_LENGTH))],
        },
        Row {
            case: "a ChecksumAggregationMethod outside the one value its enum declares"
                .to_string(),
            changed_blocks_count: 1,
            checksum: None,
            algorithm: Some(SUPPORTED_ALGORITHM.to_string()),
            aggregation_method: Some("TREE".to_string()),
            clauses: vec![method_enum_clause("TREE")],
        },
        Row {
            case: "a ChecksumAggregationMethod differing from the admitted value only in case"
                .to_string(),
            changed_blocks_count: 0,
            checksum: None,
            algorithm: None,
            aggregation_method: Some("linear".to_string()),
            clauses: vec![method_enum_clause("linear")],
        },
        // The same members outside their pattern or length: the form clause comes first and
        // the enum clause follows, since a value the form rejects is outside the set too.
        Row {
            case: "a ChecksumAlgorithm outside the modelled pattern".to_string(),
            changed_blocks_count: 0,
            checksum: None,
            algorithm: Some("SHA-256".to_string()),
            aggregation_method: None,
            clauses: vec![
                clause(
                    "SHA-256",
                    "checksumAlgorithm",
                    &pattern_requirement(ALGORITHM_PATTERN),
                ),
                algorithm_enum_clause("SHA-256"),
            ],
        },
        Row {
            case: "a ChecksumAlgorithm one character past the modelled maximum length"
                .to_string(),
            changed_blocks_count: 0,
            checksum: None,
            algorithm: Some(over_long_algorithm.clone()),
            aggregation_method: None,
            clauses: vec![
                clause(
                    &over_long_algorithm,
                    "checksumAlgorithm",
                    &max_length_requirement(ALGORITHM_MAX_LENGTH),
                ),
                algorithm_enum_clause(&over_long_algorithm),
            ],
        },
        Row {
            case: "a ChecksumAlgorithm past the ceiling a clause echoes".to_string(),
            changed_blocks_count: 0,
            checksum: None,
            algorithm: Some(far_past_algorithm.clone()),
            aggregation_method: None,
            clauses: vec![
                clause(
                    &echoed(&far_past_algorithm),
                    "checksumAlgorithm",
                    &max_length_requirement(ALGORITHM_MAX_LENGTH),
                ),
                algorithm_enum_clause(&far_past_algorithm),
            ],
        },
        // The members whose modelled form is a pattern, a length or a range with no enum
        // behind it: the same envelope, so the rule is about the class and not about one
        // member.
        Row {
            case: "a Checksum outside the modelled pattern".to_string(),
            changed_blocks_count: 0,
            checksum: Some(malformed_checksum.to_string()),
            algorithm: None,
            aggregation_method: None,
            clauses: vec![clause(
                malformed_checksum,
                "checksum",
                &pattern_requirement(CHECKSUM_PATTERN),
            )],
        },
        Row {
            case: "a Checksum one character past the modelled maximum length".to_string(),
            changed_blocks_count: 0,
            checksum: Some(over_long_checksum.clone()),
            algorithm: None,
            aggregation_method: None,
            clauses: vec![clause(
                &over_long_checksum,
                "checksum",
                &max_length_requirement(CHECKSUM_MAX_LENGTH),
            )],
        },
        Row {
            case: "a ChangedBlocksCount one below the modelled minimum".to_string(),
            changed_blocks_count: -1,
            checksum: None,
            algorithm: None,
            aggregation_method: None,
            clauses: vec![clause(
                "-1",
                "changedBlocksCount",
                &min_value_requirement(CHANGED_BLOCKS_COUNT_MIN),
            )],
        },
        // And several members at once, reported in the ONE envelope the boundary would have
        // used, in the order the input shape declares them.
        Row {
            case: "every judged member outside its modelled form at once".to_string(),
            changed_blocks_count: -2,
            checksum: Some(malformed_checksum.to_string()),
            algorithm: Some("SHA1".to_string()),
            aggregation_method: Some("TREE".to_string()),
            clauses: vec![
                clause(
                    "-2",
                    "changedBlocksCount",
                    &min_value_requirement(CHANGED_BLOCKS_COUNT_MIN),
                ),
                clause(
                    malformed_checksum,
                    "checksum",
                    &pattern_requirement(CHECKSUM_PATTERN),
                ),
                algorithm_enum_clause("SHA1"),
                method_enum_clause("TREE"),
            ],
        },
    ];

    for row in &rows {
        let reply = complete_with_headers(
            &router,
            &snapshot_id,
            row.changed_blocks_count,
            row.checksum.as_deref(),
            row.algorithm.as_deref(),
            row.aggregation_method.as_deref(),
        )
        .await;
        assert_constraint_refusal(&row.case, &reply, &constraint_report(&row.clauses));
        // Not the framework's synthetic envelope either, whose only member is a lowercase
        // `message`: the report travels in the shape this operation models.
        assert!(
            member(&reply, "message").is_empty(),
            "case {:?}: the report must travel in the modelled shape, got {}",
            row.case,
            reply.json()
        );
        // And nothing of the service's own wording about which algorithms it supports: this
        // member's admitted set is part of its modelled form here.
        let message = member(&reply, "Message");
        assert!(
            !message.contains("Unsupported Checksum Algorithm"),
            "case {:?}: a modelled-form violation must be reported by the constraint walk, \
             got {message:?}",
            row.case
        );
    }

    // The controls. The snapshot none of the refusals touched is still pending, so it takes
    // the completion with every judged member inside its modelled form...
    let accepted = complete_with_headers(
        &router,
        &snapshot_id,
        0,
        None,
        Some(SUPPORTED_ALGORITHM),
        Some(SUPPORTED_AGGREGATION_METHOD),
    )
    .await;
    assert_eq!(
        accepted.status, 202,
        "case \"every judged member inside its modelled form\": CompleteSnapshot must answer \
         202, got {} with body {}",
        accepted.status,
        String::from_utf8_lossy(&accepted.body)
    );
    assert_eq!(
        member(&accepted, "Status"),
        "pending",
        "case \"every judged member inside its modelled form\": the 202 must report the status \
         the snapshot was in when the completion arrived, got {}",
        accepted.json()
    );

    // ...and the seal that completion applied is what a later call reads back, so the
    // refusals above really did leave the record alone.
    let repeated = complete_snapshot(&router, &snapshot_id, 0).await;
    assert_eq!(
        member(&repeated, "Status"),
        "completed",
        "case \"the snapshot read back after it was sealed\": the stored snapshot must read \
         back completed, got {}",
        repeated.json()
    );
}
