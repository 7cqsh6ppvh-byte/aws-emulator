// SPDX-License-Identifier: CC0-1.0

//! A container's server EXECUTES the scripts of its CGI directory, and what one of those runs
//! writes to the container's filesystem is the container's from then on.
//!
//! The rule under test, over the whole class rather than one request:
//!
//! > A container of a load-balanced task has to ANSWER on the port its binding names
//! > (`LoadBalancer$containerPort`), and what answers is the server its own program started. Such
//! > a server does not only READ documents off the directory it serves: the `cgi-bin` directory
//! > under that root is EXECUTED — BusyBox's `httpd` documents serving it by running the file a
//! > request names there and answering with that file's output, and the Apache HTTP Server's
//! > shipped configuration maps the same URL prefix onto its own script directory. So a request
//! > naming a script there is answered with the STATUS and the BODY that run produced (the header
//! > block the script wrote, where it wrote one, else the server's own success in front of what
//! > it wrote), the run is given the Common Gateway Interface's variables for the request, and
//! > what it writes to the container's filesystem STAYS written — so a script that removes the
//! > file the container's `healthCheck` command tests for is a script after which that check can
//! > only fail, and `DescribeTasks` then reports `containers[].healthStatus` UNHEALTHY
//! > (`HealthCheck$retries`: "the number of times to retry a failed health check before the
//! > container is considered unhealthy"). A request naming no script of that directory is
//! > answered out of the documents, like every other path.
//!
//! The rows differ along what the rule generalises over: what the script WRITES (a document
//! alone, a document under a header block naming its media type, a header block asking for a
//! status of its own, a document built out of the request's own variables), the request that
//! names it (the script alone, the script with extra path and a query after it), and the paths
//! under that same directory and beside it that name NO script — so no row passes by everything
//! under the directory being answered the same way.
//!
//! Everything is driven through the real operations: the scripts are written by the container's
//! own `command`, the requests are made to the task's own address through the very records a load
//! balancer resolves a target through (`service_common::served_http_addresses`), and the health
//! reading is read back through `DescribeTasks`. Every wait is a poll for the CONDITION.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, container_of, create_cluster, list, ok, poll_until,
    seed_awsvpc_subnets, string,
};

/// The cluster the task of these suites runs in.
const CLUSTER: &str = "cgiserving";

/// The small image whose multi-call binary ships the server the container runs.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The one container the revision declares, and the port its server listens on.
const CONTAINER: &str = "app";
const CONTAINER_PORT: i32 = 80;

/// The directory the container's server serves, and the file the container's `healthCheck`
/// command tests for.
const DOCUMENT_ROOT: &str = "/www";
const SENTINEL: &str = "/tmp/healthy";

/// What the container's own program writes into the documents it serves, so an answer can be told
/// from anything this emulator might ship.
const MARKER: &str = "cgisuite";

/// The health reading a container whose probe passes reports, and the one it reports once that
/// probe has failed as many times as its check allows.
const HEALTHY: &str = "HEALTHY";
const UNHEALTHY: &str = "UNHEALTHY";

/// The `healthCheck` the container declares: the smallest interval and timeout the member allows
/// ("You may specify between 5 and 300 seconds", "between 2 and 60 seconds"), believed on its
/// first failing execution ("the number of times to retry a failed health check"), so the reading
/// follows the file the scripts below write and remove rather than a span this suite waits out.
fn health_check() -> Value {
    json!({
        "command": ["CMD-SHELL", format!("test -f {SENTINEL}")],
        "interval": 5,
        "timeout": 2,
        "retries": 1,
    })
}

/// One script the container's program writes into its server's CGI directory: the name it is
/// reached under and the lines of it.
struct Script {
    name: &'static str,
    lines: &'static [&'static str],
}

/// The scripts the container writes, each a shell script the server runs.
const SCRIPTS: &[Script] = &[
    Script {
        name: "hello",
        lines: &["#!/bin/sh", "echo cgisuite-HELLO-OK"],
    },
    Script {
        name: "typed",
        lines: &[
            "#!/bin/sh",
            "printf 'Content-Type: text/plain\\n\\n'",
            "echo cgisuite-TYPED-OK",
        ],
    },
    Script {
        name: "missing",
        lines: &[
            "#!/bin/sh",
            "printf 'Status: 404 Not Found\\nContent-Type: text/plain\\n\\n'",
            "echo cgisuite-MISSING",
        ],
    },
    Script {
        name: "request",
        lines: &[
            "#!/bin/sh",
            "echo \"$REQUEST_METHOD $SCRIPT_NAME $PATH_INFO $QUERY_STRING\"",
        ],
    },
    Script {
        name: "break",
        lines: &[
            "#!/bin/sh",
            "rm -f /tmp/healthy",
            "echo cgisuite-BREAK-OK",
        ],
    },
];

