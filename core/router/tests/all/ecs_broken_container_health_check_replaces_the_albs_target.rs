// SPDX-License-Identifier: CC0-1.0

//! A container behind an Application Load Balancer that STOPS passing its own `healthCheck` is
//! replaced, and the load balancer's target group follows the replacement.
//!
//! RULE: **a container health check a task definition declares is run again every `interval` for
//! as long as the container runs, so a container whose command begins exiting non-zero reports
//! `healthStatus` UNHEALTHY after `retries` consecutive failures however long it had been
//! HEALTHY; the ECS service scheduler then stops that task — the stop its own code and its own
//! wording name — and places a replacement, whose address becomes the target group's healthy
//! target while the stopped task's address stops being one; so a client dialling the load
//! balancer's published address is answered by the service's container both before and after.**
//!
//! The grounds. `HealthCheck$command` is "the command that the container runs to determine if it
//! is healthy ... An exit code of 0 indicates success, and non-zero exit code indicates failure",
//! `interval` "the time period in seconds between each health check execution" and `retries` "the
//! number of times to retry a failed health check before the container is considered unhealthy";
//! `HealthStatus` gives the two readings ("`HEALTHY` — The container health check has passed
//! successfully", "`UNHEALTHY` — The container health check has failed"). A service "runs and
//! maintains your desired number of tasks" and "replaces tasks that fail or stop"
//! (`CreateService`), and `CreateService$healthCheckGracePeriodSeconds` is "the period of time, in
//! seconds, that the Amazon ECS service scheduler ignores unhealthy Elastic Load Balancing, VPC
//! Lattice, and container health checks after a task has first started" — a period there would be
//! nothing to ignore for if the scheduler did not act on those checks. `TargetHealth$State` is
//! then what Elastic Load Balancing v2 reports of each registration
//! (`smithy_query(query="shape",shape="TargetHealth")`).
//!
//! Three crates have to agree for that to hold, which is why this suite lives here: Amazon ECS
//! runs the container, probes it, stops the task its probe condemned and places the replacement;
//! Amazon EC2 owns the network, the addresses the two tasks hold and the security-group rule that
//! lets a check arrive; and Elastic Load Balancing v2 holds the registrations, reports their
//! health and answers the client. The fixtures for this topology belong to
//! [`crate::ecs_alb_serves_its_awsvpc_tasks_container`] and are driven from there rather than
//! copied.
//!
//! WHAT makes the command start failing here is the container's own server: the probe tests for a
//! file the container's program wrote, and a script under that server's CGI directory removes it —
//! so the change is made through the data plane a client reaches, exactly as a container that
//! degrades after startup makes it, and nothing reaches into any state struct. WHICH change it is
//! and how many retries it takes to be believed are the table in the owning crate's own suite
//! (`tests/all/health_check_re_evaluated_for_the_life_of_the_container.rs`); this suite is the one
//! row that carries the whole chain across the three services.
//!
//! Every clock-owed move — the task's start, the registration it owes, the verdict the checks
//! reach, the stop the scheduler owes and the replacement it places — is POLLED for until it
//! holds, never slept for, and each deadline is generous: what is asserted is that the move
//! HAPPENS, not how fast this host runs.

use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The fixtures of this topology, which the suite that owns them vends (see its `emulator` doc):
// the three-service emulator over one engine, the network, the front door, and the two readers of
// a target group's registrations and of the published address.
use crate::ecs_alb_serves_its_awsvpc_tasks_container::{
    dialled, ecs_ok, elbv2, emulator, front_door, get, health, seed_network, CLUSTER, CONTAINER,
    HEALTHY,
};

/// The names this suite's own resources take.
const FAMILY: &str = "brokenprobefamily";
const SERVICE: &str = "brokenprobesvc";
const GROUP_NAME: &str = "brokenprobe-tg";
const LOAD_BALANCER_NAME: &str = "brokenprobe-lb";

/// The port the container's server listens on, which is the `containerPort` the revision
/// declares, the port the binding names and the target group's own.
const PORT: i64 = 80;

/// The directory the `nginx` image serves, which is where the container's program writes the page
/// it serves and the script its CGI directory runs.
const DOCUMENT_ROOT: &str = "/usr/share/nginx/html";

/// The file the container's `healthCheck` command tests for, and which the script removes.
const SENTINEL: &str = "/tmp/healthy";

/// What the container's own program writes into the page it serves, and what its script writes
/// when it has removed the sentinel — so a body anything else produced fails an assertion.
const MARKER: &str = "BROKEN-PROBE-BODY";
const BREAK_CONFIRMATION: &str = "BROKEN-PROBE-BODY-BREAK-OK";

