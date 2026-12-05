// SPDX-License-Identifier: CC0-1.0

//! A Fargate task whose essential container's image names a repository an Amazon ECR PULL
//! THROUGH CACHE rule covers, and what that task reports while its program is still running.
//!
//! The rule under test, over the whole class rather than one launch:
//!
//! > Pulling through a cache rule is a question for the REGISTRY and nothing more: "a pull
//! > through cache rule provides a way to cache images from an upstream registry source in your
//! > Amazon ECR private registry" (`CreatePullThroughCacheRule`), so a reference under a rule's
//! > `ecrRepositoryPrefix` is served by caching the upstream image — the first pull of it mints
//! > the cache repository — and the container then runs the program its own definition names.
//! > What the task reports therefore follows from that program alone: `Task$lastStatus` is "the
//! > last known status for the task" and `Task$startedAt` "the time when the task transitioned
//! > from the `PENDING` state to the `RUNNING` state", so a task whose essential container's
//! > program is still running is `RUNNING`, wanted `RUNNING`, and carries that instant;
//! > `Task$stoppedReason` is "the reason that the task was stopped" and `Task$stopCode`
//! > classifies it, so a task that has not stopped carries neither, and
//! > `EssentialContainerExited` (`smithy_query(query="shape",shape="TaskStopCode")`) — "the task
//! > stopped because an essential container exited" — is recorded only once such a container's
//! > program has really ended, beside the `Container$exitCode` ("the exit code returned from the
//! > container") that program ended with. Which spelling the reference carries, which upstream
//! > repository and tag it resolves to, and whether the covering rule prepends an
//! > `upstreamRepositoryPrefix` of its own change none of it.
//!
//! The rows differ along what the rule generalises over: the SPELLING the reference is written
//! in (the `Repository$repositoryUri` Amazon ECR published for the cache repository — "the URI
//! for the repository. You can use this URI for container image push and pull operations" — and
//! the registry host AWS publishes), WHICH upstream repository and tag it resolves to, whether
//! the covering rule prepends an `upstreamRepositoryPrefix`, whether the cache repository was
//! created before the pull or minted BY it, the FORM the long-lived program takes (a wait that
//! is the whole shell program, the whole argument vector, a wait after a step that wrote, a wait
//! with no end of its own), and the BOUNDARY — a program that really ENDS, with a failing status
//! and with a successful one, which is the only thing that earns a stop record.
//!
//! Three crates have to agree, so each resource is created through the OWNING service's own API
//! over one shared engine: IAM holds the execution role Amazon ECS pulls as, Amazon ECR holds
//! the cache rules and the repositories the pulls cache into, and Amazon ECS runs the container.
//! Nothing reaches into a state struct: every value asserted is read back over the wire through
//! `DescribeTasks` and Amazon ECR's own `DescribeImages`.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    assert_absent, awsvpc_network_configuration, create_cluster, ecr, emulator_with_ecr_and_iam,
    iam, is_sha256_digest, list, ok, poll_until, present_count, string, ACCOUNT, SIGNED_REGION,
};

/// The cluster every row's task is placed into.
const CLUSTER: &str = "cachedimagerun";

/// The one container name every revision below declares.
const CONTAINER: &str = "app";

/// The upstream registry both rules below cache from: Amazon ECR Public, which ECR documents
/// as reached at this URL and which serves anonymously, so neither rule carries a credential.
const UPSTREAM_REGISTRY_URL: &str = "public.ecr.aws";

/// The `ecrRepositoryPrefix` of the rule that caches that registry's whole namespace, and of
/// the one that prepends an `upstreamRepositoryPrefix` of its own instead.
const ROOT_RULE_PREFIX: &str = "ptcroot";
const PREFIXED_RULE_PREFIX: &str = "ptcdocker";

/// The `upstreamRepositoryPrefix` the second rule prepends — "the repository name prefix to use
/// when caching images from the source registry" on the upstream side — so a reference under
/// that rule's own prefix resolves beneath it.
const UPSTREAM_PREFIX: &str = "docker/library";

