// SPDX-License-Identifier: CC0-1.0

//! What the comment-posting operations accept and refuse, over the wire:
//! `PostCommentForComparedCommit`, `PostCommentForPullRequest` and
//! `PostCommentReply`, driven as awsJson1_1 requests through the router that serves
//! the real emulator.
//!
//! The rules under test, each of them a rule about the whole class of comment
//! writes rather than about one request:
//!
//! * Every operation that posts a comment REQUIRES a `clientRequestToken` on the
//!   wire. The model leaves the member optional — an AWS SDK fills it in from
//!   `@idempotencyToken` before sending — but a body that carries none at all is
//!   refused with the `ClientRequestTokenRequiredException` each of them models for
//!   exactly that, with the fixed sentence "A client request token is required.",
//!   and nothing is written for it.
//! * A `Location.filePosition` is only required to BE a line number: it is a 1-based
//!   line, so a position below the first line is refused, while one past the last
//!   line of the commented version is accepted and reported back unchanged — the
//!   position is not judged against the file's length.
//! * A comment whose location names a file the commented PORTION of the comparison
//!   does not hold, while the other portion does, is refused with
//!   `InvalidRelativeFileVersionEnumException` naming that portion; a path NEITHER
//!   commit carries is `PathDoesNotExistException` naming that path.
//! * A comment is placed on a FILE, so a location that names none — a line anchor
//!   with no path, a path that is nothing but tree separators — is refused with
//!   `PathRequiredException` and the text that asks for the full path and file name.
//! * A `relativeFileVersion` outside the model's `RelativeFileVersionEnum` is
//!   refused with the same code and the sentence that names both allowed values.
//! * A side of the comparison that names a commit the repository does not hold is a
//!   commit lookup miss: `CommitDoesNotExistException` naming that commit id.
//!
//! Each table below varies what its rule generalises over — the operation, the
//! portion of the comparison, how far past the end of the file the position is, how
//! the version value is spelled, the commit id — rather than replaying one recorded
//! request.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_codecommit_codecommit_20150413::state::ComAmazonawsCodecommitCodecommit20150413State as CodeCommitState;

use crate::harness::{error_with_message, with_members};
use crate::pull_request_comments::{pull_request_on, PullRequest, AFTER_LINES, PATH};
use crate::repository_lifecycle::{base64, emulator_with_engine, ok, string_at};
use crate::wire::fresh_client_request_token;

/// The status every error asserted here models (`errorKind: client`, `httpError:
/// 400` on each of these error shapes).
const CLIENT_ERROR_STATUS: u16 = 400;

/// The fixed sentence `ClientRequestTokenRequiredException` is worded with.
const TOKEN_REQUIRED: &str = "A client request token is required.";

/// The fixed text `InvalidFilePositionException` is worded with for a position that
/// is not a line number.
const INVALID_FILE_POSITION: &str = "The line number is not valid. Either the line number was 0 \
                                     or a negative number. Check to make sure you've included \
                                     the positive value of the line number in the file for the \
                                     comment, and try again.";

/// The two values the model's `RelativeFileVersionEnum` declares
/// (`smithy_query(query="shape",shape="RelativeFileVersionEnum")`): the catalog the
/// version tables below are written from.
const RELATIVE_FILE_VERSIONS: [&str; 2] = ["BEFORE", "AFTER"];

/// `InvalidRelativeFileVersionEnumException`'s text for a comment on a file the
/// named portion of the comparison does not hold. Its one variable part is that
/// portion.
fn file_absent_from(version: &str) -> String {
    format!(
        "You can only comment on existing files. You attempted to comment on a file that does \
         not exist in this portion of the comparison between commits: {version}. Either the file \
         has been deleted, or has not been added to the repository at the time of this commit. \
         Try commenting on the file in the other commit portion of the comparison."
    )
}

/// `PathDoesNotExistException`'s text for a path neither commit of the comparison
/// carries: the fixed text CodeCommit words that code with, whose one variable part
/// is the path that was asked for.
fn path_does_not_exist(file_path: &str) -> String {
    format!(
        "The following file was not found or does not exist: {file_path}. Make sure that the file \
         name is correct and that you provided the full path to the file."
    )
}

