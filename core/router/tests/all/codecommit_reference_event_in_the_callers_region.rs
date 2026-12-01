// SPDX-License-Identifier: CC0-1.0

//! A CodeCommit write that moves a reference reaches the SQS target of a rule in the
//! Region the CALLER signed for — on the emulator a client starts, over TLS, with request
//! authentication on.
//!
//! The RULE under test: **an accepted CodeCommit write that leaves a branch reference
//! pointing somewhere new publishes one event onto the default EventBridge bus OF THE
//! REGION the repository lives in, as `source` `aws.codecommit` / `detail-type` `CodeCommit
//! Repository State Change`, naming the repository's ARN in `resources`, and the Region of
//! the publication is that same Region; a call the service refuses moves no reference and
//! publishes nothing.**
//!
//! Why a suite of its own: the sibling suites
//! [`crate::codecommit_repository_state_change_on_a_started_emulator`] and
//! [`crate::codecommit_reference_event_reaches_a_client_pointed_at_the_emulator`] drive the
//! chain in the ONE Region their harness signs for, so nothing there distinguishes "the
//! event is published where the repository lives" from "the event is published in the
//! emulator's first Region". A client signs for whichever Region it is configured with, and
//! the publication crosses two services in-process under the emulator's own credentials —
//! so each hop has a Region to agree on. The rows here differ along exactly that: the
//! Region every call of one wiring is signed for, each with its own repository, queue and
//! rule, all on one running emulator.
//!
//! The legs are the halves of the rule: the write that creates the branch, the
//! fast-forward that moves it, the write refused for a parent the branch has moved past,
//! and the write of that same content against the current tip — whose envelope is the only
//! one that arrives, which is what says the refused write published nothing.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
use crate::query_wire::element;

/// The Regions one wiring each is built in. They differ in partition position and in
/// whether they are the Region this emulator's own first calls happen to be signed for,
/// which is the dimension the rule generalises over.
const REGIONS: &[&str] = &["us-east-1", "us-west-2", "eu-central-1"];

/// What the envelope says about itself, spelled out here rather than imported from the
/// service crate, so a wrong constant in the implementation cannot make this suite pass.
const EVENT_SOURCE: &str = "aws.codecommit";
const REPOSITORY_STATE_CHANGE: &str = "CodeCommit Repository State Change";
const REFERENCE_CREATED: &str = "referenceCreated";
const REFERENCE_UPDATED: &str = "referenceUpdated";
const REFERENCE_TYPE_BRANCH: &str = "branch";
const REFS_HEADS: &str = "refs/heads/";

/// The service principal EventBridge delivers to a queue target as, which is what the
/// queue's own resource policy has to allow, and the condition key such a grant is narrowed
/// by to the deliveries of one rule.
const EVENTS_PRINCIPAL: &str = "events.amazonaws.com";
const SOURCE_ARN_KEY: &str = "aws:SourceArn";

/// The branch and the file every leg writes.
const BRANCH: &str = "main";
const FILE: &str = "seed.txt";

/// The window an envelope must arrive inside, and how often a leg looks again inside it.
///
/// The wait is on the ENVELOPE, looked for again until it is there, so a fast machine never
/// spends the window and nothing here is asserted about how long a delivery took.
const DELIVERY_DEADLINE: Duration = Duration::from_secs(30);
const LOOK_INTERVAL: Duration = Duration::from_millis(100);

/// The receive this suite polls with: "the duration (in seconds) for which the call waits
/// for a message to arrive in the queue before returning"
/// (`ReceiveMessageRequest$WaitTimeSeconds`) — zero, so each look answers with what the
/// queue holds at that instant and the LOOP is what waits.
const SHORT_POLL: u32 = 0;