/// The cache repositories the rows pull from: the first is the one a client creates ITSELF
/// before any pull, the rest are minted by the first pull of a reference under their rule's
/// prefix.
const PRE_CREATED_REPOSITORY: &str = "ptcroot/docker/library/busybox";
const SERVER_REPOSITORY: &str = "ptcroot/docker/library/httpd";
const PREFIXED_REPOSITORY: &str = "ptcdocker/busybox";

/// The service principal Amazon ECS assumes a task's execution role as.
const ECS_TASKS: &str = "ecs-tasks.amazonaws.com";

/// The AWS managed policy a client attaches to the role it passes as `executionRoleArn`, which
/// is what grants the two calls a pull makes against the registry.
const TASK_EXECUTION_POLICY: &str =
    "arn:aws:iam::aws:policy/service-role/AmazonECSTaskExecutionRolePolicy";

/// `Task$lastStatus`/`Container$lastStatus` members this suite names.
const RUNNING: &str = "RUNNING";
const STOPPED: &str = "STOPPED";

/// `Attachment$status` of an interface that is in place, which an `awsvpc` task holds while it
/// is up.
const ATTACHED: &str = "ATTACHED";

/// `Task$stopCode` of a task whose essential container exited, and the sentence Amazon ECS
/// words that stop with. Spelled out here rather than imported, so a wrong wording in the
/// implementation cannot make this suite pass.
const ESSENTIAL_CONTAINER_EXITED: &str = "EssentialContainerExited";
const ESSENTIAL_CONTAINER_EXITED_REASON: &str = "Essential container in task exited";

/// Which SPELLING a row writes its image reference in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spelling {
    /// The authority Amazon ECR published for a repository of this registry, which is what a
    /// client reads off `Repository$repositoryUri` and composes its reference on.
    Published,
    /// The registry host AWS publishes for a private registry,
    /// `<account>.dkr.ecr.<region>.amazonaws.com` (the Amazon ECR User Guide's pull form).
    AwsPublished,
}

/// What a row's container does with the program it is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ends {
    /// The program is still running for far longer than this suite reads the task over, so the
    /// task settles at `RUNNING` and is still there on every later read.
    RunsOn,
    /// The program ends with this status, which is the one thing that earns a stop record.
    Exits(i64),
}

/// One row: how it spells the cached reference, which repository and tag that reference names,
/// the program its single essential container is given, and what that program then does.
struct Row {
    case: &'static str,
    spelling: Spelling,
    repository: &'static str,
    tag: &'static str,
    /// `ContainerDefinition$entryPoint`, which the runtime exec's before the command.
    entry_point: Option<&'static [&'static str]>,
    /// `ContainerDefinition$command`.
    command: &'static [&'static str],
    ends: Ends,
}

const ROWS: &[Row] = &[
    Row {
        // The reported class: the reference a client composes on what Amazon ECR handed it for
        // the cache repository, running a wait.
        case: "the published repositoryUri of a pre-created cache repository, waiting",
        spelling: Spelling::Published,
        repository: PRE_CREATED_REPOSITORY,
        tag: "latest",
        entry_point: None,
        command: &["sh", "-c", "sleep 600"],
        ends: Ends::RunsOn,
    },
    Row {
        case: "the registry host AWS publishes, with the wait as the whole argument vector",
        spelling: Spelling::AwsPublished,
        repository: PRE_CREATED_REPOSITORY,
        tag: "1.36",
        entry_point: None,
        command: &["sleep", "900"],
        ends: Ends::RunsOn,
    },
    Row {
        // A rule that prepends an upstream prefix, into a repository no pull has minted yet.
        case: "a repository the pull mints under a rule that prepends an upstream prefix",
        spelling: Spelling::AwsPublished,
        repository: PREFIXED_REPOSITORY,
        tag: "1.37",
        entry_point: None,
        command: &["sh", "-c", "echo up; sleep 1200"],
        ends: Ends::RunsOn,
    },
    Row {
        case: "another upstream repository under the same rule, waiting with no end of its own",
        spelling: Spelling::Published,
        repository: SERVER_REPOSITORY,
        tag: "2.4",
        entry_point: None,
        command: &["sh", "-c", "sleep infinity"],
        ends: Ends::RunsOn,
    },
    Row {
        case: "the same wait spelled as an entry point and its argument, on a cached reference",
        spelling: Spelling::Published,
        repository: PREFIXED_REPOSITORY,
        tag: "stable",
        entry_point: Some(&["sleep"]),
        command: &["1800"],
        ends: Ends::RunsOn,
    },
    Row {
        // The boundary: a program that really ends is the one case a stop record states.
        case: "a cached reference whose program ends with a failing status",
        spelling: Spelling::AwsPublished,
        repository: PRE_CREATED_REPOSITORY,
        tag: "musl",
        entry_point: None,
        command: &["sh", "-c", "exit 7"],
        ends: Ends::Exits(7),
    },
    Row {
        case: "a cached reference whose program ends successfully",
        spelling: Spelling::Published,
        repository: SERVER_REPOSITORY,
        tag: "alpine",
        entry_point: None,
        command: &["sh", "-c", "echo done"],
        ends: Ends::Exits(0),
    },
];

