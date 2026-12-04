// SPDX-License-Identifier: CC0-1.0

//! What a call about ONE task answers when the task identifier is malformed, when the task
//! has STOPPED, and when the agent's signal about it arrives late — driven end to end over
//! the shared wire harness in [`crate::ecs_wire`].
//!
//! # The rules under test
//!
//! > A `task` identifier has a SHAPE, and the shape is a property of the request alone, so it
//! > is judged before the identifier is resolved: both forms the member documents ("the task
//! > ID or full ARN of the task") end in the id, an id is of one of the two lengths a UUID is
//! > written in, and an identifier ending in the `/` separator names no id at all. Each is
//! > refused HTTP 400 `InvalidParameterException` with its own fixed sentence — `taskId length
//! > should be one of [32,36]`, `Invalid identifier: ARN ends with a separator`, `Invalid
//! > service in ARN` for a value spelled as an ARN of another service's namespace — which is
//! > what lets a client tell "you sent a malformed identifier", never worth retrying, from
//! > "that task is gone", which is benign. The message a stop carries is bounded the same
//! > way, before the stop is made.
//!
//! > A task that has STOPPED has no tag set to read or write: its tags went with the stop
//! > ("Any tags associated with the task will be deleted"), so a tagging call on its ARN is
//! > refused HTTP 400 `InvalidParameterException` / `The specified task is stopped. Specify a
//! > running task and try again.` — never answered with an empty list, which a client cannot
//! > tell from an untagged live task. A still-running sibling's tags stay readable.
//!
//! > `SubmitTaskStateChange` is the AGENT's signal api and the agent delivers at least once,
//! > so a signal naming a stage the task is already at or has passed — every signal at all,
//! > once it has reached the terminal `STOPPED` — is ABSORBED: HTTP 200 with an
//! > acknowledgment, and the task left exactly where it was. A signal that names a stage the
//! > task has NOT reached still moves it.
//!
//! # What the rows span
//!
//! The identifier rows differ along the FORM the value takes (a bare id, a full ARN), along
//! how its length misses the two a task id has (one character short, one character long, far
//! short, far long), along the separator it ends with, and along the well-formed values that
//! must still resolve — the real task's own id and ARN, and ids of each accepted length that
//! name no task. The stop-message rows walk the published bound and one character past it.
//! The tagging rows cover each of the three tagging calls against a stopped task and against
//! its running sibling, and the absorbed-signal rows every stage of the task lifecycle.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cluster_with_capacity, count, list, ok, poll_until, refusal, service, string, ACCOUNT,
    SIGNED_REGION,
};
use crate::task_lifecycle::container;

/// The cluster every task of this suite runs in.
const CLUSTER: &str = "taskstaterefusals";

/// The family they run.
const FAMILY: &str = "taskstatefamily";

/// Its one container.
const CONTAINER: &str = "app";

/// The modelled error a client fault of these operations takes.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The sentence a `task` whose id is of neither length a task id has is refused with. The two
/// lengths are the forms a UUID is written in: the 32 hexadecimal digits alone, and the
/// 36-character hyphenated spelling.
const TASK_ID_LENGTH: &str = "taskId length should be one of [32,36]";

/// The sentence an identifier that ends with the separator its segments are divided by is
/// refused with.
const TRAILING_SEPARATOR: &str = "Invalid identifier: ARN ends with a separator";

/// The sentence a value spelled as an ARN of ANOTHER service's namespace is refused with: the
/// ARN form of a `task` member is an ARN of Amazon ECS, so such a value is neither form the
/// member documents.
const INVALID_SERVICE_IN_ARN: &str = "Invalid service in ARN";

/// The sentence a well-formed identifier that names no task of the cluster is refused with —
/// the answer a malformed one must NOT reach.
const TASK_NOT_FOUND: &str = "The referenced task was not found";

/// The sentence a tagging call on a STOPPED task's ARN is refused with.
const TASK_STOPPED: &str = "The specified task is stopped. Specify a running task and try again.";

/// The published bound on the message a stop carries, and the sentence a longer one earns —
/// the bound Amazon ECS names in that sentence, which is the stop member's own and not the
/// agent plane's.
const MAX_REASON: usize = 1024;
const REASON_TOO_LONG: &str = "reason longer than 1024.";

/// What the agent plane answers a signal it has taken with.
const ACK: &str = "ACK";

/// A container definition whose program runs for longer than this suite takes, so a task of
/// it stays live until a row stops it rather than on any assumption about how fast the host
/// runs.
fn long_running_container() -> Value {
    let mut definition = container(CONTAINER, "public.ecr.aws/nginx/nginx:latest");
    definition["command"] = json!(["sleep", "infinity"]);
    definition
}

