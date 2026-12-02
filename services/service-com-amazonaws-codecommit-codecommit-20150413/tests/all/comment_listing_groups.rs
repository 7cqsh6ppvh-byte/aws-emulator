// SPDX-License-Identifier: CC0-1.0

//! How a comment read GROUPS what it reports: `GetCommentsForComparedCommit` and
//! `GetCommentsForPullRequest`, driven as awsJson1_1 requests through the router
//! that serves the real emulator, on the fixtures the sibling comment suites build
//! rather than second copies of them.
//!
//! The rule under test: a comment read reports ONE entry per PLACE its comments
//! sit in — the two commits of the comparison, the blobs of the commented file in
//! each of them, and the `location` in it — and that entry carries every comment
//! posted at that place, each thread's root followed by the replies inside it, the
//! places in the order each was first commented on. Each comment reported carries
//! `callerReactions`, the empty list for a caller that has reacted with nothing,
//! and its dates at the resolution the protocol carries.
//!
//! The table below spans what that rule generalises over: how many threads a place
//! holds, how deep a thread runs, whether the place names a file at all, which
//! version of the file it names (`RelativeFileVersionEnum` = BEFORE | AFTER, from
//! `smithy_query(query="shape",shape="RelativeFileVersionEnum")`), whether its
//! position is a line the file holds, whether a position is named at all, and which
//! of the two reads is asked.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::compared_commit_comments::{comparison, reported_location, FILE_PATH};
use crate::pull_request_comments::{pull_request_on, PATH};
use crate::repository_lifecycle::{emulator_with_engine, ok, string_at};

