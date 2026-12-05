// SPDX-License-Identifier: CC0-1.0

//! The ATTACH of an `awsvpc` task's elastic network interface is the AGENT's to complete, so
//! Amazon ECS leaves the attachment `ATTACHING` long enough for that agent to read it there
//! and report it — driven end to end over the shared wire harness in [`crate::ecs_wire`].
//!
//! The rule under test, over the class rather than over one request:
//!
//! > The step that takes a task's `ElasticNetworkInterface` attachment to `ATTACHED` is the
//! > one the container agent on the host reports (`SubmitAttachmentStateChanges` is "sent to
//! > acknowledge that an attachment changed states" and its one accepted status is
//! > `ATTACHED`), so Amazon ECS creates the interface, takes it as far as `ATTACHING`, and
//! > leaves it there while that report is outstanding — a window that OUTLASTS the cadence a
//! > client reads a task back at, or the agent plane could never be reached. The report then
//! > applies to the attachment it named, which `DescribeTasks` reports `ATTACHED`, and the
//! > task — which does not run before its networking is in place — comes up. A task whose
//! > host runs no agent of this account's is attached by Amazon ECS itself, so no task is
//! > left provisioning for a report nobody is going to make.
//!
//! The docs the rule is read off:
//!
//! * `Attachment$status`: "The status of the attachment. Valid values are `PRECREATED`,
//!   `CREATED`, `ATTACHING`, `ATTACHED`, `DETACHING`, `DETACHED`, `DELETED`, and `FAILED`"
//!   (`smithy_query(query="doc", shape="Attachment", member="status")`).
//! * `SubmitAttachmentStateChanges`: "Sent to acknowledge that an attachment changed states",
//!   input `{cluster, attachments}` -> `{acknowledgment}`.
//! * `RegisterTaskDefinition$networkMode`: "If the network mode is `awsvpc`, the task is
//!   allocated an elastic network interface".
//! * `Task$connectivity`/`$connectivityAt`: a task is `CONNECTED` once the networking it runs
//!   with is in place.
//!
//! The rows differ along which launch path placed the task (`RunTask`, `StartTask`, a
//! service's own scheduler) and along WHOSE agent completes the attach — the agent of a
//! container instance registered to the cluster, and the infrastructure Amazon Web Services
//! manages, which runs none of this account's.
//!
//! Every wait here is a wait for a CONDITION, never for a span, and nothing reaches into the
//! state struct: every value asserted is read back through `DescribeTasks`.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::{
    AGENT_ATTACH_WINDOW, TASK_READ_INTERVAL,
};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, cluster_with_capacity, list, ok, poll_until, register_capacity,
    service, string, AWSVPC_START, POLL_BUDGET,
};
use crate::task_lifecycle::container;

/// The image every container below starts from; irrelevant to these rules, so one value.
const IMAGE: &str = "public.ecr.aws/nginx/nginx:latest";

/// `Attachment$type` of the interface an `awsvpc` task is allocated.
const ELASTIC_NETWORK_INTERFACE: &str = "ElasticNetworkInterface";

/// The `Attachment$status` Amazon ECS takes the interface to and LEAVES it at for the agent.
const ATTACHING: &str = "ATTACHING";

/// The `Attachment$status` the agent's report names — the one state change it sends.
const ATTACHED: &str = "ATTACHED";

/// Which launch placed the task of one row.
#[derive(Clone, Copy)]
enum Launch {
    RunTask,
    StartTask,
    CreateService,
}

/// Register one `awsvpc` revision of `family`, Fargate-compatible when `fargate`.
async fn register_definition(
    router: &MultiServiceRouter,
    family: &str,
    fargate: bool,
    case: &str,
) {
    let mut request = json!({
        "family": family,
        "networkMode": "awsvpc",
        "containerDefinitions": [container("app", IMAGE)],
    });
    if fargate {
        request["cpu"] = json!("256");
        request["memory"] = json!("512");
        request["requiresCompatibilities"] = json!(["FARGATE"]);
    }
    ok(router, "RegisterTaskDefinition", request, case).await;
}

