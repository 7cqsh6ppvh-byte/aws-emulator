// SPDX-License-Identifier: CC0-1.0

//! What a call answers for an identifier spelled as an ARN of ANOTHER service's namespace,
//! how long a message a stop may carry, and when a stopping task's interface is gone — driven
//! end to end over the shared wire harness in [`crate::ecs_wire`].
//!
//! # The rules under test
//!
//! > A reference member documented as taking "the <resource> ID or full Amazon Resource Name
//! > (ARN)" of one of this service's resources takes TWO forms, and the ARN form is an ARN of
//! > this service's own namespace. A value spelled as an ARN of another namespace is neither
//! > form — it names no resource here — so it is refused for its SHAPE, before the identifier
//! > is resolved against anything the store holds, with the fixed sentence `Invalid service in
//! > ARN`; it is never measured against the rule the OTHER form carries, the id's length,
//! > which would send a caller that passed a 60-character ARN looking at id truncation.
//!
//! > A caller-supplied text member is judged against the bound published for THAT member,
//! > counted in characters: `StopTask$reason` is refused past 1024 characters with the
//! > sentence that names the member and the bound (`reason longer than 1024.`), and the bound
//! > itself is accepted and stored whole. The AGENT plane's own `reason` keeps its own bound
//! > and its own sentence.
//!
//! > Releasing the interface an `awsvpc` task holds is part of that task's own STOP: the
//! > interface is ONE resource the stop waits for, so every documented status of the release
//! > is owed inside the one transition a task's stop takes, and the task reaches `STOPPED` at
//! > the instant the interface it held is gone — so no read reports a released interface for a
//! > task that is still stopping, and none reports a stopped task still holding one.
//!
//! # What the rows span
//!
//! The ARN rows differ along the service namespace the value names (a regional service, a
//! service whose ARNs carry no Region, one that carries neither Region nor account), along the
//! resource the ARN spells (one shaped like this service's, one shaped like nothing of it),
//! along the id the value ends in (each accepted length, and one that is neither), and along
//! the OPERATION the reference was supplied to — the task reference `StopTask` judges and the
//! container-instance references `StartTask`, `UpdateContainerInstancesState` and
//! `DiscoverPollEndpoint` judge, which answer the condition on their own error channels. The
//! controls beside them are the values that must still RESOLVE: this service's own ARN, and a
//! bare id of each accepted length. The reason rows walk the bound, one character past it, far
//! past it, and the same lengths spelled in multi-byte characters.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::{
    INTERFACE_DETACH_LIFECYCLE, INTERFACE_RELEASE_STEP_SPAN, TRANSITION_SPAN,
};

use crate::ecs_wire::{
    awsvpc_network_configuration, cluster_with_capacity, list, ok, poll_until, refusal,
    register_capacity, service, string, ACCOUNT, SIGNED_REGION,
};
use crate::task_lifecycle::container;

/// The cluster every task of this suite runs in.
const CLUSTER: &str = "arnnamespaceshape";

/// The family they run.
const FAMILY: &str = "arnnamespacefamily";

/// Its one container.
const CONTAINER: &str = "app";

/// The modelled error a client fault of these operations takes.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The modelled error the agent-facing `DiscoverPollEndpoint` reports a client fault on —
/// that operation models no `InvalidParameterException`, so the SAME condition is answered
/// under the error it does model.
const CLIENT_EXCEPTION: &str = "ClientException";

/// The sentence a value spelled as an ARN of another service's namespace is refused with.
const INVALID_SERVICE_IN_ARN: &str = "Invalid service in ARN";

/// The sentence a `task` whose id is of neither length a task id has is refused with — the
/// answer an ARN of another namespace must NOT reach.
const TASK_ID_LENGTH: &str = "taskId length should be one of [32,36]";

/// The sentence a container-instance reference whose id is of neither length is refused with.
const INSTANCE_ID_LENGTH: &str = "instanceId length should be one of [32,36]";

/// The sentence a well-formed task identifier that names no task of the cluster is refused
/// with — the other answer the shape rules exist to stay distinct from.
const TASK_NOT_FOUND: &str = "The referenced task was not found";

/// The bound Amazon ECS names in the refusal a `StopTask$reason` past it earns, and that
/// sentence.
const MAX_REASON: usize = 1024;
const REASON_TOO_LONG: &str = "reason longer than 1024.";

/// A container definition whose program runs for longer than this suite takes, so a task of it
/// stays live until a row stops it rather than on any assumption about how fast the host runs.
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

