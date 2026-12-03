// SPDX-License-Identifier: CC0-1.0

//! The SHAPE of the two members every CodeCommit answer carrying a comment or a
//! date is read through: the instants it reports and the caller's own reactions on
//! a comment, driven as awsJson1_1 requests through the router that serves the real
//! emulator.
//!
//! Two rules are under test.
//!
//! 1. Every instant a response reports is reported at MILLISECOND resolution. The
//!    protocol carries a timestamp as epoch seconds and every client reads it into a
//!    millisecond-resolution date type, so a value with finer digits is precision
//!    the service does not have and the client cannot round-trip. One encoder
//!    (`state::to_date_time`) answers every date member of every operation, so the
//!    rows below span the record kinds that carry one — a repository, a pull
//!    request, a comment — read back through each operation that reports them.
//!
//! 2. Every comment a response carries reports `callerReactions`, EMPTY where the
//!    asking principal holds no reaction on it, the same reading as the
//!    `reactionCounts` map beside it. The rows span the comment kinds (a comment on
//!    a comparison, a reply, a comment on a pull request), the operations that
//!    report one (the three posts, the edit, the per-comment read and the two
//!    listings) and two principals, one holding a reaction and one holding none.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use service_com_amazonaws_codecommit_codecommit_20150413::state::{
    to_date_time, ComAmazonawsCodecommitCodecommit20150413State as CodeCommitState,
};

use crate::comment_lifecycle::{fixture, Fixture, OTHER_ACCESS_KEY_ID, PATH};
use crate::pull_request_comments::pull_request_on;
use crate::repository_lifecycle::{ok, string_at};
use crate::wire::{fresh_client_request_token, ok_as, DEFAULT_ACCESS_KEY_ID};

/// How many nanoseconds one reported millisecond holds.
const NANOS_PER_MILLISECOND: u32 = 1_000_000;

/// The sub-second parts a row drives a reported instant with. They differ along
/// what the resolution rule generalises over: the second itself, a sub-millisecond
/// remainder below and above the half millisecond (so truncating is told from
/// rounding), a whole millisecond, a long fractional tail, and the last nanosecond
/// of the second.
fn subsecond_nanos() -> Vec<(&'static str, u32)> {
    vec![
        ("on the second", 0),
        ("one nanosecond in", 1),
        ("one nanosecond short of a millisecond", 999_999),
        ("exactly one millisecond", NANOS_PER_MILLISECOND),
        ("half past a millisecond", 1_500_000),
        ("a long fractional tail", 123_456_789),
        ("half a second", 500_000_000),
        ("one nanosecond short of the next second", 999_999_999),
    ]
}

/// A second far enough from the epoch that a reported value has as many
/// significant digits as a present-day instant.
const SECONDS_SINCE_EPOCH: u64 = 1_700_000_000;

#[test]
fn the_one_instant_encoder_reports_an_instant_truncated_to_the_millisecond() {
    for (case, nanos) in subsecond_nanos() {
        let instant = UNIX_EPOCH + Duration::new(SECONDS_SINCE_EPOCH, nanos);
        let reported = to_date_time(instant);
        let expected_millis =
            i64::from(nanos / NANOS_PER_MILLISECOND) + (SECONDS_SINCE_EPOCH as i64) * 1_000;
        assert_eq!(
            reported.to_millis().ok(),
            Some(expected_millis),
            "case {case:?}: expected {expected_millis} ms since the epoch, got {reported:?}"
        );
        // Truncated, never rounded: a reported instant is at or before the one it
        // records, and never further back than the resolution it is reported at.
        let truncated = UNIX_EPOCH + Duration::from_millis(expected_millis as u64);
        assert!(
            truncated <= instant && instant.duration_since(truncated).unwrap() < Duration::from_millis(1),
            "case {case:?}: expected the reported instant inside the millisecond of {instant:?}, \
             got {truncated:?}"
        );
    }
}

/// How many fractional digits the wire text of a reported number carries.
fn fractional_digits(reported: &Value) -> usize {
    let text = reported.to_string();
    text.split_once('.')
        .map_or(0, |(_, fraction)| fraction.trim_end_matches('0').len())
}

