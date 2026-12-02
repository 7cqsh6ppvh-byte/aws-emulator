// SPDX-License-Identifier: CC0-1.0

//! What a CodeCommit write REFUSED for a stale `parentCommitId` leaves behind — nothing —
//! read through the whole mounted service set, the one `core/router/src/lib.rs` assembles
//! for the binary.
//!
//! The RULE under test: **a write that names a `parentCommitId` which is no longer the
//! branch's tip is refused with `ParentCommitIdOutdatedException` (HTTP 400) carrying that
//! error's documented sentence group, and because the call is refused it changes NOTHING a
//! later caller sees: the branch still points at the commit it pointed at, the path the
//! refused call named is exactly as it was, and no `CodeCommit Repository State Change`
//! event is published for it — while the next ACCEPTED write on the same branch publishes
//! its own, which is what says the queue was reachable the whole time.**
//!
//! Each row is one write FACE that names `parentCommitId` and models that refusal
//! (`smithy_query(query="operation", operation="PutFile,DeleteFile,CreateCommit")`: every
//! one of the three carries `parentCommitId` and lists `ParentCommitIdOutdatedException`
//! among its errors), and the three differ in what the refused call would have DONE: add a
//! path that does not exist yet, commit a whole file entry list, or remove the path the
//! branch holds. So the rule is asserted over the class of refused reference writes rather
//! than over the one operation an instance of it was reported on.
//!
//! The eventing half of the rule is not in the Smithy model — it models the control plane
//! only — so every `detail` member asserted here is asserted against what this run's own
//! calls reported: the commit ids come from each write's own answer and the repository's
//! ARN and name from `CreateRepository`.
//!
//! Three crates have to agree for the rule to hold — CodeCommit publishes an accepted
//! write and withholds a refused one, EventBridge matches the envelope against the
//! installed pattern, and Amazon SQS holds what was handed over — so the suite lives here
//! rather than in any one of them. The sibling suite
//! [`crate::codecommit_reference_write_publishes_a_repository_state_change`] owns the
//! positive side of the same chain (which envelope an ACCEPTED write of each class
//! publishes); this one owns what a REFUSED write leaves, including the refusal's own
//! wording and what a later read of the branch and of the path reports.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::{authorization, router};

/// The Region the whole wiring lives in: the repository, the bus, the rule and its queue.
const REGION: &str = "us-west-2";

/// CodeCommit's `X-Amz-Target` prefix and its signing name.
const CODECOMMIT_TARGET_PREFIX: &str = "CodeCommit_20150413";
const CODECOMMIT_SIGNING_NAME: &str = "codecommit";

/// What the envelope says about itself, spelled out here rather than imported from the
/// service crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.codecommit";
const REPOSITORY_STATE_CHANGE: &str = "CodeCommit Repository State Change";
const REFERENCE_UPDATED: &str = "referenceUpdated";
const REFERENCE_TYPE_BRANCH: &str = "branch";
const REFS_HEADS: &str = "refs/heads/";

/// The error code a write naming a parent the branch has moved past is refused with, and
/// the sentence group AWS words that refusal in: FIXED text, carrying nothing of the
/// request — neither the stale id, nor the branch, nor the repository.
const PARENT_COMMIT_ID_OUTDATED: &str = "ParentCommitIdOutdatedException";
const PARENT_COMMIT_ID_OUTDATED_MESSAGE: &str = "The parent commit ID is not valid because \
     it is not the current tip of the branch. You must provide the commit ID for the tip of \
     the branch. The most common reason for this error is that your local repository is not \
     synchronized to the latest changes in the AWS CodeCommit repository. Either synchronize \
     your local repo by using the git pull command, or use GetBranch to retrieve the latest \
     commit ID for the branch, and then try again.";

/// The error code a read of a path no commit holds is refused with; the message that read
/// carries names the path the request asked for.
const FILE_DOES_NOT_EXIST: &str = "FileDoesNotExistException";