/// Run `tasks` tasks of [`FAMILY`] and answer their ARNs.
async fn run_tasks(router: &MultiServiceRouter, tasks: i64, case: &str) -> Vec<String> {
    let body = ok(
        router,
        "RunTask",
        json!({ "cluster": CLUSTER, "taskDefinition": FAMILY, "count": tasks }),
        case,
    )
    .await;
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

/// The id part of a task ARN: its last segment.
fn last_segment(arn: &str) -> String {
    arn.rsplit('/').next().unwrap_or_default().to_string()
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

#[tokio::test]
async fn an_arn_of_another_namespace_is_refused_as_one_rather_than_by_the_id_length_rule() {
    let router = fixture().await;
    let task_arn = run_tasks(&router, 1, "the task to name").await[0].clone();
    let id = last_segment(&task_arn);
    let hyphenated = "01234567-89ab-cdef-0123-456789abcdef";
    assert_eq!(
        hyphenated.chars().count(),
        36,
        "the hyphenated form a task id also takes is 36 characters, got {hyphenated:?}"
    );

    // A `task` reference in another service's namespace, spelled every way such a value
    // reaches an API: as a regional ARN shaped exactly like this service's, as one whose
    // resource is nothing of this service, as one carrying no Region or no account at all, and
    // ending in an id of each accepted length as well as in one of neither.
    let rows: [(&str, String); 7] = [
        (
            "a regional ARN of another service shaped like a task ARN",
            format!("arn:aws:ec2:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{id}"),
        ),
        (
            "an ARN of another service ending in the hyphenated id form",
            format!("arn:aws:ec2:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{hyphenated}"),
        ),
        (
            "an ARN of another service ending in an id of neither length",
            format!("arn:aws:ec2:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/short"),
        ),
        (
            "an ARN of another service naming nothing of this one",
            format!("arn:aws:sqs:{SIGNED_REGION}:{ACCOUNT}:a-queue-name"),
        ),
        (
            "an ARN of a global service, which carries no Region",
            format!("arn:aws:iam::{ACCOUNT}:role/a-role-name"),
        ),
        (
            "an ARN carrying neither Region nor account",
            "arn:aws:s3:::a-bucket/an-object".to_string(),
        ),
        (
            "an ARN of another partition's namespace",
            format!("arn:aws-cn:ec2:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{id}"),
        ),
    ];
    for (case, reference) in rows {
        let (code, message) = refusal(
            &router,
            "StopTask",
            json!({ "cluster": CLUSTER, "task": reference }),
            case,
        )
        .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, INVALID_SERVICE_IN_ARN),
            "case {case:?}: expected the ARN-namespace refusal, got {code:?} with {message:?}"
        );
    }

    // The controls: the forms the member really takes still resolve, and the id-length rule
    // still belongs to the form that carries an id. None of them may answer the sentence
    // above, and none of the rows above may answer theirs.
    let controls: [(&str, String, &str); 4] = [
        (
            "this service's own task ARN, naming a task nothing holds",
            format!(
                "arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/{}",
                "e".repeat(32)
            ),
            TASK_NOT_FOUND,
        ),
        (
            "a bare 36-character id nothing holds",
            hyphenated.to_string(),
            TASK_NOT_FOUND,
        ),
        (
            "a bare id of neither length",
            id.chars().take(31).collect(),
            TASK_ID_LENGTH,
        ),
        (
            "this service's own task ARN whose id is of neither length",
            format!("arn:aws:ecs:{SIGNED_REGION}:{ACCOUNT}:task/{CLUSTER}/short"),
            TASK_ID_LENGTH,
        ),
    ];
    for (case, reference, sentence) in controls {
        let (code, message) = refusal(
            &router,
            "StopTask",
            json!({ "cluster": CLUSTER, "task": reference }),
            case,
        )
        .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, sentence),
            "case {case:?}: expected the refusal this form earns, got {code:?} with {message:?}"
        );
    }

    // And the task none of those calls reached is still the task that was placed: a refusal
    // for the shape of an identifier resolves nothing and changes nothing.
    let read = describe_task(&router, &task_arn, "the untouched task").await;
    assert_ne!(
        read["desiredStatus"].as_str(),
        Some("STOPPED"),
        "a refused StopTask must stop nothing, got {read}"
    );
}