/// Every instant `payload` reports, by the member path it sits at: a modelled date
/// member is named `…Date` throughout this service
/// (`smithy_query(query="shape",shape="Comment,PullRequest,RepositoryMetadata,ApprovalRuleTemplate")`
/// — `creationDate`, `lastModifiedDate`, `lastActivityDate`, `eventDate`).
fn reported_instants(payload: &Value, path: &str, found: &mut Vec<(String, Value)>) {
    match payload {
        Value::Object(members) => {
            for (member, value) in members {
                let child = format!("{path}/{member}");
                if value.is_number() && member.ends_with("Date") {
                    found.push((child, value.clone()));
                } else {
                    reported_instants(value, &child, found);
                }
            }
        }
        Value::Array(entries) => {
            for (index, entry) in entries.iter().enumerate() {
                reported_instants(entry, &format!("{path}/{index}"), found);
            }
        }
        _ => {}
    }
}

/// Every answer of this service that carries an instant, labelled by the operation
/// that gave it: the writes that mint a dated record and the reads that report one.
async fn dated_answers(fixture: &Fixture) -> Vec<(String, Value)> {
    let mut answers: Vec<(String, Value)> = Vec::new();

    answers.push((
        "CreateRepository".to_string(),
        ok(
            &fixture.router,
            "CreateRepository",
            &json!({ "repositoryName": "instant-shape-second-repository" }),
        )
        .await,
    ));
    answers.push((
        "GetRepository".to_string(),
        ok(
            &fixture.router,
            "GetRepository",
            &json!({ "repositoryName": fixture.repository }),
        )
        .await,
    ));

    let posted = ok(
        &fixture.router,
        "PostCommentForComparedCommit",
        &json!({
            "repositoryName": fixture.repository,
            "beforeCommitId": fixture.before_commit,
            "afterCommitId": fixture.after_commit,
            "content": "an instant-carrying comment",
            "location": { "filePath": PATH, "filePosition": 1, "relativeFileVersion": "AFTER" },
            "clientRequestToken": fresh_client_request_token(),
        }),
    )
    .await;
    let comment_id = string_at(&posted, "/comment/commentId");
    answers.push(("PostCommentForComparedCommit".to_string(), posted));

    answers.push((
        "PostCommentReply".to_string(),
        ok(
            &fixture.router,
            "PostCommentReply",
            &json!({
                "inReplyTo": comment_id,
                "content": "a reply carrying its own instants",
                "clientRequestToken": fresh_client_request_token(),
            }),
        )
        .await,
    ));
    answers.push((
        "GetComment".to_string(),
        ok(
            &fixture.router,
            "GetComment",
            &json!({ "commentId": comment_id }),
        )
        .await,
    ));
    answers.push((
        "UpdateComment".to_string(),
        ok(
            &fixture.router,
            "UpdateComment",
            &json!({ "commentId": comment_id, "content": "edited, so the modification moved" }),
        )
        .await,
    ));
    answers.push((
        "GetCommentsForComparedCommit".to_string(),
        ok(
            &fixture.router,
            "GetCommentsForComparedCommit",
            &json!({
                "repositoryName": fixture.repository,
                "beforeCommitId": fixture.before_commit,
                "afterCommitId": fixture.after_commit,
            }),
        )
        .await,
    ));

    let pull_request = pull_request_on(&fixture.router, "instant-shape-pull-request").await;
    answers.push((
        "GetPullRequest".to_string(),
        ok(
            &fixture.router,
            "GetPullRequest",
            &json!({ "pullRequestId": pull_request.pull_request_id }),
        )
        .await,
    ));
    answers.push((
        "DescribePullRequestEvents".to_string(),
        ok(
            &fixture.router,
            "DescribePullRequestEvents",
            &json!({ "pullRequestId": pull_request.pull_request_id }),
        )
        .await,
    ));
    answers.push((
        "PostCommentForPullRequest".to_string(),
        ok(
            &fixture.router,
            "PostCommentForPullRequest",
            &json!({
                "pullRequestId": pull_request.pull_request_id,
                "repositoryName": pull_request.repository,
                "beforeCommitId": pull_request.before_commit,
                "afterCommitId": pull_request.after_commit,
                "content": "a comment on the pull request",
                "clientRequestToken": fresh_client_request_token(),
            }),
        )
        .await,
    ));
    answers.push((
        "GetCommentsForPullRequest".to_string(),
        ok(
            &fixture.router,
            "GetCommentsForPullRequest",
            &json!({ "pullRequestId": pull_request.pull_request_id }),
        )
        .await,
    ));

    answers
}