/// The service principal EventBridge delivers to a queue target as, which is what that
/// queue's own resource policy has to allow.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";

/// The branch every row writes, the file it seeds, and what the seeded file holds at the
/// tip the refused call has already left behind.
const BRANCH: &str = "main";
const SEEDED_FILE: &str = "README.md";
const TIP_CONTENT: &str = "the current tip\n";

/// How many times a leg looks at a queue before calling an envelope undelivered, and the
/// long poll each look makes.
///
/// The loop ends as soon as the envelopes are there, so a fast machine never spends the
/// budget and a loaded one is not failed by it.
const POLLS: usize = 30;
const WAIT_TIME_SECONDS: u32 = 1;

/// One `X-Amz-Target` RPC call, with whatever status it answered.
async fn rpc_answered(
    router: &MultiServiceRouter,
    signing_name: &str,
    target_prefix: &str,
    content_type: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name, REGION))
        .header("content-type", content_type)
        .header("x-amz-target", format!("{target_prefix}.{operation}"))
        .body(Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The same call, which must answer 200.
async fn rpc(
    router: &MultiServiceRouter,
    case: &str,
    signing_name: &str,
    target_prefix: &str,
    content_type: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = rpc_answered(
        router,
        signing_name,
        target_prefix,
        content_type,
        operation,
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {signing_name} {operation}, got {status} with \
         {parsed}"
    );
    parsed
}

/// One CodeCommit call (`awsJson1_1`, `CodeCommit_20150413.<Operation>`) that must answer
/// 200.
async fn codecommit(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    rpc(
        router,
        case,
        CODECOMMIT_SIGNING_NAME,
        CODECOMMIT_TARGET_PREFIX,
        "application/x-amz-json-1.1",
        operation,
        body,
    )
    .await
}

/// One CodeCommit call with whatever status it answered: what a REFUSED call is read by.
async fn codecommit_answered(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    rpc_answered(
        router,
        CODECOMMIT_SIGNING_NAME,
        CODECOMMIT_TARGET_PREFIX,
        "application/x-amz-json-1.1",
        operation,
        body,
    )
    .await
}

/// One EventBridge call that must answer 200.
async fn events(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "events",
        "AWSEvents",
        "application/x-amz-json-1.1",
        operation,
        body,
    )
    .await
}

/// One Amazon SQS call that must answer 200.
async fn sqs(router: &MultiServiceRouter, case: &str, operation: &str, body: &Value) -> Value {
    rpc(
        router,
        case,
        "sqs",
        "AmazonSQS",
        "application/x-amz-json-1.0",
        operation,
        body,
    )
    .await
}

/// The repository, the queue and the rule one row is read through: a repository of its own,
/// a queue carrying the grant a rule's target needs, and an ENABLED rule pinned to that
/// repository's ARN with the queue as its only target.
///
/// Answers the repository's ARN and the url of the queue its events are read off.
async fn given_wiring(router: &MultiServiceRouter, case: &str, name: &str) -> (String, String) {
    let created = codecommit(
        router,
        case,
        "CreateRepository",
        &json!({ "repositoryName": name }),
    )
    .await;
    let repository_arn = created["repositoryMetadata"]["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no repositoryMetadata.Arn in {created}"))
        .to_string();

    let queue = sqs(router, case, "CreateQueue", &json!({ "QueueName": name })).await;
    let url = queue["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {queue}"))
        .to_string();
    let attributes = sqs(
        router,
        case,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &url, "AttributeNames": ["QueueArn"] }),
    )
    .await;
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
        }],
    })
    .to_string();
    sqs(
        router,
        case,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &url, "Attributes": { "Policy": policy } }),
    )
    .await;

    let pattern = json!({
        "source": [EVENT_SOURCE],
        "detail-type": [REPOSITORY_STATE_CHANGE],
        "resources": [&repository_arn],
    });
    events(
        router,
        case,
        "PutRule",
        &json!({ "Name": name, "State": "ENABLED", "EventPattern": pattern.to_string() }),
    )
    .await;
    let targets = events(
        router,
        case,
        "PutTargets",
        &json!({
            "Rule": name,
            "Targets": [{ "Id": format!("{name}-target"), "Arn": &queue_arn }],
        }),
    )
    .await;
    assert_eq!(
        targets["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutTargets reported a failed entry: {targets}"
    );
    (repository_arn, url)
}