/// One `X-Amz-Target` RPC call signed for `region`, with whatever status it answered.
fn rpc(
    emulator: &Started,
    region: &str,
    signing_name: &str,
    target: &str,
    content_type: &str,
    body: &Value,
) -> (u16, Value) {
    let headers = [("content-type", content_type), ("x-amz-target", target)];
    let (status, text) = emulator.call_in_region(
        region,
        signing_name,
        "POST",
        "/",
        &headers,
        body.to_string().into_bytes(),
    );
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    (status, parsed)
}

/// The same call, which must answer 200.
fn ok(
    emulator: &Started,
    case: &str,
    region: &str,
    signing_name: &str,
    target: &str,
    content_type: &str,
    body: &Value,
) -> Value {
    let (status, parsed) = rpc(emulator, region, signing_name, target, content_type, body);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from {target}, got {status} with {parsed}; the \
         log:\n{}",
        emulator.log()
    );
    parsed
}

/// One CodeCommit call that must answer 200.
fn codecommit(
    emulator: &Started,
    case: &str,
    region: &str,
    operation: &str,
    body: &Value,
) -> Value {
    ok(
        emulator,
        case,
        region,
        "codecommit",
        &format!("CodeCommit_20150413.{operation}"),
        "application/x-amz-json-1.1",
        body,
    )
}

/// One EventBridge call that must answer 200.
fn events(emulator: &Started, case: &str, region: &str, operation: &str, body: &Value) -> Value {
    ok(
        emulator,
        case,
        region,
        "events",
        &format!("AWSEvents.{operation}"),
        "application/x-amz-json-1.1",
        body,
    )
}

/// One Amazon SQS call that must answer 200.
fn sqs(emulator: &Started, case: &str, region: &str, operation: &str, body: &Value) -> Value {
    ok(
        emulator,
        case,
        region,
        "sqs",
        &format!("AmazonSQS.{operation}"),
        "application/x-amz-json-1.0",
        body,
    )
}

/// The account every ARN of this run carries, read off `sts:GetCallerIdentity`.
fn account(emulator: &Started) -> String {
    let (status, identity) = emulator.call(
        "sts",
        "POST",
        "/",
        &[("content-type", "application/x-www-form-urlencoded")],
        b"Action=GetCallerIdentity&Version=2011-06-15".to_vec(),
    );
    assert_eq!(
        status, 200,
        "expected HTTP 200 from STS GetCallerIdentity, got {status} with {identity}"
    );
    element(&identity, "Account")
}

/// A `PutFile` on `BRANCH` of `repository`, with whatever status it answered.
fn put_file(
    emulator: &Started,
    region: &str,
    repository: &str,
    parent: Option<&str>,
    content: &str,
) -> (u16, Value) {
    let mut body = json!({
        "repositoryName": repository,
        "branchName": BRANCH,
        "filePath": FILE,
        "fileContent": ::aws_smithy_types::base64::encode(content.as_bytes()),
        "commitMessage": "a revision",
    });
    if let Some(parent) = parent {
        body["parentCommitId"] = json!(parent);
    }
    rpc(
        emulator,
        region,
        "codecommit",
        "CodeCommit_20150413.PutFile",
        "application/x-amz-json-1.1",
        &body,
    )
}

/// The same write, which must be accepted; answers the commit id it reported.
fn accepted_put_file(
    emulator: &Started,
    case: &str,
    region: &str,
    repository: &str,
    parent: Option<&str>,
    content: &str,
) -> String {
    let (status, written) = put_file(emulator, region, repository, parent, content);
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from PutFile, got {status} with {written}; the \
         log:\n{}",
        emulator.log()
    );
    written["commitId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no commitId in {written}"))
        .to_string()
}