#[tokio::test]
async fn every_instant_an_answer_reports_carries_at_most_millisecond_resolution() {
    let fixture = fixture("instant-shape-repository").await;

    for (operation, payload) in dated_answers(&fixture).await {
        let mut found: Vec<(String, Value)> = Vec::new();
        reported_instants(&payload, "", &mut found);
        assert!(
            !found.is_empty(),
            "case {operation:?}: this answer is read for the instants it carries, and it carried \
             none: {payload}"
        );
        for (member, reported) in found {
            assert!(
                fractional_digits(&reported) <= 3,
                "case {operation:?} at {member}: expected at most millisecond resolution, got \
                 {reported}"
            );
        }
    }
}

/// Put every instant the store holds at `instant`, so what each read below reports
/// is a value this test chose rather than whatever resolution the host clock has.
fn stamp_every_record(engine: &engine::InMemoryEngine, instant: SystemTime) {
    let state = engine.state::<CodeCommitState>();
    let mut store = state.lock();
    for repository in store.repositories.values_mut() {
        repository.creation_date = instant;
        repository.last_modified_date = instant;
        for comment in repository.comments.values_mut() {
            comment.creation_date = instant;
            comment.last_modified_date = instant;
        }
        for pull_request in repository.pull_requests.values_mut() {
            pull_request.creation_date = instant;
            pull_request.last_activity_date = instant;
        }
    }
}

#[tokio::test]
async fn a_stored_instant_is_reported_truncated_to_the_millisecond_on_every_read_path() {
    let fixture = fixture("stored-instant-repository").await;
    let posted = ok(
        &fixture.router,
        "PostCommentForComparedCommit",
        &json!({
            "repositoryName": fixture.repository,
            "beforeCommitId": fixture.before_commit,
            "afterCommitId": fixture.after_commit,
            "content": "a comment whose instants this test chose",
            "clientRequestToken": fresh_client_request_token(),
        }),
    )
    .await;
    let comment_id = string_at(&posted, "/comment/commentId");
    let pull_request = pull_request_on(&fixture.router, "stored-instant-pull-request").await;
    ok(
        &fixture.router,
        "PostCommentForPullRequest",
        &json!({
            "pullRequestId": pull_request.pull_request_id,
            "repositoryName": pull_request.repository,
            "beforeCommitId": pull_request.before_commit,
            "afterCommitId": pull_request.after_commit,
            "content": "a pull request comment whose instants this test chose",
            "clientRequestToken": fresh_client_request_token(),
        }),
    )
    .await;

    for (case, nanos) in subsecond_nanos() {
        stamp_every_record(
            &fixture.engine,
            UNIX_EPOCH + Duration::new(SECONDS_SINCE_EPOCH, nanos),
        );
        let expected_millis =
            (SECONDS_SINCE_EPOCH as i64) * 1_000 + i64::from(nanos / NANOS_PER_MILLISECOND);

        // One stored instant, read back through every operation that reports one of
        // the three record kinds that hold it.
        let reads: Vec<(&str, Value)> = vec![
            (
                "GetComment",
                ok(
                    &fixture.router,
                    "GetComment",
                    &json!({ "commentId": comment_id }),
                )
                .await,
            ),
            (
                "GetCommentsForComparedCommit",
                ok(
                    &fixture.router,
                    "GetCommentsForComparedCommit",
                    &json!({
                        "repositoryName": fixture.repository,
                        "beforeCommitId": fixture.before_commit,
                        "afterCommitId": fixture.after_commit,
                    }),
                )
                .await,
            ),
            (
                "GetCommentsForPullRequest",
                ok(
                    &fixture.router,
                    "GetCommentsForPullRequest",
                    &json!({ "pullRequestId": pull_request.pull_request_id }),
                )
                .await,
            ),
            (
                "GetPullRequest",
                ok(
                    &fixture.router,
                    "GetPullRequest",
                    &json!({ "pullRequestId": pull_request.pull_request_id }),
                )
                .await,
            ),
            (
                "GetRepository",
                ok(
                    &fixture.router,
                    "GetRepository",
                    &json!({ "repositoryName": fixture.repository }),
                )
                .await,
            ),
        ];

        for (operation, payload) in reads {
            let mut found: Vec<(String, Value)> = Vec::new();
            reported_instants(&payload, "", &mut found);
            assert!(
                !found.is_empty(),
                "case {case:?} on {operation}: expected the stored instants to be reported, got \
                 {payload}"
            );
            for (member, reported) in found {
                let millis = reported
                    .as_f64()
                    .map(|seconds| (seconds * 1_000.0).round() as i64)
                    .unwrap_or_else(|| panic!("case {case:?} at {member}: {reported} is no instant"));
                assert_eq!(
                    millis, expected_millis,
                    "case {case:?} on {operation} at {member}: expected the stored instant \
                     truncated to {expected_millis} ms, got {reported}"
                );
                assert!(
                    fractional_digits(&reported) <= 3,
                    "case {case:?} on {operation} at {member}: expected at most millisecond \
                     resolution, got {reported}"
                );
            }
        }
    }
}