/// One task of `family`, launched into `cluster` through `path` with the launch type
/// `launch_type`, and the ARN it was placed under.
async fn launch(
    router: &MultiServiceRouter,
    path: Launch,
    cluster: &str,
    family: &str,
    launch_type: &str,
    case: &str,
) -> String {
    match path {
        Launch::RunTask => {
            let body = ok(
                router,
                "RunTask",
                json!({
                    "cluster": cluster,
                    "taskDefinition": family,
                    "count": 1,
                    "launchType": launch_type,
                    "networkConfiguration": awsvpc_network_configuration(),
                }),
                case,
            )
            .await;
            string(&list(&body, "tasks", case)[0], "taskArn", case)
        }
        Launch::StartTask => {
            let host = register_capacity(router, cluster, case).await;
            let body = ok(
                router,
                "StartTask",
                json!({
                    "cluster": cluster,
                    "taskDefinition": family,
                    "containerInstances": [host],
                    "networkConfiguration": awsvpc_network_configuration(),
                }),
                case,
            )
            .await;
            string(&list(&body, "tasks", case)[0], "taskArn", case)
        }
        Launch::CreateService => {
            let service_name = format!("svc{family}");
            ok(
                router,
                "CreateService",
                json!({
                    "cluster": cluster,
                    "serviceName": service_name,
                    "taskDefinition": family,
                    "desiredCount": 1,
                    "launchType": launch_type,
                    "networkConfiguration": awsvpc_network_configuration(),
                }),
                case,
            )
            .await;
            // The scheduler places the task; a listing names it once it has.
            let listed = poll_until(
                case,
                "the service's scheduler to place its task",
                || {
                    ok(
                        router,
                        "ListTasks",
                        json!({ "cluster": cluster, "serviceName": service_name.as_str() }),
                        case,
                    )
                },
                |body| !list(body, "taskArns", case).is_empty(),
            )
            .await;
            list(&listed, "taskArns", case)[0]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected a task ARN, got {listed}"))
                .to_string()
        }
    }
}

/// One task as `DescribeTasks` reports it — the stored record, not the answer of the call
/// that placed it.
async fn describe_task(
    router: &MultiServiceRouter,
    cluster: &str,
    task_arn: &str,
    case: &str,
) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": cluster, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the one task back, got {body}"))
}

/// The one attachment an `awsvpc` task holds.
fn only_attachment(task: &Value, case: &str) -> Value {
    let attachments = list(task, "attachments", case);
    assert_eq!(
        attachments.len(),
        1,
        "case {case:?}: expected the one interface an awsvpc task is allocated, got {task}"
    );
    attachments[0].clone()
}

/// How long a poll of these suites keeps looking: the whole start of an `awsvpc` task plus
/// the shared, generous budget — so only a condition that never holds ends a row.
fn deadline() -> Instant {
    Instant::now() + AWSVPC_START + POLL_BUDGET
}

/// Look at `task_arn` AT THE CADENCE a client reads a task back at, until the interface it
/// was allocated is reported `ATTACHING`, and answer that attachment.
///
/// This is the poll the agent plane is reached through: the `tasks-running` waiter AWS ships
/// for this service polls `DescribeTasks` every [`TASK_READ_INTERVAL`], so a client that
/// waits on a task the way AWS tells it to sees `ATTACHING` only if the window Amazon ECS
/// leaves the interface in it OUTLASTS that cadence. A poll, not a wait: it stops the instant
/// the status holds, and only gives up at a deadline generous enough for a loaded machine.
async fn attaching_at_the_read_cadence(
    router: &MultiServiceRouter,
    cluster: &str,
    task_arn: &str,
    case: &str,
) -> Value {
    let give_up = deadline();
    loop {
        let task = describe_task(router, cluster, task_arn, case).await;
        let attachment = only_attachment(&task, case);
        if string(&attachment, "status", case) == ATTACHING {
            return attachment;
        }
        assert!(
            Instant::now() < give_up,
            "case {case:?}: expected a client reading at the cadence AWS's own task waiters \
             use to find the interface ATTACHING, got {task}"
        );
        ::tokio::time::sleep(TASK_READ_INTERVAL).await;
    }
}

