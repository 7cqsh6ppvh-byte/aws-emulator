// SPDX-License-Identifier: CC0-1.0

//! What `ExecuteCommand` answers for the MEMBERS the request itself carries, driven end to
//! end over the shared wire harness in [`crate::ecs_wire`].
//!
//! # The rules under test
//!
//! > `ExecuteCommandRequest$command` is "the command to run on the container" and is a
//! > REQUIRED member, so a value carrying no command at all — empty, or nothing but
//! > whitespace — asks for a session for nothing: the call is refused HTTP 400
//! > `InvalidParameterException` (`smithy_query(query="operation",
//! > operation="ExecuteCommand")` -> `InvalidParameterException`, httpError 400) with the
//! > fixed sentence `Command can not be blank.`, before any session is minted.
//!
//! > A `container` that is not one of the task's containers names nothing a session could be
//! > opened on, which Amazon ECS states in its own fixed sentence about the SESSION it could
//! > not start — `Unable to start session because the container doesn’t exist. Specify a
//! > valid container and try again.` — rather than in the words of a resource lookup. The
//! > error code `ExecuteCommand` answers every client fault with is the same one, so the
//! > sentence is the only thing that tells its sub-cases apart.
//!
//! # What the rows span
//!
//! ONE exec-enabled task, advanced to `RUNNING` with its execute-command agent up, so every
//! row below is a call that WOULD have opened a session: the control rows prove it, which is
//! what makes each refusal attributable to the member the row varies and to nothing else.
//!
//! The blank-command rows differ along what "no command" is spelled as (empty, one space, a
//! tab and a newline, a run of spaces) and the accepted rows along what a command that IS
//! one looks like (a bare program, a program with arguments, a command of one character,
//! leading whitespace around a real command). The container rows differ along HOW a name
//! misses the task's containers (a name of no container, the right name in another case, the
//! right name with a trailing space, the name of a container of ANOTHER revision) and along
//! which container of several a row that names one names.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cluster_with_capacity, list, ok, poll_until, refusal, service, string, ACCOUNT,
};
use crate::task_lifecycle::container;

/// The cluster the task of this suite runs in.
const CLUSTER: &str = "execmembers";

/// The family it runs, with TWO containers so a request that names one names one of several.
const FAMILY: &str = "execmembersfamily";

/// The two containers that family declares.
const FIRST_CONTAINER: &str = "app";
const SECOND_CONTAINER: &str = "sidecar";

/// A container of ANOTHER revision, so a row can name a container that exists in this
/// account but not in the task the request addresses.
const FOREIGN_CONTAINER: &str = "elsewhere";

/// The family that other revision belongs to.
const FOREIGN_FAMILY: &str = "execmembersother";

/// The managed agent the execute command feature runs inside a container, which a session is
/// opened on (`ManagedAgent$name`: "When the execute command feature is turned on, the
/// managed agent name is `ExecuteCommandAgent`").
const EXECUTE_COMMAND_AGENT: &str = "ExecuteCommandAgent";

/// The modelled error every client fault of this operation takes.
const INVALID_PARAMETER: &str = "InvalidParameterException";

/// The sentence a request carrying no command at all is refused with: fixed text about the
/// member, with nothing of the request in it.
const BLANK_COMMAND: &str = "Command can not be blank.";

/// The sentence a request naming a container the task does not hold is refused with. Spelled
/// out here rather than imported, so a wrong wording in the implementation cannot make this
/// suite pass; the apostrophe is the typographic one the sentence is published with.
const NO_SUCH_CONTAINER: &str =
    "Unable to start session because the container doesn\u{2019}t exist. Specify a valid \
     container and try again.";

/// A container definition of [`FAMILY`]: the harness's minimal definition plus a program that
/// runs for longer than this suite takes, so the task stays `RUNNING` while every row is sent
/// against it rather than on any assumption about how fast the host runs.
fn long_running_container(name: &str) -> Value {
    let mut definition = container(name, "public.ecr.aws/nginx/nginx:latest");
    definition["command"] = json!(["sleep", "infinity"]);
    definition
}