/// One row of the comment table: a comment of the fixture, and how it was posted.
struct CommentCase {
    label: &'static str,
    comment_id: String,
    /// The answer of the call that POSTED it, which carries the comment too.
    posted: Value,
}

/// The `callerReactions` of every comment `payload` carries, by the member path it
/// sits at — `None` for a comment that carries no such member at all, which is what
/// this suite's rule forbids.
fn reported_caller_reactions(payload: &Value, path: &str, found: &mut Vec<(String, Option<Value>)>) {
    match payload {
        Value::Object(members) => {
            // A comment is the object carrying a `commentId` and the reaction counts
            // beside it.
            if members.contains_key("commentId") && members.contains_key("reactionCounts") {
                found.push((path.to_string(), members.get("callerReactions").cloned()));
            }
            for (member, value) in members {
                reported_caller_reactions(value, &format!("{path}/{member}"), found);
            }
        }
        Value::Array(entries) => {
            for (index, entry) in entries.iter().enumerate() {
                reported_caller_reactions(entry, &format!("{path}/{index}"), found);
            }
        }
        _ => {}
    }
}

/// Assert that every comment `payload` carries reports `expected` as the asking
/// principal's own reactions.
fn assert_caller_reactions(case: &str, operation: &str, payload: &Value, expected: &Value) {
    let mut found: Vec<(String, Option<Value>)> = Vec::new();
    reported_caller_reactions(payload, "", &mut found);
    assert!(
        !found.is_empty(),
        "case {case:?} on {operation}: expected the answer to carry a comment, got {payload}"
    );
    for (member, reactions) in found {
        assert_eq!(
            reactions.as_ref(),
            Some(expected),
            "case {case:?} on {operation} at {member}: expected callerReactions {expected}, got \
             {reactions:?} in {payload}"
        );
    }
}