#[tokio::test]
async fn every_reference_this_service_judges_the_shape_of_answers_the_same_two_sentences() {
    let router = fixture().await;
    let host = register_capacity(&router, CLUSTER, "the host to name").await;
    let instance_id = last_segment(&host);

    // The same rule, through the CONTAINER-INSTANCE reference each of these operations judges
    // the shape of, on each one's own error channel: an ARN of another namespace is reported as
    // the ARN it is, and an id of neither accepted length still earns the length sentence.
    let foreign = format!(
        "arn:aws:ec2:{SIGNED_REGION}:{ACCOUNT}:container-instance/{CLUSTER}/{instance_id}"
    );
    let short = instance_id.chars().take(31).collect::<String>();
    let rows: [(&str, &str, Value, &str, &str); 6] = [
        (
            "StartTask given an instance ARN of another namespace",
            "StartTask",
            json!({
                "cluster": CLUSTER,
                "taskDefinition": FAMILY,
                "containerInstances": [foreign.clone()],
            }),
            INVALID_PARAMETER,
            INVALID_SERVICE_IN_ARN,
        ),
        (
            "StartTask given an instance id of neither length",
            "StartTask",
            json!({
                "cluster": CLUSTER,
                "taskDefinition": FAMILY,
                "containerInstances": [short.clone()],
            }),
            INVALID_PARAMETER,
            INSTANCE_ID_LENGTH,
        ),
        (
            "UpdateContainerInstancesState given an instance ARN of another namespace",
            "UpdateContainerInstancesState",
            json!({
                "cluster": CLUSTER,
                "containerInstances": [foreign.clone()],
                "status": "DRAINING",
            }),
            INVALID_PARAMETER,
            INVALID_SERVICE_IN_ARN,
        ),
        (
            "UpdateContainerInstancesState given an instance id of neither length",
            "UpdateContainerInstancesState",
            json!({
                "cluster": CLUSTER,
                "containerInstances": [short.clone()],
                "status": "DRAINING",
            }),
            INVALID_PARAMETER,
            INSTANCE_ID_LENGTH,
        ),
        (
            "DiscoverPollEndpoint given an instance ARN of another namespace",
            "DiscoverPollEndpoint",
            json!({ "cluster": CLUSTER, "containerInstance": foreign.clone() }),
            CLIENT_EXCEPTION,
            INVALID_SERVICE_IN_ARN,
        ),
        (
            "DiscoverPollEndpoint given an instance id of neither length",
            "DiscoverPollEndpoint",
            json!({ "cluster": CLUSTER, "containerInstance": short.clone() }),
            CLIENT_EXCEPTION,
            INSTANCE_ID_LENGTH,
        ),
    ];
    for (case, operation, body, expected_code, sentence) in rows {
        let (code, message) = refusal(&router, operation, body, case).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (expected_code, sentence),
            "case {case:?}: expected the refusal this form earns, got {code:?} with {message:?}"
        );
    }

    // The control: the instance's own ARN, and its bare id, are the two forms the member takes
    // — so each of them RESOLVES, and the operation does what it was asked.
    for (case, reference) in [
        ("the instance's own ARN", host.clone()),
        ("the instance's bare id", instance_id.clone()),
    ] {
        let body = ok(
            &router,
            "UpdateContainerInstancesState",
            json!({
                "cluster": CLUSTER,
                "containerInstances": [reference],
                "status": "DRAINING",
            }),
            case,
        )
        .await;
        let updated = list(&body, "containerInstances", case);
        assert_eq!(
            (
                updated.len(),
                updated
                    .first()
                    .and_then(|instance| instance["status"].as_str())
            ),
            (1, Some("DRAINING")),
            "case {case:?}: expected the instance this form names to be updated, got {body}"
        );
    }
}