/// Every envelope waiting on the queue at `url`, deleting what it hands over so a later
/// look reads only what arrived since.
fn drain(emulator: &Started, case: &str, region: &str, url: &str) -> Vec<Value> {
    let received = sqs(
        emulator,
        case,
        region,
        "ReceiveMessage",
        &json!({ "QueueUrl": url, "MaxNumberOfMessages": 10, "WaitTimeSeconds": SHORT_POLL }),
    );
    let messages = received["Messages"].as_array().cloned().unwrap_or_default();
    let mut envelopes = Vec::with_capacity(messages.len());
    for message in &messages {
        let body = message["Body"].as_str().unwrap_or_default();
        envelopes.push(serde_json::from_str::<Value>(body).unwrap_or_else(|error| {
            panic!("case {case:?}: the body is not an event envelope ({error}): {body}")
        }));
        if let Some(handle) = message["ReceiptHandle"].as_str() {
            sqs(
                emulator,
                case,
                region,
                "DeleteMessage",
                &json!({ "QueueUrl": url, "ReceiptHandle": handle }),
            );
        }
    }
    envelopes
}

/// Poll the queue at `url` until ONE envelope has arrived, failing the case at the deadline
/// — and failing it too when a look hands over more than one, since a write publishes
/// exactly one event and every envelope handed over is deleted.
fn delivered_one(emulator: &Started, case: &str, region: &str, url: &str) -> Value {
    let giving_up_at = Instant::now() + DELIVERY_DEADLINE;
    loop {
        let envelopes = drain(emulator, case, region, url);
        assert!(
            envelopes.len() <= 1,
            "case {case:?}: expected one envelope on {url:?}, got {}: {envelopes:?}",
            envelopes.len()
        );
        if let Some(envelope) = envelopes.into_iter().next() {
            return envelope;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: expected an envelope on {url:?} within {DELIVERY_DEADLINE:?}; the \
             log:\n{}",
            emulator.log()
        );
        std::thread::sleep(LOOK_INTERVAL);
    }
}

/// What the envelope of one write must say, read off this run's own calls.
struct Published<'a> {
    case: &'a str,
    region: &'a str,
    account: &'a str,
    repository: &'a str,
    repository_arn: &'a str,
    repository_id: &'a str,
    /// The BARE name of the reference the write moved.
    branch: &'a str,
    event: &'a str,
    commit_id: &'a str,
    old_commit_id: Option<&'a str>,
}

/// Assert the envelope's own members and the `detail` members this suite reads.
fn assert_envelope(envelope: &Value, published: &Published<'_>) {
    let case = published.case;
    for (member, expected) in [
        ("source", EVENT_SOURCE),
        ("detail-type", REPOSITORY_STATE_CHANGE),
        ("region", published.region),
        ("account", published.account),
    ] {
        assert_eq!(
            envelope[member].as_str(),
            Some(expected),
            "case {case:?}: {member} must be {expected:?}, got {envelope}"
        );
    }
    assert_eq!(
        envelope["resources"],
        json!([published.repository_arn]),
        "case {case:?}: the repository ARN must be the one resource, got {envelope}"
    );
    let detail = &envelope["detail"];
    for (member, expected) in [
        ("event", published.event.to_string()),
        ("referenceType", REFERENCE_TYPE_BRANCH.to_string()),
        ("referenceName", published.branch.to_string()),
        (
            "referenceFullName",
            format!("{REFS_HEADS}{}", published.branch),
        ),
        ("commitId", published.commit_id.to_string()),
        ("repositoryName", published.repository.to_string()),
        ("repositoryId", published.repository_id.to_string()),
    ] {
        assert_eq!(
            detail[member].as_str(),
            Some(expected.as_str()),
            "case {case:?}: detail.{member} must be {expected:?}, got {envelope}"
        );
    }
    assert_eq!(
        detail["oldCommitId"].as_str(),
        published.old_commit_id,
        "case {case:?}: detail.oldCommitId must be {:?}, got {envelope}",
        published.old_commit_id
    );
}

/// The wiring one row reads its envelopes through: a repository, and a queue granted the
/// deliveries of the one rule pinned to that repository's ARN.
struct Wiring {
    repository: String,
    repository_arn: String,
    repository_id: String,
    queue_url: String,
}