/// The trust document admitting the assume Amazon ECS reaches a task's execution role by.
fn ecs_tasks_trust() -> String {
    json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": ECS_TASKS },
            "Action": "sts:AssumeRole",
        }],
    })
    .to_string()
}

/// Create the execution role every revision below names — through IAM's own API, with
/// [`TASK_EXECUTION_POLICY`] attached — and answer its ARN.
async fn execution_role(router: &MultiServiceRouter, name: &str, case: &str) -> String {
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", ecs_tasks_trust()),
        ],
        case,
    )
    .await;
    iam(
        router,
        "AttachRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyArn", TASK_EXECUTION_POLICY.to_string()),
        ],
        case,
    )
    .await;
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// Register the two pull through cache rules the rows pull through, create the ONE cache
/// repository a client makes itself, and answer the authority Amazon ECR published it under.
///
/// Every other cache repository is left absent: a repository under a rule's prefix is minted by
/// the FIRST pull of a reference into it, which is what those rows exercise.
async fn seed_registry(router: &MultiServiceRouter, case: &str) -> String {
    for (prefix, upstream_prefix) in [
        (ROOT_RULE_PREFIX, None),
        (PREFIXED_RULE_PREFIX, Some(UPSTREAM_PREFIX)),
    ] {
        let mut request = json!({
            "ecrRepositoryPrefix": prefix,
            "upstreamRegistryUrl": UPSTREAM_REGISTRY_URL,
        });
        if let Some(upstream_prefix) = upstream_prefix {
            request["upstreamRepositoryPrefix"] = json!(upstream_prefix);
        }
        let created = ecr(router, "CreatePullThroughCacheRule", request, case).await;
        assert_eq!(
            string(&created, "ecrRepositoryPrefix", case),
            prefix,
            "case {case:?}: expected the stored rule to carry the prefix the request asked \
             for, got {created}"
        );
    }
    let created = ecr(
        router,
        "CreateRepository",
        json!({ "repositoryName": PRE_CREATED_REPOSITORY }),
        case,
    )
    .await;
    let uri = string(&created["repository"], "repositoryUri", case);
    let (authority, path) = uri.split_once('/').unwrap_or_else(|| {
        panic!("case {case:?}: expected a repositoryUri carrying a registry host, got {uri:?}")
    });
    assert_eq!(
        path, PRE_CREATED_REPOSITORY,
        "case {case:?}: expected the repositoryUri's path to be the repository name, got {uri:?}"
    );
    authority.to_string()
}

/// The image reference one row's container names.
fn image_of(row: &Row, published_authority: &str) -> String {
    let authority = match row.spelling {
        Spelling::Published => published_authority.to_string(),
        Spelling::AwsPublished => format!("{ACCOUNT}.dkr.ecr.{SIGNED_REGION}.amazonaws.com"),
    };
    format!("{authority}/{}:{}", row.repository, row.tag)
}