#[tokio::test]
async fn every_comment_an_answer_carries_reports_the_askers_reactions_empty_where_it_holds_none() {
    let fixture = fixture("caller-reactions-repository").await;
    let empty = json!([]);

    // A comment on the comparison, a reply inside its thread, and a comment on a
    // pull request: the three ways a comment is posted, each read back below.
    let on_comparison = ok(
        &fixture.router,
        "PostCommentForComparedCommit",
        &json!({
            "repositoryName": fixture.repository,
            "beforeCommitId": fixture.before_commit,
            "afterCommitId": fixture.after_commit,
            "content": "the root of a thread",
            "location": { "filePath": PATH, "filePosition": 1, "relativeFileVersion": "AFTER" },
            "clientRequestToken": fresh_client_request_token(),
        }),
    )
    .await;
    let root_id = string_at(&on_comparison, "/comment/commentId");
    let replied = ok(
        &fixture.router,
        "PostCommentReply",
        &json!({
            "inReplyTo": root_id,
            "content": "a reply in that thread",
            "clientRequestToken": fresh_client_request_token(),
        }),
    )
    .await;
    let pull_request = pull_request_on(&fixture.router, "caller-reactions-pull-request").await;
    let on_pull_request = ok(
        &fixture.router,
        "PostCommentForPullRequest",
        &json!({
            "pullRequestId": pull_request.pull_request_id,
            "repositoryName": pull_request.repository,
            "beforeCommitId": pull_request.before_commit,
            "afterCommitId": pull_request.after_commit,
            "content": "a comment on the pull request",
            "clientRequestToken": fresh_client_request_token(),
        }),
    )
    .await;

    let cases = vec![
        CommentCase {
            label: "posted on the comparison",
            comment_id: root_id.clone(),
            posted: on_comparison,
        },
        CommentCase {
            label: "posted as a reply",
            comment_id: string_at(&replied, "/comment/commentId"),
            posted: replied.clone(),
        },
        CommentCase {
            label: "posted on the pull request",
            comment_id: string_at(&on_pull_request, "/comment/commentId"),
            posted: on_pull_request.clone(),
        },
    ];

    // A comment nobody has reacted to: every answer that carries it reports the
    // empty list, on the post itself, on the edit and on the per-comment read.
    for case in &cases {
        assert_caller_reactions(case.label, "the posting call", &case.posted, &empty);
        for (operation, body) in [
            ("GetComment", json!({ "commentId": case.comment_id })),
            (
                "UpdateComment",
                json!({ "commentId": case.comment_id, "content": "edited content" }),
            ),
        ] {
            let payload = ok(&fixture.router, operation, &body).await;
            assert_caller_reactions(case.label, operation, &payload, &empty);
        }
    }

    // The two listings, for a principal holding no reaction on any of the comments
    // they report.
    for (operation, body) in [
        (
            "GetCommentsForComparedCommit",
            json!({
                "repositoryName": fixture.repository,
                "beforeCommitId": fixture.before_commit,
                "afterCommitId": fixture.after_commit,
            }),
        ),
        (
            "GetCommentsForPullRequest",
            json!({ "pullRequestId": pull_request.pull_request_id }),
        ),
    ] {
        let payload = ok_as(
            &fixture.router,
            OTHER_ACCESS_KEY_ID,
            operation,
            &body,
        )
        .await;
        assert_caller_reactions("no reaction of the asker's own", operation, &payload, &empty);
    }

    // One principal reacts to every comment: that principal now reads its own
    // reaction back, while the other still reads the empty list — the member is
    // reported either way.
    for case in &cases {
        ok(
            &fixture.router,
            "PutCommentReaction",
            &json!({ "commentId": case.comment_id, "reactionValue": ":thumbsup:" }),
        )
        .await;
    }
    for (access_key_id, expected) in [
        (DEFAULT_ACCESS_KEY_ID, json!(["THUMBSUP"])),
        (OTHER_ACCESS_KEY_ID, empty.clone()),
    ] {
        for case in &cases {
            let payload = ok_as(
                &fixture.router,
                access_key_id,
                "GetComment",
                &json!({ "commentId": case.comment_id }),
            )
            .await;
            assert_caller_reactions(case.label, access_key_id, &payload, &expected);
        }
        for (operation, body) in [
            (
                "GetCommentsForComparedCommit",
                json!({
                    "repositoryName": fixture.repository,
                    "beforeCommitId": fixture.before_commit,
                    "afterCommitId": fixture.after_commit,
                }),
            ),
            (
                "GetCommentsForPullRequest",
                json!({ "pullRequestId": pull_request.pull_request_id }),
            ),
        ] {
            let payload = ok_as(&fixture.router, access_key_id, operation, &body).await;
            assert_caller_reactions(access_key_id, operation, &payload, &expected);
        }
    }
}