/// Build that wiring in `region` under `name`, every call signed for it.
fn given_wiring(
    emulator: &Started,
    case: &str,
    region: &str,
    account: &str,
    name: String,
) -> Wiring {
    let created = codecommit(
        emulator,
        case,
        region,
        "CreateRepository",
        &json!({ "repositoryName": &name }),
    );
    let metadata = &created["repositoryMetadata"];
    let repository_arn = metadata["Arn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no repositoryMetadata.Arn in {created}"))
        .to_string();
    let repository_id = metadata["repositoryId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no repositoryMetadata.repositoryId in {created}"))
        .to_string();

    let queue = sqs(
        emulator,
        case,
        region,
        "CreateQueue",
        &json!({ "QueueName": &name }),
    );
    let queue_url = queue["QueueUrl"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueUrl in {queue}"))
        .to_string();
    let attributes = sqs(
        emulator,
        case,
        region,
        "GetQueueAttributes",
        &json!({ "QueueUrl": &queue_url, "AttributeNames": ["QueueArn"] }),
    );
    let queue_arn = attributes["Attributes"]["QueueArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no QueueArn in {attributes}"))
        .to_string();

    // The ARN of the rule this grant admits the deliveries of, as a client CONSTRUCTS it
    // before the rule exists: a rule of the account's default bus.
    let rule_arn = format!("arn:aws:events:{region}:{account}:rule/{name}");
    let policy = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": EVENTS_PRINCIPAL },
            "Action": "sqs:SendMessage",
            "Resource": &queue_arn,
            "Condition": { "ArnEquals": { SOURCE_ARN_KEY: &rule_arn } },
        }],
    })
    .to_string();
    sqs(
        emulator,
        case,
        region,
        "SetQueueAttributes",
        &json!({ "QueueUrl": &queue_url, "Attributes": { "Policy": policy } }),
    );

    let pattern = json!({
        "source": [EVENT_SOURCE],
        "detail-type": [REPOSITORY_STATE_CHANGE],
        "resources": [&repository_arn],
    });
    events(
        emulator,
        case,
        region,
        "PutRule",
        &json!({ "Name": &name, "State": "ENABLED", "EventPattern": pattern.to_string() }),
    );
    let targets = events(
        emulator,
        case,
        region,
        "PutTargets",
        &json!({
            "Rule": &name,
            "Targets": [{ "Id": "sqs-target", "Arn": &queue_arn }],
        }),
    );
    assert_eq!(
        targets["FailedEntryCount"],
        json!(0),
        "case {case:?}: PutTargets reported a failed entry: {targets}"
    );

    Wiring {
        repository: name,
        repository_arn,
        repository_id,
        queue_url,
    }
}