/// The word that ends each script's text in the program below: the container writes a script as
/// the document of a here-document, with the word QUOTED so nothing inside the script is expanded
/// by the shell writing it out.
const SCRIPT_DELIMITER: &str = "CGISCRIPT";

/// The PROGRAM the container runs: it makes the directory its server serves and the CGI directory
/// inside it, writes the page it serves there, writes each script of [`SCRIPTS`], writes the file
/// its own health check tests for, and then holds the container by running its server in the
/// foreground.
fn container_program() -> String {
    let mut program = format!(
        "mkdir -p {DOCUMENT_ROOT}/cgi-bin\n\
         echo {MARKER}-PAGE-OK > {DOCUMENT_ROOT}/index.html\n"
    );
    for script in SCRIPTS {
        program.push_str(&format!(
            "cat > {DOCUMENT_ROOT}/cgi-bin/{} <<'{SCRIPT_DELIMITER}'\n",
            script.name
        ));
        for line in script.lines {
            program.push_str(line);
            program.push('\n');
        }
        program.push_str(&format!("{SCRIPT_DELIMITER}\n"));
    }
    program.push_str(&format!(
        "touch {SENTINEL}\n\
         exec httpd -f -v -p {CONTAINER_PORT} -h {DOCUMENT_ROOT}\n"
    ));
    program
}

/// A router carrying this service over one engine, with the subnet every `awsvpc` placement of
/// these suites names in the account's records — and that engine, which is where the servers a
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

/// Register the revision and place one standalone Fargate task of it, answering the task's ARN.
async fn place(router: &MultiServiceRouter, case: &str) -> String {
    let definition = json!({
        "family": "cgiserved",
        "networkMode": "awsvpc",
        "requiresCompatibilities": ["FARGATE"],
        "cpu": "256",
        "memory": "512",
        "containerDefinitions": [{
            "name": CONTAINER,
            "image": IMAGE,
            "memory": 128,
            "essential": true,
            "command": ["sh", "-c", container_program()],
            "portMappings": [{ "containerPort": CONTAINER_PORT }],
            "healthCheck": health_check(),
        }],
    });
    ok(router, "RegisterTaskDefinition", definition, case).await;
    let placed = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": "cgiserved",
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
        .unwrap_or_else(|| panic!("case {case:?}: expected the task to carry its address, got {task}"))
}

