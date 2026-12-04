// SPDX-License-Identifier: CC0-1.0

//! The unknown-`JobId` refusal of the stored-video `Get…` family, over the wire (`awsJson1_1`,
//! `POST /` with `X-Amz-Target: RekognitionService.Get…`) through the same
//! [`MultiServiceRouter`] the production emulator mounts.
//!
//! THE RULE UNDER TEST: a `JobId` that satisfies the member's own constraints (`@length 1..64`,
//! `@pattern ^[a-zA-Z0-9-_]+$` —
//! `smithy_query(query="operation",operation="GetContentModeration,GetLabelDetection,GetFaceDetection,GetSegmentDetection,GetTextDetection")`)
//! but names no job of the asked analysis is not a member-validation failure: it passes
//! validation and is refused by the RESOURCE LOOKUP, which the model declares
//! `ResourceNotFoundException` for ("the resource specified in the request cannot be found",
//! `errorKind` client, `httpError` 400). That refusal is ONE CONSTANT sentence with no variable
//! part — nothing of the request is interpolated into it — and resolving the identifier is the
//! FIRST step of reporting a job, so neither the sentence nor the class depends on anything
//! else the request carries: the page size asked for, the cursor handed in, the sorting or the
//! aggregation requested change none of it.
//!
//! [`crate::video_job_lookup_refusal`] pins that rule across WHICH `Get…` is asked and HOW the
//! identifier fails to name a job, and OWNS the family table, the seeded emulator, the start
//! that mints a job and the refusal assertion — all of which this suite imports rather than
//! copies. What it adds is the other dimension: the REST of the request, which is what makes the
//! sentence assertable for equality by a client. The rows differ in the optional members present
//! and their values, across every form of well-formed identifier the member admits, including
//! the 64-character hex identifier the recorded exchange this suite was written from sent.
//!
//! Nothing here waits on the clock: the identifier is resolved before any status is read, so a
//! refusal is answered at the instant it is asked.

use serde_json::{json, Value};

// The router harness and the dispatch helper come from the suites that own them, and the
// stored-video family table, its seeded emulator, its start and its refusal assertion from the
// suite that owns the lookup rule itself.
use crate::face_collections::call;
use crate::video_job_lookup_refusal::{
    assert_refusal, minted_job_id, seeded, Analysis, FAMILY, NOT_FOUND_CODE,
    VIDEO_JOB_NOT_FOUND_MESSAGE,
};

/// The sentence a cursor no page of the asked analysis minted is refused with — the OTHER
/// 400-class refusal of the same operations, which the not-found sentence must not be confused
/// with.
const INVALID_PAGINATION_TOKEN_MESSAGE: &str = "Invalid pagination token";

/// The modelled class that refusal is answered as, `httpError` 400 like the not-found one
/// (`smithy_query(query="operation",operation="GetContentModeration")`).
const INVALID_TOKEN_CODE: &str = "InvalidPaginationTokenException";

/// A cursor string no page of any analysis of this service minted, used both where the job is
/// unknown (the lookup refuses first) and where the job exists (the cursor itself is refused).
const UNMINTED_CURSOR: &str = "not-a-cursor-this-service-minted";

/// The identifiers under test: every one is well-formed against `JobId`'s own `@length 1..64`
/// and `@pattern ^[a-zA-Z0-9-_]+$`, and none of them is an identifier a `Start…` of this
/// emulator minted, so each reaches the resource lookup and fails there.
fn unknown_job_ids() -> Vec<(&'static str, String)> {
    vec![
        (
            // The form the recorded exchange sent: 64 hexadecimal characters.
            "a 64-character lowercase hex identifier",
            "0123456789abcdef".repeat(4),
        ),
        (
            "a 64-character uppercase hex identifier",
            "0123456789ABCDEF".repeat(4),
        ),
        ("the shortest identifier the model admits", "j".to_string()),
        ("the longest identifier the model admits", "a".repeat(64)),
        (
            // Every character class the pattern admits, at a length the range admits.
            "an identifier spanning the whole admitted character class",
            "aZ09-_".to_string(),
        ),
    ]
}