/// One row of the place table: where comments sit, and the threads posted there.
struct PlaceCase {
    label: &'static str,
    /// The `location` as sent; `None` comments on the comparison as a whole.
    location: Option<Value>,
    /// The `location` the read must report back for the place.
    reported: Option<Value>,
    /// One entry per thread started at that place, each listing the replies posted
    /// into it — each reply answering the comment before it, so a row can run a
    /// thread deeper than one level.
    threads: &'static [&'static [&'static str]],
    /// Does the place name a file? Only then is the entry anchored to blobs.
    on_file: bool,
}

/// The table, anchored in `path`: the file of whichever fixture the read under test
/// is driven on.
fn place_cases(path: &str) -> Vec<PlaceCase> {
    let at = |file_position: i64, relative_file_version: &str| {
        Some(json!({
            "filePath": path,
            "filePosition": file_position,
            "relativeFileVersion": relative_file_version,
        }))
    };
    vec![
        PlaceCase {
            label: "the comparison as a whole, two threads",
            location: None,
            reported: None,
            threads: &[&[], &["a reply to the second remark"]],
            on_file: false,
        },
        PlaceCase {
            label: "the after version's first line, one thread three deep",
            location: at(1, "AFTER"),
            reported: at(1, "AFTER"),
            threads: &[&["agreed", "and so say all of us"]],
            on_file: true,
        },
        PlaceCase {
            // Differs from the row above in the position alone, so it is a place of
            // its own.
            label: "the after version's second line, two threads",
            location: at(2, "AFTER"),
            reported: at(2, "AFTER"),
            threads: &[&[], &[]],
            on_file: true,
        },
        PlaceCase {
            // Differs from the first line of the after version in the version
            // alone, so it is a place of its own too.
            label: "the before version's first line",
            location: at(1, "BEFORE"),
            reported: at(1, "BEFORE"),
            threads: &[&[]],
            on_file: true,
        },
        PlaceCase {
            // A position is only required to be a line number, so a place past the
            // file's last line is a place like any other.
            label: "a position past the file's last line",
            location: at(99, "AFTER"),
            reported: at(99, "AFTER"),
            threads: &[&["past the end as well"]],
            on_file: true,
        },
        PlaceCase {
            label: "the file as a whole, no position",
            location: Some(json!({ "filePath": path })),
            reported: Some(json!({ "filePath": path })),
            threads: &[&[]],
            on_file: true,
        },
    ]
}

/// Post one row's threads, and report the comment ids the service minted: one
/// inner list per thread, its root first.
///
/// `base` carries the members that address the comparison (and, for a pull
/// request's comments, the pull request); the content, the location and a fresh
/// idempotency token are this row's.
async fn post_threads(
    router: &MultiServiceRouter,
    operation: &str,
    base: &Value,
    case: &PlaceCase,
) -> Vec<Vec<String>> {
    let mut posted: Vec<Vec<String>> = Vec::new();
    for (index, replies) in case.threads.iter().enumerate() {
        let mut body = base.clone();
        body["content"] = json!(format!("{} — remark {index}", case.label));
        body["clientRequestToken"] = json!(crate::wire::fresh_client_request_token());
        if let Some(location) = &case.location {
            body["location"] = location.clone();
        }
        let root = ok(router, operation, &body).await;
        let mut ids = vec![string_at(&root, "/comment/commentId")];
        for (depth, reply) in replies.iter().enumerate() {
            let parent = ids
                .last()
                .expect("the root was pushed above")
                .clone();
            let answered = ok(
                router,
                "PostCommentReply",
                &json!({
                    "inReplyTo": parent,
                    "content": format!("{reply} ({depth})"),
                    "clientRequestToken": crate::wire::fresh_client_request_token(),
                }),
            )
            .await;
            ids.push(string_at(&answered, "/comment/commentId"));
        }
        posted.push(ids);
    }
    posted
}

/// The comment ids of one reported entry, in the order the entry reports them.
fn reported_comment_ids(entry: &Value, case: &str) -> Vec<String> {
    entry
        .get("comments")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: no comments in {entry}"))
        .iter()
        .map(|comment| string_at(comment, "/commentId"))
        .collect()
}

/// Every comment of one entry, asserted to carry the shape a comment is reported
/// with whatever read reports it.
fn assert_comment_shape(entry: &Value, case: &str) {
    for comment in entry
        .get("comments")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: no comments in {entry}"))
    {
        assert_eq!(
            comment.get("callerReactions"),
            Some(&json!([])),
            "case {case:?}: a caller that has reacted with nothing holds the empty list, \
             got {comment}"
        );
        assert_eq!(
            comment.get("reactionCounts"),
            Some(&json!({})),
            "case {case:?}: a comment nobody reacted to carries the empty count map, got {comment}"
        );
        for member in ["creationDate", "lastModifiedDate"] {
            // Epoch seconds at MILLISECOND resolution, the precision an AWS SDK
            // date type holds. The allowance is for the binary representation of
            // the value itself: a date carrying sub-millisecond precision is off by
            // orders of magnitude more than this.
            let value = comment
                .get(member)
                .and_then(Value::as_f64)
                .unwrap_or_else(|| panic!("case {case:?}: no {member} in {comment}"));
            let millis = value * 1_000.0;
            assert!(
                (millis - millis.round()).abs() < 0.01,
                "case {case:?}: expected {member} at millisecond resolution, got {value}"
            );
        }
    }
}

#[tokio::test]
async fn a_comparison_read_reports_one_entry_per_place_its_comments_sit_in() {
    let (router, _engine) = emulator_with_engine();
    let comparison = comparison(&router, "comment-listing-groups").await;
    let cases = place_cases(FILE_PATH);

    let base = json!({
        "repositoryName": comparison.repository,
        "beforeCommitId": comparison.before_commit_id,
        "afterCommitId": comparison.after_commit_id,
    });
    let mut posted: Vec<Vec<Vec<String>>> = Vec::new();
    for case in &cases {
        posted.push(post_threads(&router, "PostCommentForComparedCommit", &base, case).await);
    }

    let read = ok(&router, "GetCommentsForComparedCommit", &base).await;
    let reported = read
        .get("commentsForComparedCommitData")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("no commentsForComparedCommitData in {read}"))
        .clone();
    assert_eq!(
        reported.len(),
        cases.len(),
        "expected one entry per place commented on, got {read}"
    );