#[tokio::test]
async fn amazon_ecs_leaves_an_interface_attaching_for_the_agent_that_completes_the_attach() {
    // The rows span the launch paths that place a task of this service — the attach is the
    // agent's to complete whoever placed the task it belongs to.
    let rows: [(&str, Launch); 3] = [
        ("RunTask", Launch::RunTask),
        ("StartTask", Launch::StartTask),
        ("a service's own scheduler", Launch::CreateService),
    ];

    for (index, (case, path)) in rows.into_iter().enumerate() {
        // A cluster of its own per row, so one row's task cannot take the capacity another's
        // needs and no row's clock is another's.
        let router = service();
        let cluster = format!("agentattach{index}");
        cluster_with_capacity(&router, &cluster, case).await;
        let family = format!("agentattachfam{index}");
        register_definition(&router, &family, false, case).await;
        let task_arn = launch(&router, path, &cluster, &family, "EC2", case).await;

        // Amazon ECS creates the interface and takes it as far as ATTACHING, where a client
        // reading the task at the cadence AWS tells it to really finds it.
        let attaching = attaching_at_the_read_cadence(&router, &cluster, &task_arn, case).await;
        let attachment_id = string(&attaching, "id", case);
        assert_eq!(
            attaching["type"].as_str(),
            Some(ELASTIC_NETWORK_INTERFACE),
            "case {case:?}: expected the interface the network mode allocates, got {attaching}"
        );

        // The agent reports the attach it completed, and that report is what the record then
        // holds — read back off the task, not off the answer of the call that made it.
        let acknowledged = ok(
            &router,
            "SubmitAttachmentStateChanges",
            json!({
                "cluster": cluster,
                "attachments": [{ "attachmentArn": attachment_id, "status": ATTACHED }],
            }),
            case,
        )
        .await;
        assert_eq!(
            acknowledged["acknowledgment"].as_str(),
            Some("ACK"),
            "case {case:?}: the agent is told its report was taken, got {acknowledged}"
        );
        let reported =
            only_attachment(&describe_task(&router, &cluster, &task_arn, case).await, case);
        assert_eq!(
            (reported["id"].as_str(), reported["status"].as_str()),
            (Some(attachment_id.as_str()), Some(ATTACHED)),
            "case {case:?}: expected the attachment the report named to hold ATTACHED, got \
             {reported}"
        );

        // And the task, whose launch was waiting for that networking, comes up on it.
        let running = poll_until(
            case,
            "the task whose interface the agent attached to run and be CONNECTED",
            || describe_task(&router, &cluster, &task_arn, case),
            |task| {
                task["lastStatus"] == json!("RUNNING") && task["connectivity"] == json!("CONNECTED")
            },
        )
        .await;
        assert_eq!(
            only_attachment(&running, case)["status"].as_str(),
            Some(ATTACHED),
            "case {case:?}: a running task's interface stays the one the agent attached, got \
             {running}"
        );
    }
}

#[tokio::test]
async fn an_interface_no_agent_reports_is_attached_by_amazon_ecs_itself() {
    // The rows span WHOSE agent would complete the attach: the agent of a container instance
    // registered to the cluster, which this launch never has report, and the infrastructure
    // Amazon Web Services manages, which runs no agent of this account at all. Neither task
    // is left provisioning: Amazon ECS stands in for the report that never comes.
    let rows: [(&str, &str, bool); 2] = [
        ("a task on a registered container instance", "EC2", false),
        (
            "a task on the infrastructure Amazon Web Services manages",
            "FARGATE",
            true,
        ),
    ];

    for (index, (case, launch_type, fargate)) in rows.into_iter().enumerate() {
        let router = service();
        let cluster = format!("unreportedattach{index}");
        cluster_with_capacity(&router, &cluster, case).await;
        let family = format!("unreportedfam{index}");
        register_definition(&router, &family, fargate, case).await;
        let task_arn = launch(
            &router,
            Launch::RunTask,
            &cluster,
            &family,
            launch_type,
            case,
        )
        .await;

        let running = poll_until(
            case,
            "the task to run with its interface attached",
            || describe_task(&router, &cluster, &task_arn, case),
            |task| {
                task["lastStatus"] == json!("RUNNING")
                    && task["attachments"][0]["status"] == json!(ATTACHED)
            },
        )
        .await;
        assert_eq!(
            (
                only_attachment(&running, case)["type"].as_str(),
                running["connectivity"].as_str(),
            ),
            (Some(ELASTIC_NETWORK_INTERFACE), Some("CONNECTED")),
            "case {case:?}: expected a running task on an attached interface, got {running}"
        );
    }
}

#[test]
fn the_window_left_for_the_agent_outlasts_the_cadence_a_client_reads_a_task_at() {
    // The floor the window has to clear, pinned without a wall clock: a status that does not
    // outlast the interval a client re-reads the task at is one that client can step over
    // without ever seeing it, and the agent plane is reached through this one. The cadence is
    // the `tasks-running` waiter's, 6 seconds.
    assert_eq!(
        TASK_READ_INTERVAL,
        Duration::from_secs(6),
        "the cadence AWS's own task waiters read DescribeTasks at, got {TASK_READ_INTERVAL:?}"
    );
    assert!(
        AGENT_ATTACH_WINDOW > TASK_READ_INTERVAL,
        "expected the window left for the agent to outlast the {TASK_READ_INTERVAL:?} cadence \
         a client reads a task at, got {AGENT_ATTACH_WINDOW:?}"
    );
}