/// `InvalidRelativeFileVersionEnumException`'s text for a value outside the enum.
fn not_a_relative_file_version() -> String {
    let [before, after] = RELATIVE_FILE_VERSIONS;
    format!(
        "A specified value for relativeFileVersionEnum is not valid. The two allowed values are: \
         {before}, {after}. Verify that your specified values exactly match these two values, \
         and then try again."
    )
}

/// `CommitDoesNotExistException`'s text for a commit a comment operation named and
/// the repository does not hold.
fn commit_not_found(commit_id: &str) -> String {
    format!("Could not find commit {commit_id}")
}

/// One emulator holding one repository with a pull request between two branches,
/// and one comment to reply to.
struct Fixture {
    router: MultiServiceRouter,
    engine: std::sync::Arc<engine::InMemoryEngine>,
    pr: PullRequest,
    /// The id of a comment every reply row answers.
    parent: String,
}

async fn fixture(repository: &str) -> Fixture {
    let (router, engine) = emulator_with_engine();
    let pr = pull_request_on(&router, repository).await;
    let posted = ok(
        &router,
        "PostCommentForComparedCommit",
        &json!({
            "repositoryName": pr.repository,
            "beforeCommitId": pr.before_commit,
            "afterCommitId": pr.after_commit,
            "content": "the comment the replies answer",
            "clientRequestToken": fresh_client_request_token(),
        }),
    )
    .await;
    Fixture {
        parent: string_at(&posted, "/comment/commentId"),
        router,
        engine,
        pr,
    }
}

impl Fixture {
    /// How many comments this repository's stored state holds: a refused write must
    /// leave it exactly as it found it.
    fn stored_comments(&self) -> usize {
        self.engine
            .state::<CodeCommitState>()
            .lock()
            .repositories
            .get(&self.pr.repository)
            .expect("the repository the fixture wrote")
            .comments
            .len()
    }

    /// A body for each operation that posts a comment, with `overrides` merged in
    /// (a null override removes the member). The body carries NO
    /// `clientRequestToken`: each row adds one when it means the call to be served.
    fn bodies(&self, overrides: Value) -> Vec<(&'static str, Value)> {
        let bodies = vec![
            (
                "PostCommentForComparedCommit",
                json!({
                    "repositoryName": self.pr.repository,
                    "beforeCommitId": self.pr.before_commit,
                    "afterCommitId": self.pr.after_commit,
                    "content": "a comment",
                }),
            ),
            (
                "PostCommentForPullRequest",
                json!({
                    "pullRequestId": self.pr.pull_request_id,
                    "repositoryName": self.pr.repository,
                    "beforeCommitId": self.pr.before_commit,
                    "afterCommitId": self.pr.after_commit,
                    "content": "a comment",
                }),
            ),
            (
                "PostCommentReply",
                json!({ "inReplyTo": self.parent, "content": "a reply" }),
            ),
        ];
        bodies
            .into_iter()
            .map(|(operation, body)| (operation, merged(body, overrides.clone())))
            .collect()
    }
}

/// `body` with every member `overrides` names replaced, and every member it maps to
/// `null` removed: the one merge this test target holds.
fn merged(body: Value, overrides: Value) -> Value {
    with_members(body, overrides)
}

/// `body` under a `clientRequestToken` no other call has used: the member every
/// comment write requires, which a row that means its call to be served carries.
fn under_a_fresh_token(body: Value) -> Value {
    merged(body, json!({ "clientRequestToken": fresh_client_request_token() }))
}

/// A location on the fixture's file, at `position` of `version`.
fn line(position: i64, version: &str) -> Value {
    json!({
        "filePath": PATH,
        "filePosition": position,
        "relativeFileVersion": version,
    })
}