/// RULE: on the emulator a client starts, an accepted CodeCommit write that moves a
/// reference is published onto the default bus OF THE REGION the repository lives in and
/// delivered to the SQS target of a rule there, whichever Region the caller signed for; a
/// write refused for a stale parent publishes nothing.
#[test]
fn a_reference_write_reaches_the_queue_of_the_region_the_caller_signed_for() {
    let emulator = Started::start();
    let account = account(&emulator);

    for region in REGIONS {
        let region = *region;
        let setup = format!("the wiring in {region}");
        let wiring = given_wiring(
            &emulator,
            &setup,
            region,
            &account,
            format!("reference-events-{region}"),
        );

        // The branch-creating write: the positive control for the whole chain.
        let created_case = format!("the write that creates the branch in {region}");
        let seed = accepted_put_file(
            &emulator,
            &created_case,
            region,
            &wiring.repository,
            None,
            "seed\n",
        );
        let envelope = delivered_one(&emulator, &created_case, region, &wiring.queue_url);
        assert_envelope(
            &envelope,
            &Published {
                case: &created_case,
                region,
                account: &account,
                repository: &wiring.repository,
                repository_arn: &wiring.repository_arn,
                repository_id: &wiring.repository_id,
                branch: BRANCH,
                event: REFERENCE_CREATED,
                commit_id: &seed,
                old_commit_id: None,
            },
        );

        // A fast-forward write, which moves the reference it already held.
        let updated_case = format!("a fast-forward write in {region}");
        let tip = accepted_put_file(
            &emulator,
            &updated_case,
            region,
            &wiring.repository,
            Some(&seed),
            "the current tip\n",
        );
        let envelope = delivered_one(&emulator, &updated_case, region, &wiring.queue_url);
        assert_envelope(
            &envelope,
            &Published {
                case: &updated_case,
                region,
                account: &account,
                repository: &wiring.repository,
                repository_arn: &wiring.repository_arn,
                repository_id: &wiring.repository_id,
                branch: BRANCH,
                event: REFERENCE_UPDATED,
                commit_id: &tip,
                old_commit_id: Some(&seed),
            },
        );

        // A write naming the parent the branch has already left behind is refused.
        let refused_case = format!("a write naming a parent the branch has moved past in {region}");
        let (status, refused) = put_file(
            &emulator,
            region,
            &wiring.repository,
            Some(&seed),
            "content offered twice\n",
        );
        assert_eq!(
            status, 400,
            "case {refused_case:?}: a stale parentCommitId must be refused, got {status} with \
             {refused}; the log:\n{}",
            emulator.log()
        );
        let code = refused["__type"].as_str().unwrap_or_default();
        assert!(
            code.ends_with("ParentCommitIdOutdatedException"),
            "case {refused_case:?}: expected ParentCommitIdOutdatedException, got {code:?} with \
             {refused}"
        );

        // The same content against the CURRENT tip is accepted, and its envelope is the only
        // one that arrives: the refused write moved no reference, so it published nothing.
        let released_case = format!("the same content committed against the tip in {region}");
        let released = accepted_put_file(
            &emulator,
            &released_case,
            region,
            &wiring.repository,
            Some(&tip),
            "content offered twice\n",
        );
        let envelope = delivered_one(&emulator, &released_case, region, &wiring.queue_url);
        assert_envelope(
            &envelope,
            &Published {
                case: &released_case,
                region,
                account: &account,
                repository: &wiring.repository,
                repository_arn: &wiring.repository_arn,
                repository_id: &wiring.repository_id,
                branch: BRANCH,
                event: REFERENCE_UPDATED,
                commit_id: &released,
                old_commit_id: Some(&tip),
            },
        );
        let nothing = drain(&emulator, &refused_case, region, &wiring.queue_url);
        assert!(
            nothing.is_empty(),
            "case {refused_case:?}: the refused write must publish nothing, got {nothing:?}"
        );
    }
}

/// The second branch the merge row writes, and the file the commit on it adds.
const FEATURE: &str = "feature";
const EXTRA_FILE: &str = "extra.txt";

