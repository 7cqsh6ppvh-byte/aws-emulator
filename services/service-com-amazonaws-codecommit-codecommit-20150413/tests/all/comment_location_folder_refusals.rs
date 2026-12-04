// SPDX-License-Identifier: CC0-1.0

//! What a comment-posting location may point AT, and how each refusal is worded,
//! over the wire: `PostCommentForComparedCommit`, `PostCommentForPullRequest` and
//! `PostCommentReply`, driven as awsJson1_1 requests through the router that serves
//! the real emulator.
//!
//! The rules under test, each about a whole class of comment writes rather than one
//! request:
//!
//! * A comment sits on a FILE, so a location that identifies no file — a path that
//!   names a folder of either side of the comparison, or no path at all beside a
//!   file position — is refused with `PathRequiredException` and the fixed text that
//!   asks for the full path and file name, and nothing is written.
//! * A path that names neither a file nor a folder of the comparison is a path the
//!   comparison does not know: `PathDoesNotExistException`, whose one variable part
//!   is the path the request asked for.
//! * A reply target the request does not carry is refused with
//!   `CommentIdRequiredException` and the fixed sentence that states the
//!   requirement, naming nothing from the request.
//!
//! The tables below vary what each rule generalises over — how deep in the tree the
//! folder sits, which side of the comparison holds it, how the path is spelled,
//! whether the location also names a line, which operation places the comment, and
//! how the reply target is absent — rather than replaying one recorded request.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_codecommit_codecommit_20150413::state::ComAmazonawsCodecommitCodecommit20150413State as CodeCommitState;

use crate::harness::error_with_message;
use crate::repository_lifecycle::{base64, emulator_with_engine, ok, string_at};
use crate::wire::fresh_client_request_token;

/// The status each error asserted here models (`errorKind: client`, `httpError:
/// 400`).
const CLIENT_ERROR_STATUS: u16 = 400;

/// `PathRequiredException`'s text for the location of a comment that identifies no
/// file: the requirement, then the rule that bounds it.
const COMMENT_PATH_REQUIRED: &str =
    "You must provide the full path and file name. Comments are only allowed on files, not \
     directories.";

/// The fixed sentence `CommentIdRequiredException` is worded with: it states the
/// requirement and names nothing from the request.
const COMMENT_ID_REQUIRED: &str = "Comment id is missing";

/// `PathDoesNotExistException`'s text for a path the comparison does not know: fixed
/// text whose one variable part is the path the request asked for.
fn path_does_not_exist(file_path: &str) -> String {
    format!(
        "The following file was not found or does not exist: {file_path}. Make sure that the file \
         name is correct and that you provided the full path to the file."
    )
}

/// One emulator holding a repository whose two branches carry a tree with nested
/// folders, plus the pull request between them: everything a comment on a location
/// is posted against.
struct Fixture {
    router: MultiServiceRouter,
    engine: std::sync::Arc<engine::InMemoryEngine>,
    repository: String,
    pull_request_id: String,
    /// The tip of the destination branch — the before side of the comparison.
    before_commit: String,
    /// The tip of the source branch — the after side.
    after_commit: String,
}

/// A file of the destination branch's tree, so a folder path has something under it
/// in BOTH sides of the comparison.
const DESTINATION_FILES: [&str; 3] = ["README.md", "docs/guide.md", "docs/deep/notes.txt"];

/// A file only the SOURCE branch adds, so the folder holding it exists in the after
/// side of the comparison alone.
const SOURCE_ONLY_FILE: &str = "src/lib/main.rs";

