// SPDX-License-Identifier: CC0-1.0

//! A task whose container names a RELEASE of the gallery's mirror of a web server image —
//! including a release of a branch that server cut after this emulator's catalogue of its
//! releases was first written — fetches the image and comes up, and stays up on the image's own
//! declared command.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > The gallery's mirror of an upstream official image carries the releases that repository
//! > publishes, and the repository's published tag list carries one tag per RELEASE BRANCH of
//! > the server (beside its variants and its moving channels) — a list that grows as the
//! > project cuts further branches. So a reference naming ANY of those tags resolves to an
//! > image, whichever registry spelling of that one repository it carries: the pull is served,
//! > the container reports the manifest digest the registry resolved (`Container$imageDigest`,
//! > "The container image manifest digest"), and the task goes PENDING -> RUNNING and stays
//! > there, with no `Task$stopCode` and no `Task$stoppedReason`, because a web server image's
//! > own declared command runs that server in the foreground and does not end. A tag the
//! > repository publishes NO release under resolves to no image however it is spelled: the task
//! > never starts, and the stop it earns is `TaskFailedToStart` with the runtime's
//! > `CannotPullContainerError` account of a reference it could not resolve.
//!
//! The rows differ along what the rule generalises over: WHICH branch of the server's releases
//! the tag names (an older branch the mirror still carries, the current stable branch, the
//! mainline branch that carries on after it), whether it names a VARIANT of that branch or the
//! branch alone, the moving channel that points at a branch rather than a version, which
//! registry spelling of the one mirrored repository the reference carries (the gallery alias
//! that mirrors it, the bare repository name, the mirrored namespace written out under that
//! registry's host), and whether the repository publishes a release under the tag at all (a
//! word that names no release, and a version outside the series it publishes).
//!
//! Every row's container declares NO command, so what runs in it is the command the image
//! itself declares — which is what makes these rows a test of the whole chain: the release
//! resolves, the image is fetched, its own program starts the server, and the task is still
//! RUNNING on a later read.
//!
//! Nothing here reaches into a state struct: every value asserted is read back through
//! `DescribeTasks`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    assert_absent, awsvpc_network_configuration, create_cluster, is_sha256_digest, list, ok,
    poll_until, service, string,
};

/// The cluster every task below runs in.
const CLUSTER: &str = "releasebranches";

/// The one container name every row's revision declares.
const CONTAINER: &str = "app";

/// `Task$lastStatus` of a task that is up — both the status it reaches and the status it is
/// still in on a later read.
const RUNNING: &str = "RUNNING";

/// `Task$lastStatus` of a task that has stopped.
const STOPPED: &str = "STOPPED";

/// `Task$stopCode` of a task Amazon ECS could not launch the containers of at all
/// (`smithy_query(query="shape",shape="TaskStopCode")` -> EssentialContainerExited,
/// InfrastructureHealth, ServiceSchedulerInitiated, SpotInterruption, TaskFailedToStart,
/// TerminationNotice, UserInitiated).
const TASK_FAILED_TO_START: &str = "TaskFailedToStart";

/// The class a container runtime reports a failed image fetch under, which is the fixed part of
/// such a task's `stoppedReason`.
const CANNOT_PULL: &str = "CannotPullContainerError";

/// What the runtime reports for a reference the registry resolved to no content.
const NOT_FOUND: &str = "not found";

/// One row: the family it registers, the reference its container runs, and whether the
/// repository that reference names publishes a release under the tag it asks for.
struct Row {
    case: &'static str,
    family: &'static str,
    image: &'static str,
    released: bool,
}

/// The rows, each its own task-definition family and its own standalone task.
const ROWS: &[Row] = &[
    Row {
        case: "the gallery's mirror of the server image, on the branch the catalogue's oldest \
               entry names",
        family: "brancholdest",
        image: "public.ecr.aws/docker/library/nginx:1.26",
        released: true,
    },
    Row {
        case: "the same mirror, on the server's current stable branch",
        family: "branchstable",
        image: "public.ecr.aws/docker/library/nginx:1.30",
        released: true,
    },
    Row {
        case: "the Alpine-based variant of that same branch",
        family: "branchstablealpine",
        image: "public.ecr.aws/docker/library/nginx:1.30-alpine",
        released: true,
    },
    Row {
        case: "the mainline branch that carries on after it, by the bare repository name",
        family: "branchmainline",
        image: "nginx:1.31",
        released: true,
    },
    Row {
        case: "the Alpine-based variant of that branch, under the mirrored namespace and host",
        family: "branchmainlinealpine",
        image: "docker.io/library/nginx:1.31-alpine",
        released: true,
    },
    Row {
        case: "the moving channel that points at the stable branch rather than at a version",
        family: "branchchannel",
        image: "public.ecr.aws/docker/library/nginx:stable",
        released: true,
    },
    Row {
        case: "a word the repository publishes no release under",
        family: "branchunreleased",
        image: "public.ecr.aws/docker/library/nginx:no-such-release",
        released: false,
    },
    Row {
        case: "a version outside the series that repository publishes",
        family: "branchunreleasedversion",
        image: "nginx:0.1",
        released: false,
    },
];

/// Register one Fargate-compatible `awsvpc` revision of `row.family` running `row.image`.
///
/// The container declares no entry point and no command, so what runs in it is the command the
/// IMAGE declares; it maps the port that server listens on, as a revision behind a load
/// balancer does.
async fn register(router: &MultiServiceRouter, row: &Row) {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": row.family,
            "networkMode": "awsvpc",
            "cpu": "256",
            "memory": "512",
            "requiresCompatibilities": ["FARGATE"],
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": row.image,
                // "at least one of 'memory' or 'memoryReservation' must be specified" for a
                // container of a revision this service places.
                "memory": 128,
                "essential": true,
                "portMappings": [{ "containerPort": 80, "protocol": "tcp" }],
            }],
        }),
        row.case,
    )
    .await;
}