/// The optional members a request may carry beside the `JobId`, each row one way the rest of
/// the request can differ.
///
/// `MaxResults` is `range 1..` — a lower bound and NO modelled upper bound — with "the largest
/// value you can specify is 1000. If you specify a value greater than 1000, a maximum of 1000
/// results is returned. The default value is 1000", and `NextToken` is `PaginationToken`,
/// `@length 0..255` (`smithy_query(query="operation",operation="GetContentModeration")`) — so
/// the rows cover the modelled lower bound, the documented ceiling, a value past it (which the
/// absent `@range max` admits), the empty token the length admits, a token nothing minted and
/// the longest token the length admits.
fn request_shapes() -> Vec<(&'static str, Value)> {
    vec![
        ("the JobId alone", json!({})),
        (
            "the lowest page size the range admits",
            json!({ "MaxResults": 1 }),
        ),
        (
            "the largest page size the documentation names",
            json!({ "MaxResults": 1000 }),
        ),
        (
            "a page size past the documented ceiling",
            json!({ "MaxResults": 5000 }),
        ),
        (
            "the empty cursor the length admits",
            json!({ "NextToken": "" }),
        ),
        (
            "a cursor no page of this service minted",
            json!({ "NextToken": UNMINTED_CURSOR }),
        ),
        (
            "the longest cursor the length admits",
            json!({ "NextToken": "c".repeat(255) }),
        ),
        (
            "a page size and an unminted cursor together",
            json!({ "MaxResults": 7, "NextToken": UNMINTED_CURSOR }),
        ),
    ]
}

/// The `SortBy` and `AggregateBy` values `operation` admits, as rows to add to a request.
///
/// They are modelled on `GetContentModeration` (`ContentModerationSortBy` NAME | TIMESTAMP,
/// `ContentModerationAggregateBy` TIMESTAMPS | SEGMENTS) and on `GetLabelDetection`
/// (`LabelDetectionSortBy` NAME | TIMESTAMP, `LabelDetectionAggregateBy` TIMESTAMPS | SEGMENTS),
/// and on no other member of the family
/// (`smithy_query(query="operation",operation="GetContentModeration,GetLabelDetection,GetFaceDetection,GetSegmentDetection,GetTextDetection")`
/// and `smithy_query(query="shape",shape="ContentModerationSortBy,ContentModerationAggregateBy,LabelDetectionSortBy,LabelDetectionAggregateBy")`),
/// so for the rest of the family this is empty.
fn enum_shapes(operation: &Analysis) -> Vec<(String, Value)> {
    let sorted_and_aggregated = matches!(operation.get, "GetContentModeration" | "GetLabelDetection");
    if !sorted_and_aggregated {
        return Vec::new();
    }
    let mut rows = Vec::new();
    for sort_by in ["NAME", "TIMESTAMP"] {
        rows.push((
            format!("the sorting {sort_by}"),
            json!({ "SortBy": sort_by }),
        ));
    }
    for aggregate_by in ["TIMESTAMPS", "SEGMENTS"] {
        rows.push((
            format!("the aggregation {aggregate_by}"),
            json!({ "AggregateBy": aggregate_by }),
        ));
    }
    rows.push((
        "a sorting, an aggregation, a page size and an unminted cursor together".to_string(),
        json!({
            "SortBy": "NAME",
            "AggregateBy": "SEGMENTS",
            "MaxResults": 3,
            "NextToken": UNMINTED_CURSOR,
        }),
    ));
    rows
}

/// The request a `Get…` is asked with: the `JobId` plus whatever optional members the row
/// carries.
fn request(job_id: &str, extra: &Value) -> Value {
    let mut body = json!({ "JobId": job_id });
    for (member, value) in extra.as_object().expect("the row is an object") {
        body[member.as_str()] = value.clone();
    }
    body
}

/// Every `Get…` of the stored-video family refuses a well-formed identifier that names no job of
/// its analysis with the SAME constant sentence, whatever else the request carries: the page
/// size asked for, the cursor handed in, the sorting and the aggregation requested, and the
/// identifier's own form change neither the class nor one character of the message.
#[tokio::test]
async fn an_unknown_job_id_is_refused_alike_whatever_else_the_request_carries() {
    let router = seeded().await;

    let mut answered = std::collections::BTreeSet::new();
    for operation in FAMILY {
        let mut shapes: Vec<(String, Value)> = request_shapes()
            .into_iter()
            .map(|(shape, extra)| (shape.to_string(), extra))
            .collect();
        shapes.extend(enum_shapes(operation));

        for (form, job_id) in unknown_job_ids() {
            for (shape, extra) in &shapes {
                let case = format!("{} given {form} with {shape}", operation.get);
                let reply = call(&router, operation.get, request(&job_id, extra)).await;
                assert_refusal(
                    &case,
                    &reply,
                    NOT_FOUND_CODE,
                    VIDEO_JOB_NOT_FOUND_MESSAGE,
                    &[&job_id, UNMINTED_CURSOR],
                );
                answered.insert(reply.string("Message").unwrap_or_default());
            }
        }
    }

    assert_eq!(
        answered,
        std::collections::BTreeSet::from([VIDEO_JOB_NOT_FOUND_MESSAGE.to_string()]),
        "the family answers ONE sentence for every unknown identifier, got {answered:?}"
    );
}

