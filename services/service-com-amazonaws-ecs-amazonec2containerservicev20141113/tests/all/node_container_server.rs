// SPDX-License-Identifier: CC0-1.0

//! A container whose command runs a JavaScript PROGRAM runs it, and the server that program
//! registers is what the task's own address answers with.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > `ContainerDefinition$command` is "the command that's passed to the container", and a command
//! > naming a JavaScript runtime over a program — the source its `--eval` option carries, or the
//! > module it names — RUNS that program. A server the program registers LISTENS on the port it
//! > bound ("tasks that use the `awsvpc` network mode are associated with an elastic network
//! > interface", so the task's own address is where it is reached), and every request to that
//! > address on that port is answered with the status, the media type and the bytes that program's
//! > OWN handler produced — including a status it answers a path it has no route for with, which
//! > is the container's answer and not this emulator's. The program is the container's main
//! > process, so a program still listening holds its task `RUNNING`, and it is ONE process: what
//! > it holds in memory is there for the next request.
//!
//! The rows differ along what the rule generalises over: HOW the program reached the container
//! (the source carried in the command's own `--eval` option, and a module the container's own
//! program wrote into its filesystem and then `exec`'d the runtime over), the PORT the program
//! bound, the METHOD the handler branches on, the PATH it routes (one answered with a document
//! and a media type, one answered a status and a JSON body of its own, one it has no route for),
//! and a request whose answer depends on what the program has held since the last one.
//!
//! Everything is driven through the real operations: the task is placed with `RunTask`, the
//! requests are made to the task's own address through the very records a load balancer resolves
//! a target through (`service_common::served_http_addresses`), and the task's status is read back
//! through `DescribeTasks`. Every wait is a poll for the CONDITION.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, container_of, create_cluster, list, ok, poll_until,
    seed_awsvpc_subnets, string,
};

/// The cluster the tasks of this suite run in.
const CLUSTER: &str = "nodeserving";

/// The image whose command invokes the JavaScript runtime.
const IMAGE: &str = "public.ecr.aws/docker/library/node:22-alpine";

/// The one container each revision declares.
const CONTAINER: &str = "app";

/// The status a task whose program is still listening reports.
const RUNNING: &str = "RUNNING";

/// The PROGRAM every row runs: a server answering `/health` with a document and a media type, a
/// POST route of its own, a path whose answer counts the requests this process has served, and
/// its own status for every other route.
///
/// Written once and run both ways below, so the two shapes differ in HOW the program reached the
/// container and in nothing else. `__PORT__` is the port the shape binds.
const PROGRAM: &str = r#"
const http = require('http');
let served = 0;
http.createServer((request, response) => {
    served += 1;
    if (request.url === '/health') {
        response.writeHead(200, { 'Content-Type': 'text/plain' });
        response.end('ok');
    } else if (request.method === 'POST' && request.url === '/jobs') {
        response.writeHead(202, { 'Content-Type': 'application/json' });
        response.end(JSON.stringify({ queued: true }));
    } else if (request.url === '/served') {
        response.writeHead(200, { 'Content-Type': 'text/plain' });
        response.end('served=' + served);
    } else {
        response.writeHead(500, { 'Content-Type': 'text/plain' });
        response.end('no route');
    }
}).listen(__PORT__, () => console.log('listening on __PORT__'));
"#;

/// The word that ends the module's text in the second shape's command: the container writes the
/// module as the document of a here-document, with the word QUOTED so nothing inside it is
/// expanded by the shell writing it out.
const MODULE_DELIMITER: &str = "SERVERMODULE";

/// Where that shape's program writes its module, and the directory its container runs in.
const MODULE_PATH: &str = "/app/server.js";
const WORKING_DIRECTORY: &str = "/app";

/// One shape the program reaches the container in: the family it is registered under, the port it
/// binds, and the command the revision declares.
struct Shape {
    case: &'static str,
    family: &'static str,
    port: i32,
    /// Whether the command hands the runtime its source outright, or has the container write the
    /// module first and `exec` the runtime over it.
    evaluated: bool,
}