/// Run one standalone task of `row.family` and answer its ARN.
async fn run(router: &MultiServiceRouter, row: &Row) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": row.family,
            "launchType": "FARGATE",
            "count": 1,
            "networkConfiguration": awsvpc_network_configuration(),
        }),
        row.case,
    )
    .await;
    let tasks = list(&body, "tasks", row.case);
    let task = tasks.first().unwrap_or_else(|| {
        panic!("case {:?}: expected RunTask to place one task, got {body}", row.case)
    });
    string(task, "taskArn", row.case)
}

/// One task, as `DescribeTasks` reports it.
async fn describe(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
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
        .unwrap_or_else(|| panic!("case {case:?}: expected the task {task_arn} back, got {body}"))
}

/// That task once it has SETTLED — up, or stopped — looked for until it has.
async fn settled(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    poll_until(
        case,
        &format!("the task to settle at {RUNNING} or {STOPPED}"),
        || describe(router, task_arn, case),
        |task| task["lastStatus"] == json!(RUNNING) || task["lastStatus"] == json!(STOPPED),
    )
    .await
}

/// The one container of `task`.
fn only_container(task: &Value, case: &str) -> Value {
    let containers = list(task, "containers", case);
    assert_eq!(
        containers.len(),
        1,
        "case {case:?}: expected the one container the revision declares, got {task}"
    );
    containers
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected one container, got {task}"))
}

/// Everything the rule says of a task whose image WAS fetched and whose program has not ended:
/// it is up, nothing is recorded about a stop of it, its container reports no exit status, and
/// the digest the registry resolved for the release is reported for the image it ran.
///
/// `when` names the phase the reading was taken in, so a failure says which read of the row
/// failed.
fn assert_up(task: &Value, row: &Row, when: &str) {
    let case = format!("{}, {when}", row.case);
    let case = case.as_str();
    assert_eq!(
        task["lastStatus"], json!(RUNNING),
        "case {case:?}: expected a task whose reference {} names a release to be {RUNNING}, got \
         {task}",
        row.image
    );
    assert_eq!(
        task["desiredStatus"], json!(RUNNING),
        "case {case:?}: expected the task to be wanted {RUNNING}, got {task}"
    );
    for member in ["stopCode", "stoppedReason", "stoppedAt", "stoppingAt"] {
        assert_absent(task, member, case);
    }
    let container = only_container(task, case);
    assert_eq!(
        container["lastStatus"], json!(RUNNING),
        "case {case:?}: expected the container to be {RUNNING}, got {container}"
    );
    assert_absent(&container, "exitCode", case);
    let digest = string(&container, "imageDigest", case);
    assert!(
        is_sha256_digest(&digest),
        "case {case:?}: expected the manifest digest the registry resolved for {}, got \
         {digest:?}",
        row.image
    );
}

/// Everything the rule says of a task whose reference resolved to NO image: it never started,
/// and the stop it earns is the one a launch that failed before its containers ran carries,
/// reporting the reference the registry answered nothing for.
fn assert_failed_to_start(task: &Value, row: &Row) {
    let case = row.case;
    assert_eq!(
        task["lastStatus"], json!(STOPPED),
        "case {case:?}: expected a task whose reference {} names no image to be {STOPPED}, got \
         {task}",
        row.image
    );
    assert_eq!(
        string(task, "stopCode", case),
        TASK_FAILED_TO_START,
        "case {case:?}: expected stopCode {TASK_FAILED_TO_START}, got {task}"
    );
    let reason = string(task, "stoppedReason", case);
    for expected in [CANNOT_PULL, NOT_FOUND, row.image] {
        assert!(
            reason.contains(expected),
            "case {case:?}: expected the stoppedReason to report {expected:?}, got {reason:?}"
        );
    }
    // "The Unix timestamp for the time when the task started (the task transitioned from the
    // PENDING state to the RUNNING state)" — a task that never ran has none.
    assert_absent(task, "startedAt", case);
    let container = only_container(task, case);
    assert_absent(&container, "exitCode", case);
}

/// RULE: a reference naming a release of the mirrored server image — a branch, a variant of one
/// or a moving channel, under any spelling of that one repository — is fetched and holds its
/// task RUNNING on the image's own command, while a tag the repository publishes no release
/// under stops the task before it ever starts.
#[tokio::test]
async fn a_release_of_a_mirrored_server_image_is_fetched_and_holds_its_task_running() {
    let router = service();
    create_cluster(&router, CLUSTER, "the cluster every row's task runs in").await;

    for row in ROWS {
        register(&router, row).await;
    }
    // Every row's task is placed up front, so each row's own clock-owed start runs beside the
    // others rather than one row's after another's.
    let mut placed: Vec<String> = Vec::new();
    for row in ROWS {
        placed.push(run(&router, row).await);
    }

    for (row, task_arn) in ROWS.iter().zip(&placed) {
        let task = settled(&router, task_arn, row.case).await;
        if row.released {
            assert_up(&task, row, "once its start has fallen due");
        } else {
            assert_failed_to_start(&task, row);
        }
    }

    // Read every running row again, now that the other rows' waits have run: a task held up by
    // a server that does not end is still up, and the reads above took nothing from it.
    for (row, task_arn) in ROWS.iter().zip(&placed).filter(|(row, _)| row.released) {
        let task = describe(&router, task_arn, row.case).await;
        assert_up(&task, row, "on a later read");
    }
}