#[tokio::test]
async fn every_comment_write_requires_a_client_request_token() {
    let f = fixture("comment-writes-need-a-token").await;
    let before = f.stored_comments();

    // The rows differ along what ELSE the tokenless body carries — the content's
    // size, whether the comment is placed at a location at all, and which portion
    // and line that location names — none of which makes a tokenless write
    // acceptable.
    let rows: Vec<(&str, Value)> = vec![
        ("the plain body", json!({})),
        ("a longer comment", json!({ "content": "x".repeat(4_096) })),
        (
            "a comment on a whole file",
            json!({ "location": { "filePath": PATH } }),
        ),
        (
            "a comment on a line of the after version",
            json!({ "location": line(AFTER_LINES, "AFTER") }),
        ),
        (
            "a comment on the first line of the before version",
            json!({ "location": line(1, "BEFORE") }),
        ),
    ];
    for (label, overrides) in rows {
        for (operation, body) in f.bodies(overrides.clone()) {
            let case = format!("{operation} with {label} and no token");
            let (code, message) =
                error_with_message(&f.router, operation, &body, CLIENT_ERROR_STATUS).await;
            assert_eq!(
                code, "ClientRequestTokenRequiredException",
                "case {case:?}: expected ClientRequestTokenRequiredException, got {code:?} \
                 saying {message:?}"
            );
            assert_eq!(
                message, TOKEN_REQUIRED,
                "case {case:?}: expected message {TOKEN_REQUIRED:?}, got {message:?}"
            );
            assert_eq!(
                f.stored_comments(),
                before,
                "case {case:?}: a refused write must store nothing, expected {before} comments"
            );
        }
    }

    // The positive control: the same bodies WITH a token are served, and each
    // stored comment reads back through `GetComment` under the token it was posted
    // with — so the refusals above are about the token and nothing else.
    let mut created = before;
    for (operation, body) in f.bodies(json!({})) {
        let token = fresh_client_request_token();
        let sent = merged(body, json!({ "clientRequestToken": token }));
        let posted = ok(&f.router, operation, &sent).await;
        let comment_id = string_at(&posted, "/comment/commentId");
        created += 1;
        assert_eq!(
            f.stored_comments(),
            created,
            "case {operation:?}: a tokened write must store one comment"
        );
        let read = ok(
            &f.router,
            "GetComment",
            &json!({ "commentId": comment_id }),
        )
        .await;
        assert_eq!(
            read.pointer("/comment/clientRequestToken"),
            Some(&json!(token)),
            "case {operation:?}: the stored comment must report the token it was posted with, \
             got {read}"
        );
    }
}