/// The two shapes, which differ in how the program reached the container and in the port it
/// bound.
const SHAPES: &[Shape] = &[
    Shape {
        case: "the source the command's own --eval option carries",
        family: "nodeeval",
        port: 8080,
        evaluated: true,
    },
    Shape {
        case: "a module the container's own program wrote, exec'd over",
        family: "nodemodule",
        port: 3000,
        evaluated: false,
    },
];

/// The command one shape's revision declares.
fn command_of(shape: &Shape) -> Vec<String> {
    let program = PROGRAM.replace("__PORT__", &shape.port.to_string());
    if shape.evaluated {
        return vec![
            "node".to_string(),
            "-e".to_string(),
            program,
        ];
    }
    vec![
        "/bin/sh".to_string(),
        "-c".to_string(),
        format!(
            "mkdir -p {WORKING_DIRECTORY}\n\
             cat > {MODULE_PATH} <<'{MODULE_DELIMITER}'\n\
             {program}\n\
             {MODULE_DELIMITER}\n\
             exec node {MODULE_PATH}\n"
        ),
    ]
}

/// One request this suite makes to the task's own address, and what the rule says the program
/// answers it with.
struct Row {
    case: &'static str,
    method: &'static str,
    path: &'static str,
    status: u16,
    content_type: &'static str,
    body: &'static str,
}

/// The requests, in the order they are made.
const ROWS: &[Row] = &[
    Row {
        case: "a path the handler answers with a document and a media type",
        method: "GET",
        path: "/health",
        status: 200,
        content_type: "text/plain",
        body: "ok",
    },
    Row {
        case: "a route the handler answers a status and a JSON document of its own",
        method: "POST",
        path: "/jobs",
        status: 202,
        content_type: "application/json",
        body: "{\"queued\":true}",
    },
    Row {
        case: "the same path with the method the handler does not branch to",
        method: "GET",
        path: "/jobs",
        status: 500,
        content_type: "text/plain",
        body: "no route",
    },
    Row {
        case: "a path the handler has no route for",
        method: "GET",
        path: "/elsewhere",
        status: 500,
        content_type: "text/plain",
        body: "no route",
    },
];

/// A router carrying this service over one engine, with the subnet every `awsvpc` placement of
/// this suite names in the account's records — and that engine, which is where the servers a
/// container starts are published for whatever sends its task traffic.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    seed_awsvpc_subnets(&engine);
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    (router, engine)
}

/// Register one shape's revision and place a standalone Fargate task of it, answering the task's
/// ARN.
async fn place(router: &MultiServiceRouter, shape: &Shape) -> String {
    let case = shape.case;
    let definition = json!({
        "family": shape.family,
        "networkMode": "awsvpc",
        "requiresCompatibilities": ["FARGATE"],
        "cpu": "256",
        "memory": "512",
        "containerDefinitions": [{
            "name": CONTAINER,
            "image": IMAGE,
            "memory": 128,
            "essential": true,
            "workingDirectory": WORKING_DIRECTORY,
            "command": command_of(shape),
            "portMappings": [{ "containerPort": shape.port }],
        }],
    });
    ok(router, "RegisterTaskDefinition", definition, case).await;
    let placed = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": shape.family,
            "count": 1,
            "launchType": "FARGATE",
            "networkConfiguration": awsvpc_network_configuration(),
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

/// The address the task's own elastic network interface holds, which is where its containers'
/// servers are reached.
fn task_address(task: &Value, case: &str) -> String {
    list(task, "attachments", case)
        .iter()
        .flat_map(|attachment| list(attachment, "details", case))
        .find(|detail| detail["name"].as_str() == Some("privateIPv4Address"))
        .and_then(|detail| detail["value"].as_str().map(str::to_string))
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the task to carry its address, got {task}")
        })
}

/// The number a `served=` body carries, which is how many requests that one process has answered.
fn served_count(body: &str, case: &str) -> u64 {
    body.strip_prefix("served=")
        .and_then(|count| count.trim().parse().ok())
        .unwrap_or_else(|| panic!("case {case:?}: expected a served count, got {body:?}"))
}