/// The word that ends the script's text in the program below: the container writes the script as
/// the document of a here-document, with the word QUOTED so nothing inside it is expanded by the
/// shell writing it out.
const SCRIPT_DELIMITER: &str = "BREAKSCRIPT";

/// The `interval`, `timeout` and `startPeriod` the check declares, each inside the range its own
/// member publishes ("You may specify between 5 and 300 seconds", "between 2 and 60 seconds",
/// "between 0 and 300 seconds"), and the `retries` it asks to be believed on.
///
/// The fewest retries the member admits ("You may specify between 1 and 10 retries"), so the
/// verdict this chain turns on arrives in the least the configuration allows; how many
/// consecutive failures it takes is the table in the owning crate's own suite.
const INTERVAL_SECONDS: i64 = 5;
const TIMEOUT_SECONDS: i64 = 2;
const START_PERIOD_SECONDS: i64 = 10;
const RETRIES: i64 = 1;

/// The grace period the service declares: the span the scheduler "ignores unhealthy ... container
/// health checks after a task has first started", short enough that the stop this chain waits for
/// is not held off beyond it.
const GRACE_PERIOD_SECONDS: i64 = 10;

/// The two `HealthStatus` readings this suite reads back through `DescribeTasks`.
const CONTAINER_HEALTHY: &str = "HEALTHY";
const CONTAINER_UNHEALTHY: &str = "UNHEALTHY";

/// `Task$stopCode` of a stop the service scheduler made, and the sentence Amazon ECS words a stop
/// for a failed container health check in.
const SCHEDULER_STOP_CODE: &str = "ServiceSchedulerInitiated";
const HEALTH_CHECK_FAILED_REASON: &str = "Task failed container health checks";

/// The number of checks a registration takes to reach each verdict, the fewest the members admit
/// ("the range is 2-10"): this chain waits for two healthy verdicts, one per task, so they are
/// asked for in the least the configuration allows.
const THRESHOLD: &str = "2";

/// The status the container's server answers the page and the script with.
const OK: u16 = 200;

/// How long one clock-owed move is waited for, and how often it is looked at again. Generous on
/// purpose: the deadline is only here so a failure is a failure rather than a hang, and every
/// poll stops the instant its own condition holds.
const DEADLINE: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(100);

/// The PROGRAM the container runs: it makes the CGI directory under the root its server serves,
/// writes the page it serves, writes the script that removes the file its own health check tests
/// for, writes that file, and then holds the container by running the image's server in the
/// foreground.
fn container_program() -> String {
    format!(
        "mkdir -p {DOCUMENT_ROOT}/cgi-bin\n\
         echo {MARKER} > {DOCUMENT_ROOT}/index.html\n\
         cat > {DOCUMENT_ROOT}/cgi-bin/break <<'{SCRIPT_DELIMITER}'\n\
         #!/bin/sh\n\
         rm -f {SENTINEL}\n\
         echo {BREAK_CONFIRMATION}\n\
         {SCRIPT_DELIMITER}\n\
         touch {SENTINEL}\n\
         nginx -g 'daemon off;'\n"
    )
}

/// Register the `awsvpc`, Fargate-compatible revision whose one container runs that program under
/// the health check this chain turns on, and answer its ARN.
async fn register_revision(router: &MultiServiceRouter) -> String {
    let registered = ecs_ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": FAMILY,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [{
                "name": CONTAINER,
                "image": "public.ecr.aws/docker/library/nginx:alpine",
                "memory": 128,
                "essential": true,
                "portMappings": [{ "containerPort": PORT }],
                "command": ["/bin/sh", "-c", container_program()],
                "healthCheck": {
                    "command": ["CMD-SHELL", format!("test -f {SENTINEL}")],
                    "interval": INTERVAL_SECONDS,
                    "timeout": TIMEOUT_SECONDS,
                    "retries": RETRIES,
                    "startPeriod": START_PERIOD_SECONDS,
                },
            }],
        }),
    )
    .await;
    registered["taskDefinition"]["taskDefinitionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("the registration must answer an ARN, got {registered}"))
        .to_string()
}

/// Create the service of `revision`: one task, bound to `group` on the container's port, with the
/// grace period this chain declares and bounds that let the scheduler stop the one task it holds
/// and launch a replacement ("the scheduler stops the unhealthy tasks one-by-one ... to clear up
/// capacity to launch replacement tasks").
async fn create_service(
    router: &MultiServiceRouter,
    subnet: &str,
    task_group: &str,
    revision: &str,
    group: &str,
) {
    ecs_ok(
        router,
        "CreateService",
        json!({
            "cluster": CLUSTER,
            "serviceName": SERVICE,
            "taskDefinition": revision,
            "desiredCount": 1,
            "launchType": "FARGATE",
            "networkConfiguration": {
                "awsvpcConfiguration": {
                    "subnets": [subnet],
                    "securityGroups": [task_group],
                    "assignPublicIp": "ENABLED",
                }
            },
            "loadBalancers": [{
                "targetGroupArn": group,
                "containerName": CONTAINER,
                "containerPort": PORT,
            }],
            "healthCheckGracePeriodSeconds": GRACE_PERIOD_SECONDS,
            "deploymentConfiguration": {
                "minimumHealthyPercent": 0,
                "maximumPercent": 200,
            },
        }),
    )
    .await;
}