/// RULE (the same one, over the other write faces): every write the service accepts that
/// leaves a reference pointing somewhere new publishes exactly one event for the reference
/// IT moved — including the writes that move a reference without naming a file, a branch
/// created at another branch's tip and a branch moved by a MERGE of another into it.
///
/// The rows are the write faces: `CreateBranch`, `CreateCommit` and
/// `MergeBranchesByFastForward` beside the `PutFile` the sibling test above drives, each
/// read off the one queue of one rule, so a face that publishes nothing leaves its row's
/// envelope missing.
#[test]
fn every_face_that_moves_a_reference_publishes_that_references_own_event() {
    let region = "us-west-2";
    let emulator = Started::start();
    let account = account(&emulator);
    let setup = "the wiring the write faces are read through";
    let wiring = given_wiring(
        &emulator,
        setup,
        region,
        &account,
        "reference-events-write-faces".to_string(),
    );

    // The branch-creating write, so there is a commit the other faces work from.
    let seed_case = "the repository's first commit";
    let seed = accepted_put_file(
        &emulator,
        seed_case,
        region,
        &wiring.repository,
        None,
        "seed\n",
    );
    let envelope = delivered_one(&emulator, seed_case, region, &wiring.queue_url);
    assert_envelope(
        &envelope,
        &Published {
            case: seed_case,
            region,
            account: &account,
            repository: &wiring.repository,
            repository_arn: &wiring.repository_arn,
            repository_id: &wiring.repository_id,
            branch: BRANCH,
            event: REFERENCE_CREATED,
            commit_id: &seed,
            old_commit_id: None,
        },
    );

    // A reference the repository did not hold, at the first branch's tip.
    let branched_case = "a branch created at another branch's tip";
    codecommit(
        &emulator,
        branched_case,
        region,
        "CreateBranch",
        &json!({
            "repositoryName": &wiring.repository,
            "branchName": FEATURE,
            "commitId": &seed,
        }),
    );
    let envelope = delivered_one(&emulator, branched_case, region, &wiring.queue_url);
    assert_envelope(
        &envelope,
        &Published {
            case: branched_case,
            region,
            account: &account,
            repository: &wiring.repository,
            repository_arn: &wiring.repository_arn,
            repository_id: &wiring.repository_id,
            branch: FEATURE,
            event: REFERENCE_CREATED,
            commit_id: &seed,
            old_commit_id: None,
        },
    );

    // A commit on that branch through the face that takes a whole file set.
    let committed_case = "a commit written through CreateCommit";
    let written = codecommit(
        &emulator,
        committed_case,
        region,
        "CreateCommit",
        &json!({
            "repositoryName": &wiring.repository,
            "branchName": FEATURE,
            "parentCommitId": &seed,
            "commitMessage": "another file",
            "putFiles": [{
                "filePath": EXTRA_FILE,
                "fileContent": ::aws_smithy_types::base64::encode(b"extra\n"),
            }],
        }),
    );
    let feature_tip = written["commitId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {committed_case:?}: no commitId in {written}"))
        .to_string();
    let envelope = delivered_one(&emulator, committed_case, region, &wiring.queue_url);
    assert_envelope(
        &envelope,
        &Published {
            case: committed_case,
            region,
            account: &account,
            repository: &wiring.repository,
            repository_arn: &wiring.repository_arn,
            repository_id: &wiring.repository_id,
            branch: FEATURE,
            event: REFERENCE_UPDATED,
            commit_id: &feature_tip,
            old_commit_id: Some(&seed),
        },
    );

    // The merge that moves the FIRST branch to that tip: the reference the write moves is
    // the target branch, and the commit it now points at is the one the merge reported.
    let merged_case = "the branch a fast-forward merge moves";
    let merged = codecommit(
        &emulator,
        merged_case,
        region,
        "MergeBranchesByFastForward",
        &json!({
            "repositoryName": &wiring.repository,
            "sourceCommitSpecifier": FEATURE,
            "destinationCommitSpecifier": BRANCH,
            "targetBranch": BRANCH,
        }),
    );
    let merge_commit = merged["commitId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {merged_case:?}: no commitId in {merged}"))
        .to_string();
    assert_eq!(
        merge_commit, feature_tip,
        "case {merged_case:?}: a fast-forward merge leaves the target at the source's tip, \
         got {merge_commit:?} for a source at {feature_tip:?}"
    );
    let envelope = delivered_one(&emulator, merged_case, region, &wiring.queue_url);
    assert_envelope(
        &envelope,
        &Published {
            case: merged_case,
            region,
            account: &account,
            repository: &wiring.repository,
            repository_arn: &wiring.repository_arn,
            repository_id: &wiring.repository_id,
            branch: BRANCH,
            event: REFERENCE_UPDATED,
            commit_id: &merge_commit,
            old_commit_id: Some(&seed),
        },
    );
    let nothing = drain(&emulator, merged_case, region, &wiring.queue_url);
    assert!(
        nothing.is_empty(),
        "case {merged_case:?}: each write publishes one event and no more, got {nothing:?}"
    );
}