/// The identifier is resolved BEFORE the cursor is: the same unminted cursor that is refused as
/// an invalid pagination token on a job this service started is answered as the not-found
/// sentence when the identifier names no job — so the two 400-class conditions of one operation
/// are told apart by the message the emulator actually answers, and the not-found sentence is no
/// catch-all for them.
#[tokio::test]
async fn the_job_is_resolved_before_the_cursor_so_the_two_refusals_stay_distinct() {
    let router = seeded().await;

    // The sorting and the aggregation a request may also carry must change neither refusal, so
    // where the operation models them the row sends them too.
    let mut by_condition: std::collections::BTreeMap<&str, std::collections::BTreeSet<String>> =
        std::collections::BTreeMap::new();
    for operation in FAMILY {
        let own_job = minted_job_id(&router, operation).await;
        let mut carried = json!({ "NextToken": UNMINTED_CURSOR });
        if matches!(operation.get, "GetContentModeration" | "GetLabelDetection") {
            carried["SortBy"] = json!("NAME");
            carried["AggregateBy"] = json!("SEGMENTS");
        }

        // The job this analysis DID start resolves, so the unminted cursor is what is left to
        // refuse: the OTHER modelled 400 of the same operation.
        let reply = call(&router, operation.get, request(&own_job, &carried)).await;
        assert_refusal(
            &format!("{} given its own job and an unminted cursor", operation.get),
            &reply,
            INVALID_TOKEN_CODE,
            INVALID_PAGINATION_TOKEN_MESSAGE,
            &[&own_job, UNMINTED_CURSOR],
        );
        by_condition
            .entry("an unminted cursor on a job that resolves")
            .or_default()
            .insert(reply.string("Message").unwrap_or_default());

        // The same request against an identifier naming no job is refused at the lookup instead,
        // with the family's own sentence — the cursor is never reached. A near miss of the real
        // identifier: its last character changed, so it stays within the member's own
        // `@length 1..64` and reaches the lookup rather than the validator.
        let unknown = format!("{}Z", &own_job[..own_job.len() - 1]);
        let reply = call(&router, operation.get, request(&unknown, &carried)).await;
        assert_refusal(
            &format!(
                "{} given an unknown job and the same unminted cursor",
                operation.get
            ),
            &reply,
            NOT_FOUND_CODE,
            VIDEO_JOB_NOT_FOUND_MESSAGE,
            &[&unknown, UNMINTED_CURSOR],
        );
        by_condition
            .entry("the same cursor on a job that does not resolve")
            .or_default()
            .insert(reply.string("Message").unwrap_or_default());

        // Reading the job back without a cursor still works, so neither refusal above consumed
        // or moved anything: a refused read leaves the job exactly as it was.
        let reply = call(&router, operation.get, json!({ "JobId": own_job })).await;
        assert_eq!(
            reply.status, 200,
            "case {:?}: the job this analysis started is still reported, got {} with {:?}",
            operation.get, reply.status, reply.body
        );
        assert_eq!(
            reply.string("JobId").as_deref(),
            Some(own_job.as_str()),
            "case {:?}: the report names the job that was asked for, got {:?}",
            operation.get,
            reply.body
        );
    }

    // Each condition answered ONE sentence across the whole family, and the two sentences the
    // emulator answered are different text — which is what lets a client branching on the
    // message tell the conditions apart at all.
    let answered: Vec<std::collections::BTreeSet<String>> = by_condition.values().cloned().collect();
    for (condition, sentences) in &by_condition {
        assert_eq!(
            sentences.len(),
            1,
            "condition {condition:?} must answer one sentence for the whole family, \
             got {sentences:?}"
        );
    }
    assert_eq!(
        answered.len(),
        2,
        "both 400-class conditions must have been exercised, got {by_condition:?}"
    );
    assert_ne!(
        answered[0], answered[1],
        "the two conditions must be distinguishable by the message answered, got {by_condition:?}"
    );
}