/// A router holding one cluster with capacity and one revision of [`FAMILY`].
async fn fixture() -> MultiServiceRouter {
    let router = service();
    cluster_with_capacity(&router, CLUSTER, "fixture").await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "containerDefinitions": [long_running_container()],
        }),
        "fixture",
    )
    .await;
    router
}

/// Run `count` tasks of [`FAMILY`], carrying `tags`, and answer their ARNs.
async fn run_tasks(
    router: &MultiServiceRouter,
    tasks: i64,
    tags: &[(&str, &str)],
    case: &str,
) -> Vec<String> {
    let mut request = json!({
        "cluster": CLUSTER,
        "taskDefinition": FAMILY,
        "count": tasks,
    });
    if !tags.is_empty() {
        request["tags"] = Value::Array(
            tags.iter()
                .map(|(key, value)| json!({ "key": key, "value": value }))
                .collect(),
        );
    }
    let body = ok(router, "RunTask", request, case).await;
    let placed = list(&body, "tasks", case);
    assert_eq!(
        placed.len(),
        tasks as usize,
        "case {case:?}: expected {tasks} task(s) placed, got {body}"
    );
    placed
        .iter()
        .map(|task| string(task, "taskArn", case))
        .collect()
}

/// Read ONE task back through `DescribeTasks`.
async fn describe_task(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task back, got {body}"))
}

/// The id part of a task ARN: its last segment.
fn task_id(task_arn: &str) -> String {
    task_arn
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// Stop `task_arn` and wait until the stop the clock owes has landed.
async fn stopped(router: &MultiServiceRouter, task_arn: &str, case: &str) {
    ok(
        router,
        "StopTask",
        json!({ "cluster": CLUSTER, "task": task_arn, "reason": "the suite's stop" }),
        case,
    )
    .await;
    poll_until(
        case,
        "the task to reach STOPPED",
        || describe_task(router, task_arn, case),
        |task| task["lastStatus"] == json!("STOPPED"),
    )
    .await;
}

#[tokio::test]
async fn a_malformed_task_identifier_is_refused_as_one_rather_than_as_a_missing_task() {
    let router = fixture().await;
    let live = run_tasks(&router, 1, &[], "the task to stop").await;
    let task_arn = live[0].clone();
    let id = task_id(&task_arn);
    assert_eq!(
        id.chars().count(),
        32,
        "the ids this service mints are the 32-character form, got {id:?}"
    );

    // Each way an identifier can be the wrong SHAPE, in both forms the member takes, with the
    // sentence that form is refused with — and never the one that reports the task as absent,
    // which a row carrying no sentence of its own would still pin.
    let rows: [(&str, String, Option<&str>); 10] = [
        (
            "the first 31 characters of a real task id",
            id.chars().take(31).collect(),
            Some(TASK_ID_LENGTH),
        ),
        (
            "a real task id with one character more",
            format!("{id}0"),
            Some(TASK_ID_LENGTH),
        ),
        (
            "an id of one character",
            "a".to_string(),
            Some(TASK_ID_LENGTH),
        ),
        (
            "an id of 64 characters",
            "a".repeat(64),
            Some(TASK_ID_LENGTH),
        ),
        (
            "an id of 35 characters, one short of the hyphenated form",
            "0123456789abcdef-0123456789abcdef01".to_string(),
            Some(TASK_ID_LENGTH),
        ),
        (
            "a full ARN whose id part is one character short",
            format!(
                "arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{}",
                id.chars().take(31).collect::<String>()
            ),
            Some(TASK_ID_LENGTH),
        ),
        (
            "a full ARN that ends with the separator",
            format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/"),
            Some(TRAILING_SEPARATOR),
        ),
        (
            "a real task ARN with the separator appended",
            format!("{task_arn}/"),
            Some(TRAILING_SEPARATOR),
        ),
        (
            // Only an ARN of THIS service is the ARN form of the member, so a value in
            // another service's namespace is no task identifier at all: it is reported as the
            // ARN it is rather than measured against the rule the other form carries, however
            // the id segment it happens to end in is spelled.
            "an ARN of another service",
            format!("arn:aws:ec2:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{id}"),
            Some(INVALID_SERVICE_IN_ARN),
        ),
        (
            "an ARN of another service naming nothing of this one",
            format!("arn:aws:sqs:{SIGNED_REGION}:{ACCOUNT}:a-queue-name"),
            Some(INVALID_SERVICE_IN_ARN),
        ),
    ];
    for (case, reference, sentence) in rows {
        let (code, message) = refusal(
            &router,
            "StopTask",
            json!({ "cluster": CLUSTER, "task": reference }),
            case,
        )
        .await;
        assert_eq!(
            code, INVALID_PARAMETER,
            "case {case:?}: expected the malformed-identifier refusal, got {code:?} with \
             {message:?}"
        );
        match sentence {
            Some(sentence) => assert_eq!(
                message, sentence,
                "case {case:?}: expected the sentence this form is refused with"
            ),
            // The class is the requirement here: whatever the sentence, it must not be the
            // one that reports the task as absent.
            None => assert_ne!(
                message, TASK_NOT_FOUND,
                "case {case:?}: a value that is no task identifier must not be reported as a \
                 missing task"
            ),
        }
    }

    // A well-formed identifier of either accepted length that names no task is the OTHER
    // condition, and keeps its own sentence: that is the distinction the rows above are for.
    for (case, reference) in [
        ("a 32-character id nothing holds", "f".repeat(32)),
        (
            "a 36-character id nothing holds",
            "ffffffff-ffff-ffff-ffff-ffffffffffff".to_string(),
        ),
        (
            "a full ARN whose 32-character id nothing holds",
            format!(
                "arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{}",
                "e".repeat(32)
            ),
        ),
    ] {
        let (code, message) = refusal(
            &router,
            "StopTask",
            json!({ "cluster": CLUSTER, "task": reference }),
            case,
        )
        .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, TASK_NOT_FOUND),
            "case {case:?}: expected the not-found refusal, got {code:?} with {message:?}"
        );
    }

    // The message the stop carries is bounded too, and judged before the stop is made: the
    // bound itself and one character past it.
    let case = "one character past the reason bound";
    let (code, message) = refusal(
        &router,
        "StopTask",
        json!({
            "cluster": CLUSTER,
            "task": task_arn.clone(),
            "reason": "r".repeat(MAX_REASON + 1),
        }),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (INVALID_PARAMETER, REASON_TOO_LONG),
        "case {case:?}: expected the reason bound refusal, got {code:?} with {message:?}"
    );

    // None of the refusals above touched the task: it is still the task the stop below acts
    // on.
    let read = describe_task(&router, &task_arn, "the untouched task").await;
    assert_ne!(
        read["desiredStatus"].as_str(),
        Some("STOPPED"),
        "a refused StopTask must stop nothing, got {read}"
    );

    // And the bound itself is accepted, by the identifier the task was placed under.
    let case = "the reason bound itself";
    let stop = ok(
        &router,
        "StopTask",
        json!({
            "cluster": CLUSTER,
            "task": id,
            "reason": "r".repeat(MAX_REASON),
        }),
        case,
    )
    .await;
    assert_eq!(
        stop["task"]["desiredStatus"].as_str(),
        Some("STOPPED"),
        "case {case:?}: expected the stop to be made, got {stop}"
    );
}