/// Register one row's FARGATE/`awsvpc` revision and place one task of it, answering the task's
/// ARN.
async fn place(
    router: &MultiServiceRouter,
    index: usize,
    row: &Row,
    execution_role_arn: &str,
    published_authority: &str,
) -> String {
    let case = row.case;
    let mut container = json!({
        "name": CONTAINER,
        "image": image_of(row, published_authority),
        "essential": true,
        "command": row.command,
    });
    if let Some(entry_point) = row.entry_point {
        container["entryPoint"] = json!(entry_point);
    }
    let family = format!("cachedimagefamily{index}");
    let definition = json!({
        "family": &family,
        "networkMode": "awsvpc",
        "requiresCompatibilities": ["FARGATE"],
        "cpu": "256",
        "memory": "512",
        "executionRoleArn": execution_role_arn,
        "containerDefinitions": [container],
    });
    ok(router, "RegisterTaskDefinition", definition, case).await;
    let placed = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": &family,
            "launchType": "FARGATE",
            "networkConfiguration": awsvpc_network_configuration(),
            "count": 1,
        }),
        case,
    )
    .await;
    let tasks = list(&placed, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {placed}"
    );
    assert!(
        list(&placed, "failures", case).is_empty(),
        "case {case:?}: expected the placement to report no failure, got {placed}"
    );
    string(&tasks[0], "taskArn", case)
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

/// The one container of a described task.
fn only_container(task: &Value, case: &str) -> Value {
    let containers = list(task, "containers", case);
    assert_eq!(
        containers.len(),
        1,
        "case {case:?}: expected the one container the revision declares, got {task}"
    );
    containers[0].clone()
}

/// What every row's task reports about the PULL that preceded its containers: the instants the
/// fetch took, and the manifest digest the registry resolved the cached reference to.
fn assert_pulled(task: &Value, case: &str) {
    for member in ["pullStartedAt", "pullStoppedAt"] {
        assert!(
            !task[member].is_null(),
            "case {case:?}: expected the {member} of the pull the launch made, got {task}"
        );
    }
    let container = only_container(task, case);
    let digest = string(&container, "imageDigest", case);
    assert!(
        is_sha256_digest(&digest),
        "case {case:?}: expected the manifest digest the registry served the cached reference \
         under, got {digest:?}"
    );
}

/// Everything the rule says of a task whose program has not ended: it is up, it records when it
/// started, the interface it was allocated is in place, and nothing about a stop of it is
/// reported.
///
/// `when` names the phase the reading was taken in, so a failure says which read of the row
/// failed — and the case names the PROGRAM the row's container is still performing, so a task
/// found stopped here reports what should still have been running in it.
fn assert_up(task: &Value, row: &Row, when: &str) {
    let case = format!(
        "{}, running {:?} after {:?}, {when}",
        row.case,
        row.command,
        row.entry_point.unwrap_or_default(),
    );
    let case = case.as_str();
    assert_eq!(
        string(task, "lastStatus", case),
        RUNNING,
        "case {case:?}: expected the task to be {RUNNING}, got {task}"
    );
    assert_eq!(
        string(task, "desiredStatus", case),
        RUNNING,
        "case {case:?}: expected the task to be wanted {RUNNING}, got {task}"
    );
    assert!(
        task["startedAt"].as_f64().is_some(),
        "case {case:?}: expected the instant the task started at, got {task}"
    );
    for member in ["stopCode", "stoppedReason", "stoppedAt", "stoppingAt"] {
        assert_absent(task, member, case);
    }
    let attachments = list(task, "attachments", case);
    assert_eq!(
        attachments.len(),
        1,
        "case {case:?}: expected the one interface an awsvpc task is allocated, got {task}"
    );
    assert_eq!(
        string(&attachments[0], "status", case),
        ATTACHED,
        "case {case:?}: expected the task's interface to be in place, got {task}"
    );
    let container = only_container(task, case);
    assert_eq!(
        string(&container, "lastStatus", case),
        RUNNING,
        "case {case:?}: expected the container to be {RUNNING}, got {container}"
    );
    assert_absent(&container, "exitCode", case);
}