/// Every envelope waiting on the queue at `url`, deleting what it hands over so a later
/// look reads only what arrived since.
async fn drain(router: &MultiServiceRouter, case: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        router,
        case,
        "ReceiveMessage",
        &json!({
            "QueueUrl": url,
            "MaxNumberOfMessages": 10,
            "WaitTimeSeconds": WAIT_TIME_SECONDS,
        }),
    )
    .await;
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::with_capacity(messages.len());
    for message in &messages {
        let body = message["Body"].as_str().unwrap_or_default();
        envelopes.push(serde_json::from_str::<Value>(body).unwrap_or_else(|error| {
            panic!("case {case:?}: the message body is not an event envelope ({error}): {body}")
        }));
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                router,
                case,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            )
            .await;
        }
    }
    envelopes
}

/// Poll the queue at `url` until `wanted` envelopes have arrived or the looks run out.
///
/// The leg waits for the ENVELOPES rather than for a span: one not delivered yet is looked
/// for again, and one that is never delivered leaves the collection short, which is what
/// the caller asserts on.
async fn delivered(router: &MultiServiceRouter, case: &str, url: &str, wanted: usize) -> Vec<Value> {
    let mut arrived: Vec<Value> = Vec::new();
    for _ in 0..POLLS {
        if arrived.len() >= wanted {
            break;
        }
        arrived.extend(drain(router, case, url).await);
    }
    arrived
}

/// A `PutFile` of `content` at `path` on [`BRANCH`], with whatever status it answered.
async fn put_file_answered(
    router: &MultiServiceRouter,
    repository: &str,
    path: &str,
    parent: Option<&str>,
    content: &str,
) -> (u16, Value) {
    let mut body = json!({
        "repositoryName": repository,
        "branchName": BRANCH,
        "filePath": path,
        "fileContent": ::aws_smithy_types::base64::encode(content.as_bytes()),
        "commitMessage": "a revision",
    });
    if let Some(parent) = parent {
        body["parentCommitId"] = json!(parent);
    }
    codecommit_answered(router, "PutFile", &body).await
}

/// The same write, which must be accepted; answers the commit id it reported.
async fn put_file(
    router: &MultiServiceRouter,
    case: &str,
    repository: &str,
    path: &str,
    parent: Option<&str>,
    content: &str,
) -> String {
    let (status, written) = put_file_answered(router, repository, path, parent, content).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from PutFile, got {status} with {written}"
    );
    written["commitId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no commitId in {written}"))
        .to_string()
}