async fn fixture(repository: &str) -> Fixture {
    let (router, engine) = emulator_with_engine();
    ok(
        &router,
        "CreateRepository",
        &json!({ "repositoryName": repository }),
    )
    .await;
    let mut parent: Option<String> = None;
    for file_path in DESTINATION_FILES {
        let mut body = json!({
            "repositoryName": repository,
            "branchName": "main",
            "filePath": file_path,
            "fileContent": base64(b"alpha\nbeta\n"),
            "commitMessage": format!("add {file_path}"),
        });
        if let Some(parent_commit_id) = parent.as_deref() {
            // Every put after the first is a commit ON the branch the previous one
            // left, so the branch ends up holding the whole tree.
            body["parentCommitId"] = json!(parent_commit_id);
        }
        let put = ok(&router, "PutFile", &body).await;
        parent = Some(string_at(&put, "/commitId"));
    }
    let before_commit = parent.expect("the destination branch's tip");
    ok(
        &router,
        "CreateBranch",
        &json!({
            "repositoryName": repository,
            "branchName": "feature",
            "commitId": before_commit,
        }),
    )
    .await;
    let source = ok(
        &router,
        "PutFile",
        &json!({
            "repositoryName": repository,
            "branchName": "feature",
            "filePath": SOURCE_ONLY_FILE,
            "fileContent": base64(b"fn main() {}\n"),
            "commitMessage": "add the source-only file",
            "parentCommitId": before_commit,
        }),
    )
    .await;
    let created = ok(
        &router,
        "CreatePullRequest",
        &json!({
            "title": "a change to review",
            "targets": [{
                "repositoryName": repository,
                "sourceReference": "feature",
                "destinationReference": "main",
            }],
            "clientRequestToken": fresh_client_request_token(),
        }),
    )
    .await;
    Fixture {
        router,
        engine,
        repository: repository.to_string(),
        pull_request_id: string_at(&created, "/pullRequest/pullRequestId"),
        after_commit: string_at(&source, "/commitId"),
        before_commit,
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
            .get(&self.repository)
            .expect("the repository the fixture wrote")
            .comments
            .len()
    }

    /// A body for each operation that PLACES a comment at `location`, under a token
    /// no other call has used.
    fn placements(&self, location: &Value) -> Vec<(&'static str, Value)> {
        vec![
            (
                "PostCommentForComparedCommit",
                json!({
                    "repositoryName": self.repository,
                    "beforeCommitId": self.before_commit,
                    "afterCommitId": self.after_commit,
                    "content": "a comment",
                    "location": location,
                    "clientRequestToken": fresh_client_request_token(),
                }),
            ),
            (
                "PostCommentForPullRequest",
                json!({
                    "pullRequestId": self.pull_request_id,
                    "repositoryName": self.repository,
                    "beforeCommitId": self.before_commit,
                    "afterCommitId": self.after_commit,
                    "content": "a comment",
                    "location": location,
                    "clientRequestToken": fresh_client_request_token(),
                }),
            ),
        ]
    }
}

#[tokio::test]
async fn a_location_that_identifies_no_file_asks_for_the_full_path() {
    let f = fixture("comment-locations-on-a-folder").await;
    let before = f.stored_comments();

    // A comment goes on a file, so a location naming anything else names no place a
    // comment can sit. The rows differ along how deep the folder is, which side of
    // the comparison holds it, how the path is spelled, whether a line of the file
    // is named as well, and the case where there is no path at all.
    let rows: Vec<(&str, Value)> = vec![
        (
            "a folder holding files directly",
            json!({ "filePath": "docs" }),
        ),
        (
            "a folder nested inside another",
            json!({ "filePath": "docs/deep" }),
        ),
        (
            "a folder spelled from the tree root",
            json!({ "filePath": "/docs" }),
        ),
        (
            "a folder only the after side holds",
            json!({ "filePath": "src" }),
        ),
        (
            "a nested folder only the after side holds",
            json!({ "filePath": "src/lib" }),
        ),
        (
            "a folder at a line of the after side",
            json!({
                "filePath": "docs",
                "filePosition": 1,
                "relativeFileVersion": "AFTER",
            }),
        ),
        (
            "a folder at a line of the before side",
            json!({
                "filePath": "docs/deep",
                "filePosition": 2,
                "relativeFileVersion": "BEFORE",
            }),
        ),
        (
            "a line of neither side, with no path",
            json!({ "filePosition": 1, "relativeFileVersion": "AFTER" }),
        ),
        ("a position with no path", json!({ "filePosition": 1 })),
    ];
    for (label, location) in rows {
        for (operation, body) in f.placements(&location) {
            let case = format!("{operation} at {label}");
            let (code, message) =
                error_with_message(&f.router, operation, &body, CLIENT_ERROR_STATUS).await;
            assert_eq!(
                code, "PathRequiredException",
                "case {case:?}: expected PathRequiredException, got {code:?} saying {message:?}"
            );
            assert_eq!(
                message, COMMENT_PATH_REQUIRED,
                "case {case:?}: expected message {COMMENT_PATH_REQUIRED:?}, got {message:?}"
            );
            assert_eq!(
                f.stored_comments(),
                before,
                "case {case:?}: a refused write must store nothing, expected {before} comments"
            );
        }
    }
}