    for (index, case) in cases.iter().enumerate() {
        let label = case.label;
        let entry = &reported[index];
        assert_eq!(
            entry.get("repositoryName").and_then(Value::as_str),
            Some(comparison.repository.as_str()),
            "case {label:?}: repositoryName in {entry}"
        );
        assert_eq!(
            entry.get("beforeCommitId").and_then(Value::as_str),
            Some(comparison.before_commit_id.as_str()),
            "case {label:?}: beforeCommitId in {entry}"
        );
        assert_eq!(
            entry.get("afterCommitId").and_then(Value::as_str),
            Some(comparison.after_commit_id.as_str()),
            "case {label:?}: afterCommitId in {entry}"
        );
        assert_eq!(
            entry.get("beforeBlobId").and_then(Value::as_str),
            case.on_file.then_some(comparison.before_blob_id.as_str()),
            "case {label:?}: beforeBlobId must be the blob the before commit holds, in {entry}"
        );
        assert_eq!(
            entry.get("afterBlobId").and_then(Value::as_str),
            case.on_file.then_some(comparison.after_blob_id.as_str()),
            "case {label:?}: afterBlobId must be the blob the after commit holds, in {entry}"
        );
        assert_eq!(
            reported_location(entry),
            case.reported,
            "case {label:?}: location in {entry}"
        );
        // Every comment posted at the place, thread by thread in post order, each
        // thread's root followed by the replies inside it.
        let expected: Vec<String> = posted[index].iter().flatten().cloned().collect();
        assert_eq!(
            reported_comment_ids(entry, label),
            expected,
            "case {label:?}: the entry must hold every comment posted there, in {entry}"
        );
        assert_comment_shape(entry, label);
    }

    // A read changes nothing a later caller sees.
    let again = ok(&router, "GetCommentsForComparedCommit", &base).await;
    assert_eq!(
        again, read,
        "a second read must report the same entries: {again}"
    );
}

#[tokio::test]
async fn a_pull_request_read_reports_one_entry_per_place_its_comments_sit_in() {
    let (router, _engine) = emulator_with_engine();
    let pr = pull_request_on(&router, "comment-listing-groups-pull-request").await;
    let cases = place_cases(PATH);

    let base = json!({
        "pullRequestId": pr.pull_request_id,
        "repositoryName": pr.repository,
        "beforeCommitId": pr.before_commit,
        "afterCommitId": pr.after_commit,
    });
    let mut posted: Vec<Vec<Vec<String>>> = Vec::new();
    for case in &cases {
        posted.push(post_threads(&router, "PostCommentForPullRequest", &base, case).await);
    }

    let read_body = json!({ "pullRequestId": pr.pull_request_id });
    let read = ok(&router, "GetCommentsForPullRequest", &read_body).await;
    let reported = read
        .get("commentsForPullRequestData")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("no commentsForPullRequestData in {read}"))
        .clone();
    assert_eq!(
        reported.len(),
        cases.len(),
        "expected one entry per place commented on, got {read}"
    );

    for (index, case) in cases.iter().enumerate() {
        let label = case.label;
        let entry = &reported[index];
        for (member, expected) in [
            ("pullRequestId", Some(pr.pull_request_id.as_str())),
            ("repositoryName", Some(pr.repository.as_str())),
            ("beforeCommitId", Some(pr.before_commit.as_str())),
            ("afterCommitId", Some(pr.after_commit.as_str())),
            ("beforeBlobId", case.on_file.then_some(pr.before_blob.as_str())),
            ("afterBlobId", case.on_file.then_some(pr.after_blob.as_str())),
        ] {
            assert_eq!(
                entry.get(member).and_then(Value::as_str),
                expected,
                "case {label:?}: {member} must be the stored value, in {entry}"
            );
        }
        assert_eq!(
            reported_location(entry),
            case.reported,
            "case {label:?}: location in {entry}"
        );
        let expected: Vec<String> = posted[index].iter().flatten().cloned().collect();
        assert_eq!(
            reported_comment_ids(entry, label),
            expected,
            "case {label:?}: the entry must hold every comment posted there, in {entry}"
        );
        assert_comment_shape(entry, label);
    }

    // A read changes nothing a later caller sees.
    let again = ok(&router, "GetCommentsForPullRequest", &read_body).await;
    assert_eq!(
        again, read,
        "a second read must report the same entries: {again}"
    );
}