#[tokio::test]
async fn the_tags_of_a_stopped_task_are_refused_while_a_running_siblings_stay_readable() {
    let router = fixture().await;
    let tags = [("owner", "platform"), ("stage", "test")];
    let placed = run_tasks(&router, 2, &tags, "the tagged pair").await;
    let (first, second) = (placed[0].clone(), placed[1].clone());
    stopped(&router, &first, "the stop").await;

    // Each of the three tagging calls, against the STOPPED task's ARN: the state of the
    // resource is what is reported, in one sentence, whichever of them the client called.
    let rows: [(&str, &str, Value); 3] = [
        (
            "ListTagsForResource on the stopped task",
            "ListTagsForResource",
            json!({ "resourceArn": first.clone() }),
        ),
        (
            "TagResource on the stopped task",
            "TagResource",
            json!({
                "resourceArn": first.clone(),
                "tags": [{ "key": "added", "value": "after" }],
            }),
        ),
        (
            "UntagResource on the stopped task",
            "UntagResource",
            json!({ "resourceArn": first.clone(), "tagKeys": ["owner"] }),
        ),
    ];
    for (case, operation, body) in rows {
        let (code, message) = refusal(&router, operation, body, case).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, TASK_STOPPED),
            "case {case:?}: expected the stopped-task refusal, got {code:?} with {message:?}"
        );
    }

    // The still-running sibling is untouched by any of that: its tags read back as placed,
    // and a write reaches them.
    let case = "the running sibling";
    let read = ok(
        &router,
        "ListTagsForResource",
        json!({ "resourceArn": second.clone() }),
        case,
    )
    .await;
    let mut reported: Vec<(String, String)> = list(&read, "tags", case)
        .iter()
        .map(|tag| (string(tag, "key", case), string(tag, "value", case)))
        .collect();
    reported.sort();
    let mut expected: Vec<(String, String)> = tags
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    expected.sort();
    assert_eq!(
        reported, expected,
        "case {case:?}: expected the tags the run placed, got {read}"
    );

    ok(
        &router,
        "TagResource",
        json!({
            "resourceArn": second.clone(),
            "tags": [{ "key": "added", "value": "after" }],
        }),
        case,
    )
    .await;
    let read = ok(
        &router,
        "ListTagsForResource",
        json!({ "resourceArn": second.clone() }),
        case,
    )
    .await;
    assert!(
        list(&read, "tags", case)
            .iter()
            .any(|tag| tag["key"] == json!("added") && tag["value"] == json!("after")),
        "case {case:?}: expected the written tag back, got {read}"
    );

    // And a task ARN this account holds nothing under keeps the not-found refusal: "this task
    // stopped" and "there is no such task" stay different answers.
    let case = "a task ARN nothing holds";
    let (code, message) = refusal(
        &router,
        "ListTagsForResource",
        json!({
            "resourceArn": format!(
                "arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{}",
                "a".repeat(32)
            ),
        }),
        case,
    )
    .await;
    assert_eq!(
        (code.as_str(), message.as_str()),
        (INVALID_PARAMETER, TASK_NOT_FOUND),
        "case {case:?}: expected the not-found refusal, got {code:?} with {message:?}"
    );
}