/// The ARNs of the tasks the service still wants `desired_status`, sorted.
async fn service_tasks(router: &MultiServiceRouter, desired_status: &str) -> Vec<String> {
    let listed = ecs_ok(
        router,
        "ListTasks",
        json!({
            "cluster": CLUSTER,
            "serviceName": SERVICE,
            "desiredStatus": desired_status,
        }),
    )
    .await;
    let mut arns: Vec<String> = listed["taskArns"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|arn| arn.as_str().map(str::to_string))
        .collect();
    arns.sort();
    arns
}

/// One task as `DescribeTasks` reports it now.
async fn describe_task(router: &MultiServiceRouter, task_arn: &str) -> Value {
    let described = ecs_ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
    )
    .await;
    described["tasks"][0].clone()
}

/// The reading `DescribeTasks` reports for that task's one container.
fn container_health(task: &Value) -> String {
    task["containers"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .find(|container| container["name"].as_str() == Some(CONTAINER))
        .and_then(|container| container["healthStatus"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// The address the task's own elastic network interface holds, which is the target it is
/// registered as.
fn task_address(task: &Value) -> Option<String> {
    task["attachments"]
        .as_array()?
        .iter()
        .flat_map(|attachment| attachment["details"].as_array().into_iter().flatten())
        .find(|detail| detail["name"].as_str() == Some("privateIPv4Address"))
        .and_then(|detail| detail["value"].as_str().map(str::to_string))
}

/// Look at the service's tasks until exactly one of them is wanted RUNNING, is RUNNING, reports
/// `CONTAINER_HEALTHY` and is not `besides` — answering that task as it was then.
async fn running_healthy_task(
    router: &MultiServiceRouter,
    case: &str,
    besides: Option<&str>,
) -> Value {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let running = service_tasks(router, "RUNNING").await;
        let candidate = running
            .iter()
            .find(|arn| besides.is_none_or(|other| arn.as_str() != other));
        if let Some(arn) = candidate {
            let task = describe_task(router, arn).await;
            if task["lastStatus"].as_str() == Some("RUNNING")
                && container_health(&task) == CONTAINER_HEALTHY
                && task_address(&task).is_some()
            {
                return task;
            }
        }
        if Instant::now() >= deadline {
            let described = ecs_ok(
                router,
                "DescribeServices",
                json!({ "cluster": CLUSTER, "services": [SERVICE] }),
            )
            .await;
            panic!(
                "case {case:?}: expected one running task whose container reports \
                 {CONTAINER_HEALTHY} (other than {besides:?}), got {running:?}; the service \
                 reports {described}"
            );
        }
        ::tokio::time::sleep(POLL).await;
    }
}

/// Look at the target group until `address` is the ONLY registration it reports `healthy`,
/// answering every registration as it was then.
async fn only_healthy_target(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    address: &str,
) -> Vec<(String, String)> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let reported = health(router, group).await;
        let healthy: Vec<&(String, String)> = reported
            .iter()
            .filter(|(_, state)| state == HEALTHY)
            .collect();
        if let [(only, _)] = healthy.as_slice() {
            if only == address {
                return reported;
            }
        }
        if Instant::now() >= deadline {
            panic!(
                "case {case:?}: expected {address} to be the only registration reported \
                 {HEALTHY}, got {reported:?}"
            );
        }
        ::tokio::time::sleep(POLL).await;
    }
}

/// RULE: the container whose probe stops passing is reported UNHEALTHY, the scheduler stops and
/// replaces its task, and the target group's healthy target becomes the replacement's address
/// while the load balancer goes on answering the service's own body.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_container_that_stops_passing_its_health_check_is_replaced_behind_its_load_balancer() {
    let case = "an ALB-fronted awsvpc Fargate service whose container stops passing its probe";
    let router = emulator();
    let network = seed_network(&router).await;
    ecs_ok(&router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    let revision = register_revision(&router).await;
    let (group, dns_name) = front_door(
        &router,
        &network,
        case,
        GROUP_NAME,
        LOAD_BALANCER_NAME,
        PORT,
    )
    .await;
    // The fewest checks each verdict may be asked for, so the two healthy verdicts this chain
    // waits on — the first task's and its replacement's — arrive in the least the configuration
    // allows.
    elbv2(
        &router,
        "ModifyTargetGroup",
        &[
            ("TargetGroupArn", group.as_str()),
            ("HealthyThresholdCount", THRESHOLD),
            ("UnhealthyThresholdCount", THRESHOLD),
        ],
    )
    .await;
    create_service(
        &router,
        &network.subnets[0],
        &network.task_group,
        &revision,
        &group,
    )
    .await;

    // BEFORE: the service's one task is running, its container's probe has passed, its address is
    // the group's healthy target, and the load balancer answers the container's own page.
    let first = running_healthy_task(&router, case, None).await;
    let first_arn = first["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the task must carry its ARN, got {first}"))
        .to_string();
    let first_address = task_address(&first)
        .unwrap_or_else(|| panic!("case {case:?}: the task must carry its address, got {first}"));
    only_healthy_target(&router, case, &group, &first_address).await;
    let served = get(&router, &dns_name, "/").await;
    assert_eq!(
        (served.status, served.body.contains(MARKER)),
        (OK, true),
        "case {case:?}: expected the container's own page through the load balancer, got {} with \
         body {:?}",
        served.status,
        served.body
    );

    // THE BREAK, made through the data plane a client reaches: the script under the server's CGI
    // directory removes the file the container's `healthCheck` command tests for, and says so.
    let broke = get(&router, &dns_name, "/cgi-bin/break").await;
    assert_eq!(
        (broke.status, broke.body.contains(BREAK_CONFIRMATION)),
        (OK, true),
        "case {case:?}: expected the container's own script to run and confirm the removal, got \
         {} with body {:?}",
        broke.status,
        broke.body
    );

    // AFTER: the probe is run again, can only fail, and the scheduler stops the task it condemned
    // — with its own stop code and the sentence Amazon ECS words that stop in — while the task
    // keeps reporting the reading that earned it.
    let deadline = Instant::now() + DEADLINE;
    let stopped = loop {
        let task = describe_task(&router, &first_arn).await;
        if task["stoppedReason"].as_str() == Some(HEALTH_CHECK_FAILED_REASON) {
            break task;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the task whose container stopped passing its probe to be \
             stopped by the scheduler, got {task}"
        );
        ::tokio::time::sleep(POLL).await;
    };
    assert_eq!(
        stopped["stopCode"].as_str(),
        Some(SCHEDULER_STOP_CODE),
        "case {case:?}: expected the stop to be the service scheduler's own, got {stopped}"
    );
    assert_eq!(
        container_health(&stopped),
        CONTAINER_UNHEALTHY,
        "case {case:?}: expected the container that stopped passing its probe to report \
         {CONTAINER_UNHEALTHY}, got {stopped}"
    );
    // "If any essential containers in the task are reporting as UNHEALTHY ... the task status also
    // reports as UNHEALTHY": the one container of this task is essential.
    assert_eq!(
        stopped["healthStatus"].as_str(),
        Some(CONTAINER_UNHEALTHY),
        "case {case:?}: expected the task to report its essential container's reading, got \
         {stopped}"
    );

    // The service places a REPLACEMENT — a task of its own ARN, whose own probe passes.
    let replacement = running_healthy_task(&router, case, Some(&first_arn)).await;
    let replacement_arn = replacement["taskArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the task must carry its ARN, got {replacement}"))
        .to_string();
    assert_ne!(
        replacement_arn, first_arn,
        "case {case:?}: expected the replacement to be a task of its own, got {replacement}"
    );
    let replacement_address = task_address(&replacement).unwrap_or_else(|| {
        panic!("case {case:?}: the replacement must carry its address, got {replacement}")
    });

    // And the target group follows it: the replacement's address is the one registration reported
    // healthy, so the stopped task's address is no longer one the load balancer sends traffic to.
    let reported = only_healthy_target(&router, case, &group, &replacement_address).await;
    assert!(
        reported
            .iter()
            .all(|(id, state)| id != &first_address || state != HEALTHY),
        "case {case:?}: expected the stopped task's address {first_address} to stop being a \
         healthy target, got {reported:?}"
    );

    // The client is answered by the service's container after the replacement exactly as before
    // it — in the plane, and over a real connection to the address the load balancer published.
    let served = get(&router, &dns_name, "/").await;
    assert_eq!(
        (served.status, served.body.contains(MARKER)),
        (OK, true),
        "case {case:?}: expected the replacement's own page through the load balancer, got {} \
         with body {:?}",
        served.status,
        served.body
    );
    let off_the_socket = dialled(case, &dns_name, "/").await;
    assert_eq!(
        (off_the_socket.status, off_the_socket.body.contains(MARKER)),
        (OK, true),
        "case {case:?}: expected the replacement's own page on the published address, got {} with \
         body {:?}",
        off_the_socket.status,
        off_the_socket.body
    );
}