#[tokio::test]
async fn a_path_the_comparison_does_not_know_names_itself_in_the_refusal() {
    let f = fixture("comment-locations-absent-paths").await;
    let before = f.stored_comments();

    // A path that names neither a file nor a folder of either side is one the
    // comparison does not know, and the refusal names it so a caller is told WHICH
    // path was rejected. The rows differ along where the missing path sits — beside
    // a stored file, under a folder that does exist, under one that does not — and
    // along the characters it is spelled with.
    for (label, file_path) in [
        ("a file beside a stored one", "docs/absent.txt"),
        ("a file under a stored folder", "docs/deep/absent.md"),
        ("a file under no stored folder", "absent/absent.md"),
        ("a file spelled from the tree root", "/absent.txt"),
        ("a file named in another script", "文書/メモ.txt"),
    ] {
        for (operation, body) in f.placements(&json!({ "filePath": file_path })) {
            let case = format!("{operation} at {label}");
            let (code, message) =
                error_with_message(&f.router, operation, &body, CLIENT_ERROR_STATUS).await;
            assert_eq!(
                code, "PathDoesNotExistException",
                "case {case:?}: expected PathDoesNotExistException, got {code:?} saying \
                 {message:?}"
            );
            // The reported path is the path as the comparison is searched for it,
            // which is the request's own spelling with the leading separator a git
            // tree does not carry removed.
            let expected = path_does_not_exist(file_path.trim_start_matches('/'));
            assert_eq!(
                message, expected,
                "case {case:?}: expected message {expected:?}, got {message:?}"
            );
            assert_eq!(
                f.stored_comments(),
                before,
                "case {case:?}: a refused write must store nothing, expected {before} comments"
            );
        }
    }

    // The positive control: every FILE under those same folders is accepted, so the
    // refusals above are about what the location identifies and not about nesting.
    // Each stored comment reads back through `GetComment` at the location it was
    // posted at.
    let mut stored = before;
    for file_path in ["docs/guide.md", "docs/deep/notes.txt", SOURCE_ONLY_FILE] {
        let location = json!({ "filePath": file_path });
        for (operation, body) in f.placements(&location) {
            let case = format!("{operation} at {file_path}");
            let posted = ok(&f.router, operation, &body).await;
            stored += 1;
            assert_eq!(
                f.stored_comments(),
                stored,
                "case {case:?}: an accepted write must store one comment"
            );
            let comment_id = string_at(&posted, "/comment/commentId");
            let read = ok(
                &f.router,
                "GetComment",
                &json!({ "commentId": comment_id }),
            )
            .await;
            assert_eq!(
                string_at(&read, "/comment/commentId"),
                comment_id,
                "case {case:?}: the stored comment must read back, got {read}"
            );
            assert_eq!(
                posted.pointer("/location"),
                Some(&location),
                "case {case:?}: the location must be reported back unchanged, got {posted}"
            );
        }
    }
}

#[tokio::test]
async fn a_reply_with_no_target_states_the_requirement() {
    let f = fixture("comment-replies-need-a-target").await;
    let parent = {
        let posted = ok(
            &f.router,
            "PostCommentForComparedCommit",
            &json!({
                "repositoryName": f.repository,
                "beforeCommitId": f.before_commit,
                "afterCommitId": f.after_commit,
                "content": "the comment a reply answers",
                "clientRequestToken": fresh_client_request_token(),
            }),
        )
        .await;
        string_at(&posted, "/comment/commentId")
    };
    let before = f.stored_comments();

    // A reply names the comment it answers, so a request that carries no target
    // states the requirement and names nothing. The rows differ along HOW the target
    // is absent — left out, carried empty, carried as nothing but space — and along
    // what else the request carries.
    let rows: Vec<(&str, Value)> = vec![
        (
            "no target member at all",
            json!({ "content": "a reply", "clientRequestToken": fresh_client_request_token() }),
        ),
        (
            "an empty target",
            json!({
                "inReplyTo": "",
                "content": "a reply",
                "clientRequestToken": fresh_client_request_token(),
            }),
        ),
        (
            "a target of nothing but space",
            json!({
                "inReplyTo": "   ",
                "content": "a longer reply",
                "clientRequestToken": fresh_client_request_token(),
            }),
        ),
        (
            "an empty target and no token",
            json!({ "inReplyTo": "", "content": "a reply" }),
        ),
    ];
    for (label, body) in rows {
        let case = format!("PostCommentReply with {label}");
        let (code, message) = error_with_message(
            &f.router,
            "PostCommentReply",
            &body,
            CLIENT_ERROR_STATUS,
        )
        .await;
        assert_eq!(
            code, "CommentIdRequiredException",
            "case {case:?}: expected CommentIdRequiredException, got {code:?} saying {message:?}"
        );
        assert_eq!(
            message, COMMENT_ID_REQUIRED,
            "case {case:?}: expected message {COMMENT_ID_REQUIRED:?}, got {message:?}"
        );
        assert_eq!(
            f.stored_comments(),
            before,
            "case {case:?}: a refused reply must store nothing, expected {before} comments"
        );
    }

    // The positive control: the same reply WITH the target is served and reads back,
    // so the refusals above are about the target and nothing else.
    let posted = ok(
        &f.router,
        "PostCommentReply",
        &json!({
            "inReplyTo": parent,
            "content": "a reply",
            "clientRequestToken": fresh_client_request_token(),
        }),
    )
    .await;
    let reply_id = string_at(&posted, "/comment/commentId");
    let read = ok(
        &f.router,
        "GetComment",
        &json!({ "commentId": reply_id }),
    )
    .await;
    assert_eq!(
        string_at(&read, "/comment/inReplyTo"),
        parent,
        "the stored reply must answer {parent}, got {read}"
    );
}