/// RULE: a container whose command runs a JavaScript program RUNS it — the server that program
/// registers answers each request to the task's own address on the port it bound with what its
/// own handler produced, the program holds the task `RUNNING`, and it is ONE process, so what it
/// holds in memory is there for the next request.
#[tokio::test]
async fn a_containers_javascript_program_serves_the_tasks_address() {
    let (router, engine) = emulator();
    create_cluster(&router, CLUSTER, "the cluster these tasks run in").await;
    // The records a load balancer resolves a target through, which is where a container's program
    // publishes the server it registered.
    let addresses = ::service_common::served_http_addresses::ServedAddresses::of(&*engine)
        .expect("the shared engine vends the records a server is published in");

    for shape in SHAPES {
        let case = shape.case;
        let task_arn = place(&router, shape).await;
        // The program has to have STARTED its server before anything is asked of it, and the task
        // has to be running — both clock-owed, so both are polled for.
        let task = poll_until(
            case,
            "the task to report itself running",
            || describe(&router, &task_arn, case),
            |task| {
                task["lastStatus"] == json!(RUNNING) || task["lastStatus"] == json!("STOPPED")
            },
        )
        .await;
        assert_eq!(
            task["lastStatus"].as_str(),
            Some(RUNNING),
            "case {case:?}: expected the task to be running its program, got {task}"
        );
        let address = task_address(&task, case);
        let listening = poll_until(
            case,
            "the container's own program to be listening on the port it bound",
            || {
                let answered = addresses.serve(&address, shape.port, "GET", "/health");
                async move {
                    answered.map_or(json!(null), |answer| {
                        json!({
                            "status": answer.status,
                            "body": String::from_utf8_lossy(&answer.body),
                        })
                    })
                }
            },
            |read| read["status"] == json!(200),
        )
        .await;
        assert_eq!(
            listening["body"].as_str(),
            Some("ok"),
            "case {case:?}: expected the program's own body, got {listening}"
        );

        for row in ROWS {
            let answered = addresses
                .serve(&address, shape.port, row.method, row.path)
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?} / {:?}: expected the program to answer {} {}, got nothing \
                         listening",
                        row.case, row.method, row.path
                    )
                });
            let body = String::from_utf8_lossy(&answered.body).to_string();
            assert_eq!(
                answered.status, row.status,
                "case {case:?} / {:?}: expected HTTP {}, got {} with body {body:?}",
                row.case, row.status, answered.status
            );
            assert_eq!(
                body, row.body,
                "case {case:?} / {:?}: expected the body {:?}, got {body:?}",
                row.case, row.body
            );
            assert_eq!(
                answered.content_type.as_deref(),
                Some(row.content_type),
                "case {case:?} / {:?}: expected the media type {:?}, got {:?}",
                row.case,
                row.content_type,
                answered.content_type
            );
        }

        // ONE process answered all of them: the count it has held since it started is higher the
        // second time it is asked, and nothing else could know how many requests went before.
        let counted = |at: &str| -> u64 {
            let answered = addresses
                .serve(&address, shape.port, "GET", "/served")
                .unwrap_or_else(|| {
                    panic!("case {case:?} / {at}: expected the program to answer /served")
                });
            served_count(&String::from_utf8_lossy(&answered.body), case)
        };
        let first = counted("the first count");
        let next = counted("the next count");
        assert!(
            next > first,
            "case {case:?}: expected the process to have served more by the second ask, got \
             {first} then {next}"
        );

        // The server is the container's main process, so nothing of it has exited.
        let container = container_of(&task, CONTAINER, case);
        assert!(
            container["exitCode"].is_null(),
            "case {case:?}: expected the container to report no exit while it serves, got \
             {container}"
        );

        // A port the program bound nothing on is a port nothing of this container answers at,
        // which is what tells a listening server from an address that merely exists.
        let elsewhere = shape.port + 1;
        assert!(
            addresses
                .serve(&address, elsewhere, "GET", "/health")
                .is_none(),
            "case {case:?}: expected nothing listening on port {elsewhere}, got an answer"
        );
    }
}