/// Which write face a row refuses, and what the refused call would have done to the branch
/// it names.
#[derive(Debug, Clone, Copy)]
enum Refused {
    /// `PutFile` adding a path the branch does not hold.
    PutFile { path: &'static str },
    /// `CreateCommit` adding a path the branch does not hold, as one `putFiles` entry.
    CreateCommit { path: &'static str },
    /// `DeleteFile` removing the path the branch DOES hold.
    DeleteFile,
}

impl Refused {
    /// The path the refused call names.
    fn path(self) -> &'static str {
        match self {
            Self::PutFile { path } | Self::CreateCommit { path } => path,
            Self::DeleteFile => SEEDED_FILE,
        }
    }

    /// The operation and the body of the call, naming `parent` as its `parentCommitId`.
    fn call(self, repository: &str, parent: &str) -> (&'static str, Value) {
        match self {
            Self::PutFile { path } => (
                "PutFile",
                json!({
                    "repositoryName": repository,
                    "branchName": BRANCH,
                    "filePath": path,
                    "fileContent": ::aws_smithy_types::base64::encode(b"a stale write\n"),
                    "commitMessage": "a write against a parent left behind",
                    "parentCommitId": parent,
                }),
            ),
            Self::CreateCommit { path } => (
                "CreateCommit",
                json!({
                    "repositoryName": repository,
                    "branchName": BRANCH,
                    "parentCommitId": parent,
                    "commitMessage": "a commit against a parent left behind",
                    "putFiles": [{
                        "filePath": path,
                        "fileContent": ::aws_smithy_types::base64::encode(b"a stale write\n"),
                    }],
                }),
            ),
            Self::DeleteFile => (
                "DeleteFile",
                json!({
                    "repositoryName": repository,
                    "branchName": BRANCH,
                    "filePath": SEEDED_FILE,
                    "parentCommitId": parent,
                    "commitMessage": "a removal against a parent left behind",
                }),
            ),
        }
    }
}

/// `GetFile` of `path` at the branch's tip, with whatever status it answered.
async fn get_file(router: &MultiServiceRouter, repository: &str, path: &str) -> (u16, Value) {
    codecommit_answered(
        router,
        "GetFile",
        &json!({
            "repositoryName": repository,
            "commitSpecifier": BRANCH,
            "filePath": path,
        }),
    )
    .await
}

/// Assert that the envelope of ONE accepted write is the envelope it owes: the class of the
/// write, the reference in both of its forms, the commit it now points at and the one it
/// pointed at before — each read off this run's own calls.
fn assert_accepted_envelope(
    case: &str,
    envelope: &Value,
    repository: &str,
    repository_arn: &str,
    commit_id: &str,
    old_commit_id: &str,
) {
    for (member, expected) in [
        ("source", EVENT_SOURCE),
        ("detail-type", REPOSITORY_STATE_CHANGE),
    ] {
        assert_eq!(
            envelope[member].as_str(),
            Some(expected),
            "case {case:?}: {member} must be {expected:?}, got {envelope}"
        );
    }
    assert_eq!(
        envelope["resources"],
        json!([repository_arn]),
        "case {case:?}: the repository ARN must be the one resource, got {envelope}"
    );
    let detail = &envelope["detail"];
    for (member, expected) in [
        ("event", REFERENCE_UPDATED.to_string()),
        ("referenceType", REFERENCE_TYPE_BRANCH.to_string()),
        ("referenceName", BRANCH.to_string()),
        ("referenceFullName", format!("{REFS_HEADS}{BRANCH}")),
        ("commitId", commit_id.to_string()),
        ("oldCommitId", old_commit_id.to_string()),
        ("repositoryName", repository.to_string()),
    ] {
        assert_eq!(
            detail[member].as_str(),
            Some(expected.as_str()),
            "case {case:?}: detail.{member} must be {expected:?}, got {envelope}"
        );
    }
}

/// RULE: a write naming a `parentCommitId` the branch has moved past is refused with
/// `ParentCommitIdOutdatedException` (400) and its documented sentence group, leaves the
/// branch's tip and the path it named exactly as they were, and publishes no repository
/// state-change event — while the accepted write that follows it on the same wiring
/// publishes its own.
#[tokio::test]
async fn a_write_refused_for_a_stale_parent_changes_nothing_and_publishes_nothing() {
    let router = router();
    // One row per write face that names `parentCommitId`, differing in what the refused
    // call would have done: add a new path, commit a file entry list, remove a held path.
    let rows = [
        (
            "PutFile against a parent the branch has moved past",
            "stale-parent-put-file",
            Refused::PutFile {
                path: "added-by-a-stale-write.txt",
            },
        ),
        (
            "CreateCommit against a parent the branch has moved past",
            "stale-parent-create-commit",
            Refused::CreateCommit {
                path: "committed-by-a-stale-write.txt",
            },
        ),
        (
            "DeleteFile against a parent the branch has moved past",
            "stale-parent-delete-file",
            Refused::DeleteFile,
        ),
    ];

    for (case, name, refused) in rows {
        let (repository_arn, queue_url) = given_wiring(&router, case, name).await;

        // Two accepted writes, so the branch has a tip and a tip it has already left
        // behind — and their envelopes, which say the wiring is live before anything is
        // refused.
        let seed = put_file(&router, case, name, SEEDED_FILE, None, "seed\n").await;
        let tip = put_file(&router, case, name, SEEDED_FILE, Some(&seed), TIP_CONTENT).await;
        let accepted = delivered(&router, case, &queue_url, 2).await;
        assert_eq!(
            accepted.len(),
            2,
            "case {case:?}: the two accepted writes must publish two envelopes, got \
             {accepted:?}"
        );

        // The refused call: the parent it names is the commit the branch has left behind.
        let (operation, body) = refused.call(name, &seed);
        let (status, answer) = codecommit_answered(&router, operation, &body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: a stale parentCommitId must be refused, got {status} with {answer}"
        );
        let code = answer["__type"].as_str().unwrap_or_default();
        assert!(
            code.ends_with(PARENT_COMMIT_ID_OUTDATED),
            "case {case:?}: expected {PARENT_COMMIT_ID_OUTDATED}, got {code:?} with {answer}"
        );
        assert_eq!(
            answer["message"].as_str(),
            Some(PARENT_COMMIT_ID_OUTDATED_MESSAGE),
            "case {case:?}: the refusal must carry its documented message, got {answer}"
        );

        // The reference did not move.
        let branch = codecommit(
            &router,
            case,
            "GetBranch",
            &json!({ "repositoryName": name, "branchName": BRANCH }),
        )
        .await;
        assert_eq!(
            branch["branch"]["commitId"].as_str(),
            Some(tip.as_str()),
            "case {case:?}: the branch must still point at {tip:?}, got {branch}"
        );

        // And the path the refused call named is as it was: a path it would have added is
        // still absent, with the message that read is refused with, and the path it would
        // have removed still holds what the tip wrote.
        let path = refused.path();
        let (status, read) = get_file(&router, name, path).await;
        match refused {
            Refused::PutFile { .. } | Refused::CreateCommit { .. } => {
                assert_eq!(
                    status, 400,
                    "case {case:?}: {path:?} must not exist after the refusal, got {status} \
                     with {read}"
                );
                let code = read["__type"].as_str().unwrap_or_default();
                assert!(
                    code.ends_with(FILE_DOES_NOT_EXIST),
                    "case {case:?}: expected {FILE_DOES_NOT_EXIST} for {path:?}, got {code:?} \
                     with {read}"
                );
                assert_eq!(
                    read["message"].as_str(),
                    Some(format!("Could not find path {path}").as_str()),
                    "case {case:?}: the read of {path:?} must name the path it looked for, got \
                     {read}"
                );
            }
            Refused::DeleteFile => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: {path:?} must still be there after the refusal, got \
                     {status} with {read}"
                );
                assert_eq!(
                    read["fileContent"].as_str(),
                    Some(::aws_smithy_types::base64::encode(TIP_CONTENT.as_bytes()).as_str()),
                    "case {case:?}: {path:?} must still hold what the tip wrote, got {read}"
                );
            }
        }

        // The next accepted write on the same branch publishes its own envelope, and that
        // envelope is the ONLY one on the queue: the queue was reachable the whole time, so
        // the refused call's silence is a publication withheld rather than a wiring that
        // delivers nothing.
        let released = put_file(&router, case, name, SEEDED_FILE, Some(&tip), "released\n").await;
        let envelopes = delivered(&router, case, &queue_url, 1).await;
        assert_eq!(
            envelopes.len(),
            1,
            "case {case:?}: exactly the accepted write's envelope must arrive, got {envelopes:?}"
        );
        assert_accepted_envelope(case, &envelopes[0], name, &repository_arn, &released, &tip);
        let nothing = drain(&router, case, &queue_url).await;
        assert!(
            nothing.is_empty(),
            "case {case:?}: the refused call must publish nothing, got {nothing:?}"
        );
    }
}