/// A router holding one cluster with capacity, one revision of [`FAMILY`] declaring a task
/// role (an exec-enabled launch needs one) and one revision of [`FOREIGN_FAMILY`].
async fn fixture() -> MultiServiceRouter {
    let router = service();
    cluster_with_capacity(&router, CLUSTER, "fixture").await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "taskRoleArn": format!("arn:aws:iam::{ACCOUNT}:role/execMembersTaskRole"),
            "containerDefinitions": [
                long_running_container(FIRST_CONTAINER),
                long_running_container(SECOND_CONTAINER),
            ],
        }),
        "fixture",
    )
    .await;
    ok(
        &router,
        "RegisterTaskDefinition",
        json!({
            "family": FOREIGN_FAMILY,
            "containerDefinitions": [long_running_container(FOREIGN_CONTAINER)],
        }),
        "fixture",
    )
    .await;
    router
}

/// Read ONE task back through `DescribeTasks` — the stored record, not the answer of the call
/// that placed it.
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

/// Whether every container of `task` reports its execute-command agent `RUNNING`.
fn agents_running(task: &Value) -> bool {
    let containers = match &task["containers"] {
        Value::Array(containers) => containers.clone(),
        _ => return false,
    };
    !containers.is_empty()
        && containers.iter().all(|container| {
            matches!(&container["managedAgents"], Value::Array(agents) if agents.iter().any(
                |agent| agent["name"] == json!(EXECUTE_COMMAND_AGENT)
                    && agent["lastStatus"] == json!("RUNNING"),
            ))
        })
}

/// Run ONE exec-enabled task of [`FAMILY`], wait until it is `RUNNING` with its agents up,
/// and answer its ARN. The start is owed by the CLOCK, so this waits for the condition.
async fn running_exec_task(router: &MultiServiceRouter, case: &str) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": FAMILY,
            "count": 1,
            "enableExecuteCommand": true,
        }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    assert_eq!(tasks.len(), 1, "case {case:?}: expected one task, got {body}");
    let arn = string(&tasks[0], "taskArn", case);
    poll_until(
        case,
        "the task to be RUNNING with its execute-command agents up",
        || describe_task(router, &arn, case),
        |task| task["lastStatus"] == json!("RUNNING") && agents_running(task),
    )
    .await;
    arn
}

/// The `ExecuteCommand` request a row makes: the interactive session of `command` on the
/// container `container` of `task_arn`.
fn request(task_arn: &str, container_name: Option<&str>, command: &str) -> Value {
    let mut body = json!({
        "cluster": CLUSTER,
        "task": task_arn,
        "command": command,
        "interactive": true,
    });
    if let Some(name) = container_name {
        body["container"] = json!(name);
    }
    body
}

/// Assert that `answer` is a session opened on `container_name`, with the three members a
/// `Session` carries.
fn assert_session(answer: &Value, container_name: &str, case: &str) {
    let session = &answer["session"];
    let session_id = string(session, "sessionId", case);
    let stream_url = string(session, "streamUrl", case);
    assert!(
        !session_id.is_empty() && !string(session, "tokenValue", case).is_empty(),
        "case {case:?}: expected a session with an id and a token, got {answer}"
    );
    assert!(
        stream_url.contains(&session_id),
        "case {case:?}: expected the channel of this session, got {stream_url:?}"
    );
    assert_eq!(
        answer["containerName"].as_str(),
        Some(container_name),
        "case {case:?}: expected the session's container, got {answer}"
    );
}