#[tokio::test]
async fn a_signal_naming_a_stage_the_task_has_passed_is_absorbed_rather_than_refused() {
    let router = fixture().await;
    let placed = run_tasks(&router, 2, &[], "the signalled pair").await;
    let (gone, live) = (placed[0].clone(), placed[1].clone());
    stopped(&router, &gone, "the stop").await;
    let settled = describe_task(&router, &gone, "the stopped task").await;
    let version = count(&settled, "version", "the stopped task");
    let stop_reason = settled["stoppedReason"].as_str().map(str::to_string);

    // Every stage of the task lifecycle, signalled against a task that has already reached
    // the terminal one: each is acknowledged and leaves the task where it was, which is what
    // makes the agent's at-least-once delivery safe. `reason` rides along, as a replayed
    // signal carries one.
    for (case, status) in [
        ("a stale PROVISIONING", "PROVISIONING"),
        ("a stale PENDING", "PENDING"),
        ("a stale RUNNING", "RUNNING"),
        ("a stale DEACTIVATING", "DEACTIVATING"),
        ("a replayed STOPPED", "STOPPED"),
    ] {
        let acknowledged = ok(
            &router,
            "SubmitTaskStateChange",
            json!({
                "cluster": CLUSTER,
                "task": gone.clone(),
                "status": status,
                "reason": "stale-replay",
            }),
            case,
        )
        .await;
        assert_eq!(
            acknowledged["acknowledgment"].as_str(),
            Some(ACK),
            "case {case:?}: expected the signal to be acknowledged, got {acknowledged}"
        );
        let read = describe_task(&router, &gone, case).await;
        assert_eq!(
            (
                read["lastStatus"].as_str(),
                read["stoppedReason"].as_str().map(str::to_string),
                count(&read, "version", case),
            ),
            (Some("STOPPED"), stop_reason.clone(), version),
            "case {case:?}: an absorbed signal must change nothing, got {read}"
        );
    }

    // A signal that names a stage the task has NOT reached still moves it: absorbing the
    // stale ones is not ignoring the agent.
    let case = "a signal that advances the task";
    poll_until(
        case,
        "the live task to be RUNNING",
        || describe_task(&router, &live, case),
        |task| task["lastStatus"] == json!("RUNNING"),
    )
    .await;
    let acknowledged = ok(
        &router,
        "SubmitTaskStateChange",
        json!({ "cluster": CLUSTER, "task": live.clone(), "status": "DEACTIVATING" }),
        case,
    )
    .await;
    assert_eq!(
        acknowledged["acknowledgment"].as_str(),
        Some(ACK),
        "case {case:?}: expected the signal to be acknowledged, got {acknowledged}"
    );
    let read = describe_task(&router, &live, case).await;
    assert_eq!(
        read["lastStatus"].as_str(),
        Some("DEACTIVATING"),
        "case {case:?}: expected the advancing signal to move the task, got {read}"
    );

    // And a signal naming the stage it is NOW at, or one behind it, is absorbed in the same
    // way as against the stopped task.
    for (case, status) in [
        ("the stage the live task is at", "DEACTIVATING"),
        ("a stage behind the live task", "RUNNING"),
    ] {
        ok(
            &router,
            "SubmitTaskStateChange",
            json!({ "cluster": CLUSTER, "task": live.clone(), "status": status }),
            case,
        )
        .await;
        let read = describe_task(&router, &live, case).await;
        assert_eq!(
            read["lastStatus"].as_str(),
            Some("DEACTIVATING"),
            "case {case:?}: an absorbed signal must leave the task where it was, got {read}"
        );
    }
}