/// RULE: a Fargate task whose essential container's image names a repository an Amazon ECR pull
/// through cache rule covers reaches RUNNING and stays there while that container's program is
/// still running, and only a program that really ended earns `EssentialContainerExited` with
/// that program's own exit status.
#[tokio::test]
async fn a_task_on_a_cached_image_runs_while_its_program_waits() {
    let router = emulator_with_ecr_and_iam();
    create_cluster(&router, CLUSTER, "the cluster every row's task is placed into").await;
    let published_authority = seed_registry(&router, "the registry's records").await;
    let role = execution_role(&router, "cachedimagepull", "the execution role").await;

    // Every row's task is placed up front, so each row's clock-owed start runs beside the
    // others rather than one row's after another's.
    let mut placed: Vec<String> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        placed.push(place(&router, index, row, &role, &published_authority).await);
    }

    // The rows whose program does not end: each task settles at RUNNING, having pulled.
    for (row, task_arn) in ROWS.iter().zip(&placed) {
        if row.ends != Ends::RunsOn {
            continue;
        }
        let case = row.case;
        let task = poll_until(
            case,
            &format!("the task to reach {RUNNING}"),
            || describe(&router, task_arn, case),
            // A task that STOPPED is settled too: the poll ends on it so the assertion below
            // reports the stop rather than timing out on it.
            |task| task["lastStatus"] == json!(RUNNING) || task["lastStatus"] == json!(STOPPED),
        )
        .await;
        assert_up(&task, row, "once its start has fallen due");
        assert_pulled(&task, case);
    }

    // The boundary rows: a program that really ended is what a stop record states, carrying the
    // status that program ended with.
    for (row, task_arn) in ROWS.iter().zip(&placed) {
        let Ends::Exits(status) = row.ends else {
            continue;
        };
        let case = row.case;
        let task = poll_until(
            case,
            "the task to stop on the status its program ended with",
            || describe(&router, task_arn, case),
            |task| task["lastStatus"] == json!(STOPPED),
        )
        .await;
        assert_eq!(
            string(&task, "stopCode", case),
            ESSENTIAL_CONTAINER_EXITED,
            "case {case:?}: expected the stop its essential container's exit earns, got {task}"
        );
        assert_eq!(
            string(&task, "stoppedReason", case),
            ESSENTIAL_CONTAINER_EXITED_REASON,
            "case {case:?}: expected the sentence Amazon ECS words that stop with, got {task}"
        );
        let container = only_container(&task, case);
        assert_eq!(
            present_count(&container, "exitCode", case),
            Some(status),
            "case {case:?}: expected the status the container's own program ended with, got \
             {container}"
        );
        assert_pulled(&task, case);
    }

    // The import each pull made, read back through the REGISTRY's own report of what the cache
    // repository holds: the tag that was pulled is in it, under the digest of the manifest the
    // registry stored — including for the repositories no call created, which the first pull of
    // a reference into them minted.
    for row in ROWS {
        let case = row.case;
        let described = ecr(
            &router,
            "DescribeImages",
            json!({ "repositoryName": row.repository }),
            case,
        )
        .await;
        let cached = list(&described, "imageDetails", case)
            .into_iter()
            .find(|detail| {
                detail["imageTags"]
                    .as_array()
                    .is_some_and(|tags| tags.contains(&json!(row.tag)))
            })
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the cache repository {:?} to hold the tag {:?} the \
                     pull cached, got {described}",
                    row.repository, row.tag
                )
            });
        let digest = string(&cached, "imageDigest", case);
        assert!(
            is_sha256_digest(&digest),
            "case {case:?}: expected the cached image's manifest digest, got {digest:?}"
        );
    }

    // Read every running row again, now that the rows whose programs ended have stopped and
    // every clock pass those reads drove has run: a task held up by a program that does not end
    // is still up, and nothing those reads did took it down.
    for (row, task_arn) in ROWS.iter().zip(&placed) {
        if row.ends != Ends::RunsOn {
            continue;
        }
        let case = row.case;
        let task = describe(&router, task_arn, case).await;
        assert_up(&task, row, "on a later read");
    }
}