#[tokio::test]
async fn a_file_position_is_only_required_to_be_a_line_number() {
    let f = fixture("comment-writes-past-the-last-line").await;

    // The before version of the fixture's file holds two lines and the after
    // version three, so every row below names a line past the end of the version it
    // comments on. The rows differ along how far past the end they are and along
    // the portion of the comparison they name.
    let past_the_end: Vec<(&str, i64, &str)> = vec![
        ("one line past the after version", AFTER_LINES + 1, "AFTER"),
        ("one line past the before version", AFTER_LINES, "BEFORE"),
        ("far past the after version", 9_999, "AFTER"),
        ("far past the before version", 4_096, "BEFORE"),
        ("the largest line a long holds", i64::MAX, "AFTER"),
    ];
    for (label, position, version) in past_the_end {
        let location = line(position, version);
        for (operation, body) in f.bodies(json!({ "location": location.clone() })) {
            // A reply inherits its thread's location, so only the two operations
            // that PLACE a comment carry one.
            if operation == "PostCommentReply" {
                continue;
            }
            let case = format!("{operation} with {label}");
            let posted = ok(&f.router, operation, &under_a_fresh_token(body)).await;
            assert_eq!(
                posted.pointer("/location"),
                Some(&location),
                "case {case:?}: the location must be reported back unchanged, got {posted}"
            );
            let comment_id = string_at(&posted, "/comment/commentId");
            let read = ok(
                &f.router,
                "GetComment",
                &json!({ "commentId": comment_id }),
            )
            .await;
            assert_eq!(
                read.pointer("/comment/commentId"),
                Some(&json!(comment_id)),
                "case {case:?}: the stored comment must read back, got {read}"
            );
        }
    }

    // The bound the position DOES have: a line number starts at 1, so the first
    // line is served and anything below it is refused with the fixed text. The rows
    // are the bound itself, the value below it, and values far below it.
    for (operation, body) in f.bodies(json!({ "location": line(1, "AFTER") })) {
        if operation == "PostCommentReply" {
            continue;
        }
        let posted = ok(&f.router, operation, &under_a_fresh_token(body)).await;
        assert_eq!(
            posted.pointer("/location/filePosition"),
            Some(&json!(1)),
            "case {operation:?} at the first line: expected the location echoed, got {posted}"
        );
    }
    for position in [0_i64, -1, -4_096, i64::MIN] {
        for version in RELATIVE_FILE_VERSIONS {
            for (operation, body) in f.bodies(json!({ "location": line(position, version) })) {
                if operation == "PostCommentReply" {
                    continue;
                }
                let case = format!("{operation} at line {position} of {version}");
                let sent = under_a_fresh_token(body);
                let (code, message) =
                    error_with_message(&f.router, operation, &sent, CLIENT_ERROR_STATUS).await;
                assert_eq!(
                    code, "InvalidFilePositionException",
                    "case {case:?}: expected InvalidFilePositionException, got {code:?} saying \
                     {message:?}"
                );
                assert_eq!(
                    message, INVALID_FILE_POSITION,
                    "case {case:?}: expected message {INVALID_FILE_POSITION:?}, got {message:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn a_comment_on_a_file_a_portion_lacks_names_that_portion_or_the_path() {
    let (router, engine) = emulator_with_engine();
    let repository = "comment-writes-across-one-sided-files";
    let pr = pull_request_on(&router, repository).await;
    // A second commit on the source branch adds a file the destination tip does not
    // hold, so the comparison the pull request covers has a one-sided file.
    let added = ok(
        &router,
        "PutFile",
        &json!({
            "repositoryName": repository,
            "branchName": "feature",
            "filePath": "docs/guide.txt",
            "fileContent": base64(b"one\ntwo\n"),
            "parentCommitId": pr.after_commit,
            "commitMessage": "add the guide",
        }),
    )
    .await;
    let after_commit = string_at(&added, "/commitId");

    // The rows differ along why the comment cannot be placed: a file the OTHER
    // portion holds (added between the two commits, so the named portion is the
    // fault and the remedy is the other portion), and a path NEITHER commit carries
    // (so the comparison does not know the path at all); and along the portion
    // named.
    let rows: Vec<(&str, &str, &str, &str, String)> = vec![
        (
            "a file added between the commits, commented on the before side",
            "docs/guide.txt",
            "BEFORE",
            "InvalidRelativeFileVersionEnumException",
            file_absent_from("BEFORE"),
        ),
        (
            "a path neither commit holds, commented on the before side",
            "docs/absent.txt",
            "BEFORE",
            "PathDoesNotExistException",
            path_does_not_exist("docs/absent.txt"),
        ),
        (
            "a path neither commit holds, commented on the after side",
            "docs/absent.txt",
            "AFTER",
            "PathDoesNotExistException",
            path_does_not_exist("docs/absent.txt"),
        ),
    ];
    for (label, file_path, version, expected_code, expected_message) in rows {
        let requests: Vec<(&str, Value)> = vec![
            (
                "PostCommentForComparedCommit",
                json!({
                    "repositoryName": repository,
                    "beforeCommitId": pr.before_commit,
                    "afterCommitId": after_commit,
                    "content": "a comment",
                    "clientRequestToken": fresh_client_request_token(),
                    "location": {
                        "filePath": file_path,
                        "filePosition": 1,
                        "relativeFileVersion": version,
                    },
                }),
            ),
            (
                "PostCommentForPullRequest",
                json!({
                    "pullRequestId": pr.pull_request_id,
                    "repositoryName": repository,
                    "beforeCommitId": pr.before_commit,
                    "afterCommitId": after_commit,
                    "content": "a comment",
                    "clientRequestToken": fresh_client_request_token(),
                    "location": {
                        "filePath": file_path,
                        "filePosition": 1,
                        "relativeFileVersion": version,
                    },
                }),
            ),
        ];
        for (operation, body) in requests {
            let case = format!("{operation} with {label}");
            let (code, message) =
                error_with_message(&router, operation, &body, CLIENT_ERROR_STATUS).await;
            assert_eq!(
                code, expected_code,
                "case {case:?}: expected {expected_code}, got {code:?} saying {message:?}"
            );
            assert_eq!(
                message, expected_message,
                "case {case:?}: expected message {expected_message:?}, got {message:?}"
            );
        }
    }

    // The control: the portion that DOES hold the added file serves the same
    // location, so each refusal above is attributable to the portion it named.
    let posted = ok(
        &router,
        "PostCommentForComparedCommit",
        &json!({
            "repositoryName": repository,
            "beforeCommitId": pr.before_commit,
            "afterCommitId": after_commit,
            "content": "a comment",
            "clientRequestToken": fresh_client_request_token(),
            "location": {
                "filePath": "docs/guide.txt",
                "filePosition": 1,
                "relativeFileVersion": "AFTER",
            },
        }),
    )
    .await;
    assert_eq!(
        posted.pointer("/location/filePath"),
        Some(&json!("docs/guide.txt")),
        "the portion that holds the file must serve the comment, got {posted}"
    );
    assert_eq!(
        engine
            .state::<CodeCommitState>()
            .lock()
            .repositories
            .get(repository)
            .expect("the repository the fixture wrote")
            .comments
            .len(),
        1,
        "only the served comment may be stored"
    );
}

#[tokio::test]
async fn a_relative_file_version_outside_the_enum_names_both_allowed_values() {
    let f = fixture("comment-writes-with-a-bad-version").await;

    // The rows differ along how the value misses the enum: another word, a value in
    // the wrong case, one with surrounding space, one of the two values with a
    // suffix, and the empty string.
    let rejected = ["MIDDLE", "before", " AFTER", "AFTERWARDS", ""];
    let expected = not_a_relative_file_version();
    for version in rejected {
        for (operation, body) in f.bodies(json!({
            "location": {
                "filePath": PATH,
                "filePosition": 1,
                "relativeFileVersion": version,
            },
        })) {
            if operation == "PostCommentReply" {
                continue;
            }
            let case = format!("{operation} with relativeFileVersion {version:?}");
            let sent = under_a_fresh_token(body);
            let (code, message) =
                error_with_message(&f.router, operation, &sent, CLIENT_ERROR_STATUS).await;
            assert_eq!(
                code, "InvalidRelativeFileVersionEnumException",
                "case {case:?}: expected InvalidRelativeFileVersionEnumException, got {code:?} \
                 saying {message:?}"
            );
            assert_eq!(
                message, expected,
                "case {case:?}: expected message {expected:?}, got {message:?}"
            );
        }
    }

    // Stated again as the property the text has to hold: it names both values the
    // model declares, and nothing from the request.
    for version in RELATIVE_FILE_VERSIONS {
        assert!(
            expected.contains(version),
            "the refusal must name the allowed value {version:?}, got {expected:?}"
        );
    }
    assert!(
        !expected.contains("MIDDLE"),
        "the refusal must not echo the rejected value, got {expected:?}"
    );
}

#[tokio::test]
async fn a_side_of_the_comparison_naming_no_commit_is_a_commit_lookup_miss() {
    let f = fixture("comment-writes-with-an-absent-commit").await;

    // Object names of the right form that no commit of this repository carries.
    let absent = [
        "0000000000000000000000000000000000000000",
        "0123456789abcdef0123456789abcdef01234567",
        "ffffffffffffffffffffffffffffffffffffffff",
    ];
    for commit_id in absent {
        assert_ne!(
            commit_id, f.pr.after_commit,
            "the row must name a commit the repository does not hold"
        );
        // The rows differ along which side of the comparison names the absent
        // commit, and along the operation that resolves it: the two writes and the
        // read of the same comparison.
        let requests: Vec<(&str, Value)> = vec![
            (
                "PostCommentForComparedCommit",
                json!({
                    "repositoryName": f.pr.repository,
                    "afterCommitId": commit_id,
                    "content": "a comment",
                    "clientRequestToken": fresh_client_request_token(),
                }),
            ),
            (
                "PostCommentForComparedCommit",
                json!({
                    "repositoryName": f.pr.repository,
                    "beforeCommitId": commit_id,
                    "afterCommitId": f.pr.after_commit,
                    "content": "a comment",
                    "clientRequestToken": fresh_client_request_token(),
                }),
            ),
            (
                "PostCommentForPullRequest",
                json!({
                    "pullRequestId": f.pr.pull_request_id,
                    "repositoryName": f.pr.repository,
                    "beforeCommitId": f.pr.before_commit,
                    "afterCommitId": commit_id,
                    "content": "a comment",
                    "clientRequestToken": fresh_client_request_token(),
                }),
            ),
            (
                "GetCommentsForComparedCommit",
                json!({
                    "repositoryName": f.pr.repository,
                    "afterCommitId": commit_id,
                }),
            ),
        ];
        for (operation, body) in requests {
            let case = format!("{operation} naming {commit_id}");
            let (code, message) =
                error_with_message(&f.router, operation, &body, CLIENT_ERROR_STATUS).await;
            assert_eq!(
                code, "CommitDoesNotExistException",
                "case {case:?}: expected CommitDoesNotExistException, got {code:?} saying \
                 {message:?}"
            );
            let expected = commit_not_found(commit_id);
            assert_eq!(
                message, expected,
                "case {case:?}: expected message {expected:?}, got {message:?}"
            );
        }
    }
}

/// `PathRequiredException`'s text for the location of a comment that names no file:
/// the requirement, then the rule that bounds it.
const COMMENT_PATH_REQUIRED: &str =
    "You must provide the full path and file name. Comments are only allowed on files, not \
     directories.";

#[tokio::test]
async fn a_comment_location_naming_no_file_requires_the_path() {
    let f = fixture("comment-locations-need-a-path").await;

    // A comment is placed ON A FILE, so a location that addresses anything else
    // addresses no place a comment can go, and what the refusal asks for is the
    // path. The rows differ along what the location does carry instead of a usable
    // path: a line number, a side of the comparison, both of them, and a path that
    // is nothing but tree separators.
    let rows: [(&str, Value); 5] = [
        ("a position with no path", json!({ "filePosition": 1 })),
        (
            "a side with no path",
            json!({ "relativeFileVersion": "AFTER" }),
        ),
        (
            "a whole line anchor with no path",
            json!({ "filePosition": 2, "relativeFileVersion": "BEFORE" }),
        ),
        ("a path of one separator", json!({ "filePath": "/" })),
        (
            "a path of nothing but separators",
            json!({ "filePath": "///" }),
        ),
    ];
    for (label, location) in rows {
        // `PostCommentReply` models no `location`: it is posted into the thread of
        // the comment it answers, which is where that comment already sits.
        for (operation, body) in f
            .bodies(json!({ "location": location }))
            .into_iter()
            .filter(|(operation, _)| *operation != "PostCommentReply")
        {
            let case = format!("{operation} with {label}");
            let (code, message) = error_with_message(
                &f.router,
                operation,
                &under_a_fresh_token(body),
                CLIENT_ERROR_STATUS,
            )
            .await;
            assert_eq!(
                code, "PathRequiredException",
                "case {case:?}: expected PathRequiredException, got {code:?} saying {message:?}"
            );
            assert_eq!(
                message, COMMENT_PATH_REQUIRED,
                "case {case:?}: expected message {COMMENT_PATH_REQUIRED:?}, got {message:?}"
            );
        }
    }

    // None of those refusals wrote anything: the fixture's one comment still stands
    // alone.
    assert_eq!(
        f.stored_comments(),
        1,
        "expected the refused writes to store nothing beside the fixture's comment"
    );
}