#[tokio::test]
async fn a_request_carrying_no_command_is_refused_before_a_session_is_minted() {
    let router = fixture().await;
    let task_arn = running_exec_task(&router, "the exec-enabled task").await;

    // What "no command" is spelled as: the rows differ along the whitespace a value holding
    // no command is made of, and along its length.
    for (case, command) in [
        ("an empty command", ""),
        ("a single space", " "),
        ("a tab and a newline", "\t\n"),
        ("a run of spaces", "    "),
        ("a space and a non-breaking run of tabs", " \t\t\t "),
    ] {
        let (code, message) = refusal(
            &router,
            "ExecuteCommand",
            request(&task_arn, Some(FIRST_CONTAINER), command),
            case,
        )
        .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, BLANK_COMMAND),
            "case {case:?}: expected the blank-command refusal, got {code:?} with {message:?}"
        );
    }

    // The member is read before the identifiers are, so the same refusal stands for a request
    // that is wrong about the task and the container as well: a caller is told which member
    // to change.
    for (case, body) in [
        (
            "a blank command naming no container",
            request(&task_arn, None, ""),
        ),
        (
            "a blank command naming a container the task does not hold",
            request(&task_arn, Some("ghost"), " "),
        ),
        (
            "a blank command naming a task that is not there",
            request(&"f".repeat(32), Some(FIRST_CONTAINER), ""),
        ),
    ] {
        let (code, message) = refusal(&router, "ExecuteCommand", body, case).await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, BLANK_COMMAND),
            "case {case:?}: expected the blank-command refusal, got {code:?} with {message:?}"
        );
    }

    // And a command that IS one opens the session the rows above were refused instead of:
    // the control that makes every refusal above attributable to the member and nothing else.
    for (case, command) in [
        ("a bare program", "/bin/sh"),
        ("a program with arguments", "ls -la /tmp"),
        ("a command of one character", "x"),
        ("a real command with whitespace around it", "  /bin/sh  "),
    ] {
        let answer = ok(
            &router,
            "ExecuteCommand",
            request(&task_arn, Some(FIRST_CONTAINER), command),
            case,
        )
        .await;
        assert_session(&answer, FIRST_CONTAINER, case);
    }
}

#[tokio::test]
async fn a_container_the_task_does_not_hold_is_refused_on_the_session_it_could_not_start() {
    let router = fixture().await;
    let task_arn = running_exec_task(&router, "the exec-enabled task").await;

    // How a `container` can miss the task's containers: a name no container of this account
    // carries, the right name in another case (a container name is matched exactly), the
    // right name with whitespace around it, and the name of a container that exists in
    // ANOTHER revision — none of them is a container of the task the request addresses.
    for (case, requested) in [
        ("a name no container carries", "ghost".to_string()),
        (
            "the first container's name in upper case",
            FIRST_CONTAINER.to_uppercase(),
        ),
        (
            "the second container's name with a trailing space",
            format!("{SECOND_CONTAINER} "),
        ),
        (
            "a container of another revision",
            FOREIGN_CONTAINER.to_string(),
        ),
    ] {
        let (code, message) = refusal(
            &router,
            "ExecuteCommand",
            request(&task_arn, Some(&requested), "/bin/sh"),
            case,
        )
        .await;
        assert_eq!(
            (code.as_str(), message.as_str()),
            (INVALID_PARAMETER, NO_SUCH_CONTAINER),
            "case {case:?}: expected the absent-container refusal, got {code:?} with \
             {message:?}"
        );
    }

    // Each container the task DOES hold is a session target, and a request naming none runs
    // on the task's first container ("a container name only needs to be specified for tasks
    // containing multiple containers").
    for (case, requested, reported) in [
        ("the first container", Some(FIRST_CONTAINER), FIRST_CONTAINER),
        (
            "the second container",
            Some(SECOND_CONTAINER),
            SECOND_CONTAINER,
        ),
        ("no container at all", None, FIRST_CONTAINER),
    ] {
        let answer = ok(
            &router,
            "ExecuteCommand",
            request(&task_arn, requested, "/bin/sh"),
            case,
        )
        .await;
        assert_session(&answer, reported, case);
    }
}