/// The health reading `DescribeTasks` reports for the container of `task`.
fn container_health(task: &Value, case: &str) -> String {
    container_of(task, CONTAINER, case)["healthStatus"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// One request this suite makes to the container's server, and what the rule says it is answered
/// with.
struct Row {
    case: &'static str,
    /// The path the request names, as a client writes it.
    path: &'static str,
    status: u16,
    /// The media type the answer carries, where the rule says it carries one.
    content_type: Option<&'static str>,
    /// What the body has to BE — the whole of what the run wrote, or the document the static
    /// reading answers with.
    body: &'static str,
}

/// The requests, in the order they are made. The one that REMOVES the file the health check tests
/// for comes last, so every row above it is answered by a container whose probe is still passing.
const ROWS: &[Row] = &[
    Row {
        case: "a path that is no script at all: the document the program wrote",
        path: "/",
        status: 200,
        content_type: Some("text/html"),
        body: "cgisuite-PAGE-OK\n",
    },
    Row {
        case: "a script writing a document alone",
        path: "/cgi-bin/hello",
        status: 200,
        content_type: None,
        body: "cgisuite-HELLO-OK\n",
    },
    Row {
        case: "a script writing a header block naming its media type",
        path: "/cgi-bin/typed",
        status: 200,
        content_type: Some("text/plain"),
        body: "cgisuite-TYPED-OK\n",
    },
    Row {
        case: "a script asking for a status of its own",
        path: "/cgi-bin/missing",
        status: 404,
        content_type: Some("text/plain"),
        body: "cgisuite-MISSING\n",
    },
    Row {
        case: "a script writing the request out of the interface's own variables",
        path: "/cgi-bin/request",
        status: 200,
        content_type: None,
        body: "GET /cgi-bin/request  \n",
    },
    Row {
        case: "the same script with extra path and a query after it",
        path: "/cgi-bin/request/now?who=client",
        status: 200,
        content_type: None,
        body: "GET /cgi-bin/request /now who=client\n",
    },
    Row {
        case: "a name the CGI directory holds no script at",
        path: "/cgi-bin/absent",
        status: 404,
        content_type: None,
        body: "",
    },
    Row {
        case: "the script that removes the file the container's health check tests for",
        path: "/cgi-bin/break",
        status: 200,
        content_type: None,
        body: "cgisuite-BREAK-OK\n",
    },
];

/// RULE: a request naming a script under the container server's CGI directory is answered by
/// RUNNING that script — with the status and body the run produced — and what the run writes to
/// the container's filesystem stays written, so the container's own health check then reads it.
#[tokio::test]
async fn a_request_under_the_cgi_directory_runs_the_containers_own_script() {
    let (router, engine) = emulator();
    let case = "the container whose program writes the scripts its server runs";
    create_cluster(&router, CLUSTER, case).await;
    let task_arn = place(&router, case).await;

    // The task's own program has to have STARTED its server before anything is asked of it, and
    // its first probe has to have passed — which is the reading the last row then changes.
    let task = poll_until(
        case,
        "the container's probe to report it healthy",
        || describe(&router, &task_arn, case),
        |task| {
            task["lastStatus"] == json!("STOPPED") || container_health(task, case) == HEALTHY
        },
    )
    .await;
    assert_eq!(
        container_health(&task, case),
        HEALTHY,
        "case {case:?}: expected the container's probe to pass first, got {task}"
    );
    let address = task_address(&task, case);

    // The records a load balancer resolves a target through, which is where the container's
    // program published the server it started.
    let addresses = ::service_common::served_http_addresses::ServedAddresses::of(&*engine)
        .expect("the shared engine vends the records a server is published in");

    for row in ROWS {
        let answered = addresses
            .serve(&address, CONTAINER_PORT, "GET", row.path)
            .unwrap_or_else(|| {
                panic!(
                    "case {:?}: expected the container's server to answer {}, got nothing \
                     listening",
                    row.case, row.path
                )
            });
        assert_eq!(
            answered.status, row.status,
            "case {:?}: expected HTTP {}, got {} with body {:?}",
            row.case,
            row.status,
            answered.status,
            String::from_utf8_lossy(&answered.body)
        );
        let body = String::from_utf8_lossy(&answered.body).to_string();
        assert_eq!(
            body, row.body,
            "case {:?}: expected the body {:?}, got {body:?}",
            row.case, row.body
        );
        if let Some(content_type) = row.content_type {
            assert!(
                answered
                    .content_type
                    .as_deref()
                    .is_some_and(|answered| answered.starts_with(content_type)),
                "case {:?}: expected the media type {content_type:?}, got {:?}",
                row.case,
                answered.content_type
            );
        }
    }

    // The last row's script removed the file the container's `healthCheck` command tests for, so
    // the next execution of that command can only fail — and once it has failed as many times as
    // the check allows, that is what `DescribeTasks` reports for the container.
    let broken = poll_until(
        case,
        "the container's probe to report it unhealthy once its file is gone",
        || describe(&router, &task_arn, case),
        |task| container_health(task, case) == UNHEALTHY,
    )
    .await;
    assert_eq!(
        container_health(&broken, case),
        UNHEALTHY,
        "case {case:?}: expected the probe to fail once the script removed its file, got {broken}"
    );
    // "If any essential containers in the task are reporting as UNHEALTHY ... the task status
    // also reports as UNHEALTHY": the one container of this task is essential.
    assert_eq!(
        broken["healthStatus"].as_str(),
        Some(UNHEALTHY),
        "case {case:?}: expected the task to report its essential container's reading, got {broken}"
    );

    // And the server is still serving what it reads rather than only what it runs: the document
    // the program wrote is answered after the script ran, exactly as before it.
    let page = addresses
        .serve(&address, CONTAINER_PORT, "GET", "/")
        .expect("the container's server is still listening");
    assert_eq!(
        page.status, 200,
        "case {case:?}: expected the page to be served after the script ran, got {:?}",
        page.status
    );
}