#[tokio::test]
async fn the_message_a_stop_carries_is_bounded_at_the_length_its_refusal_names() {
    let router = fixture().await;
    // One task per row that is ACCEPTED (a stop is made on it) plus one the refused rows are
    // all aimed at, which they must leave running.
    let placed = run_tasks(&router, 4, "the stopped-with-a-reason tasks").await;
    let live = placed[3].clone();

    // The bound is counted in CHARACTERS, so a multi-byte spelling of the same length is
    // accepted as the single-byte one is: the rows walk each accepted length in both
    // alphabets, and each refused length in both.
    let rows: [(&str, String, bool); 6] = [
        (
            "a reason far inside the bound",
            "r".repeat(255),
            true,
        ),
        ("the bound itself", "r".repeat(MAX_REASON), true),
        (
            "the bound itself in multi-byte characters",
            "é".repeat(MAX_REASON),
            true,
        ),
        (
            "one character past the bound",
            "r".repeat(MAX_REASON + 1),
            false,
        ),
        (
            "one multi-byte character past the bound",
            "é".repeat(MAX_REASON + 1),
            false,
        ),
        (
            "far past the bound",
            "r".repeat(MAX_REASON * 4),
            false,
        ),
    ];
    let mut next_task = 0;
    for (case, reason, accepted) in rows {
        if accepted {
            let task = placed[next_task].clone();
            next_task += 1;
            let stop = ok(
                &router,
                "StopTask",
                json!({ "cluster": CLUSTER, "task": task, "reason": reason.clone() }),
                case,
            )
            .await;
            // The stop was made, and the whole message it carried is what the task reports:
            // a reason inside the bound is stored as it was sent, not clipped.
            assert_eq!(
                (
                    stop["task"]["desiredStatus"].as_str(),
                    stop["task"]["stoppedReason"]
                        .as_str()
                        .map(|reported| reported.chars().count()),
                ),
                (Some("STOPPED"), Some(reason.chars().count())),
                "case {case:?}: expected the stop to be made with the reason it carried, got \
                 {stop}"
            );
        } else {
            let (code, message) = refusal(
                &router,
                "StopTask",
                json!({ "cluster": CLUSTER, "task": live.clone(), "reason": reason }),
                case,
            )
            .await;
            assert_eq!(
                (code.as_str(), message.as_str()),
                (INVALID_PARAMETER, REASON_TOO_LONG),
                "case {case:?}: expected the reason-bound refusal, got {code:?} with {message:?}"
            );
        }
    }

    // The refused rows are judged BEFORE the stop is made, so the task they all named is still
    // the live task they found.
    let read = describe_task(&router, &live, "the task the refused stops named").await;
    assert_ne!(
        read["desiredStatus"].as_str(),
        Some("STOPPED"),
        "a refused StopTask must stop nothing, got {read}"
    );
}

#[tokio::test]
async fn a_stopping_tasks_interface_is_released_inside_the_one_transition_its_stop_takes() {
    // The interface is ONE resource the stop waits for, so the whole documented release — one
    // step per status it passes through — is owed inside the one transition the stop itself
    // takes, and each step is still a span rather than an instant.
    let steps = INTERFACE_DETACH_LIFECYCLE.len() - 1;
    let release = INTERFACE_RELEASE_STEP_SPAN * steps as u32;
    assert!(
        release <= TRANSITION_SPAN && !INTERFACE_RELEASE_STEP_SPAN.is_zero(),
        "the release of an interface is owed inside one task transition: {steps} step(s) of \
         {INTERFACE_RELEASE_STEP_SPAN:?} is {release:?} against {TRANSITION_SPAN:?}"
    );

    // And end to end: a task that holds an interface reaches STOPPED, with the interface it
    // held reported gone — the terminal status of the release, the last of the statuses
    // `Attachment$status` documents.
    let case = "an awsvpc task stopped by its caller";
    let router = service();
    cluster_with_capacity(&router, CLUSTER, case).await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "containerDefinitions": [long_running_container()],
        }),
        case,
    )
    .await;
    let body = ok(
        &router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": FAMILY,
            "count": 1,
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        case,
    )
    .await;
    let task_arn = string(&list(&body, "tasks", case)[0], "taskArn", case);

    poll_until(
        case,
        "the task to be RUNNING on its interface",
        || describe_task(&router, &task_arn, case),
        |task| task["lastStatus"] == json!("RUNNING"),
    )
    .await;
    ok(
        &router,
        "StopTask",
        json!({ "cluster": CLUSTER, "task": task_arn.clone(), "reason": "the suite's stop" }),
        case,
    )
    .await;
    let stopped = poll_until(
        case,
        "the stop or the release of the interface to land",
        || describe_task(&router, &task_arn, case),
        |task| {
            task["lastStatus"] == json!("STOPPED")
                || task["attachments"][0]["status"] == json!(INTERFACE_DETACH_LIFECYCLE[steps])
        },
    )
    .await;
    // Whichever of the two a reader sees first, it sees the other: the task is STOPPED at the
    // instant the last of its interfaces is gone, so there is no read in which the interface
    // is reported released while the task is still stopping, and none in which a stopped task
    // still holds one.
    let attachments = list(&stopped, "attachments", case);
    assert_eq!(
        (
            stopped["lastStatus"].as_str(),
            attachments.len(),
            attachments
                .first()
                .and_then(|attachment| attachment["status"].as_str())
        ),
        (Some("STOPPED"), 1, Some(INTERFACE_DETACH_LIFECYCLE[steps])),
        "case {case:?}: expected the stopped task's interface to be gone, got {stopped}"
    );
}
