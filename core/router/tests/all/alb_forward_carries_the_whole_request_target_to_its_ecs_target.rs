// SPDX-License-Identifier: CC0-1.0

//! An Application Load Balancer hands the workload behind its target the WHOLE request target the
//! client addressed — every path, with the query that came with it — and answers with what that
//! workload produced for it.
//!
//! RULE: a `forward` action sends the client's request to the chosen healthy target as the client
//! addressed it, so the server behind that target resolves the request target itself — the
//! document the path names, the script that path names under the directory the server executes,
//! and the query that script is given — and the client is answered with the status, media type and
//! bytes that server produced, for every path and query alike and not for the root alone.
//!
//! The grounds. `TargetGroup$TargetType` says a registration of an `ip` group names an address
//! ("ip - Targets are specified by IP address") and `TargetDescription$Port` where the workload
//! behind it is reached ("the port on which the target is listening"); what answers there is the
//! server the workload RUNS, and a `forward` "distributes traffic across the targets" rather than
//! answering out of anything of the load balancer's own. The request target a client puts on the
//! request line is the path and the query together (RFC 9112 §3.2.1), and the server behind the
//! target is what reads the two apart: a static server resolves the path under the directory it
//! serves, and the directory it EXECUTES hands the script a request names the rest of the path and
//! the query as the Common Gateway Interface's `PATH_INFO` and `QUERY_STRING`. So a workload
//! serving an API route, a path other than `/` or a script endpoint is reachable exactly as the
//! client addressed it.
//!
//! Three crates have to agree for that to hold, which is why this suite lives here: Amazon ECS
//! runs the container, its program and the scripts it wrote, Amazon EC2 owns the address the task
//! holds and the rule that lets the load balancer's traffic arrive, and Elastic Load Balancing v2
//! holds the registration and forwards the request. The fixtures for this topology belong to
//! [`crate::ecs_alb_serves_its_awsvpc_tasks_container`] and are driven from there rather than
//! copied — including the small server's own invocation, which is the row of that suite this one
//! asks more than one path of.
//!
//! The rows differ along what the rule generalises over: the root, a document under a nested path,
//! that same document asked for with a query, a nested path the directory holds nothing at,
//! a script under the executed directory, that script with a query, that script with extra path
//! AND a query, and a script that asks for a status of its own.
//!
//! The one clock-owed move this suite waits on — the task's start, its registration and the health
//! its checks determine — is POLLED for until it holds by the fixture that owns it, never slept
//! for.

use serde_json::json;

use crate::ecs_alb_serves_its_awsvpc_tasks_container::{
    create_service, ecs_ok, emulator, front_door, get, healthy_target, register_revision,
    seed_network, CLUSTER,
};

/// The names this suite's own resources take.
const FAMILY: &str = "wholetargetfamily";
const SERVICE: &str = "wholetargetsvc";
const GROUP_NAME: &str = "wholetarget-tg";
const LOAD_BALANCER_NAME: &str = "wholetarget-lb";

/// The port the container's server listens on, which is the `containerPort` the revision declares,
/// the port the binding names and the target group's own.
const PORT: i64 = 80;

/// The directory the container's program makes and its server serves.
const DOCUMENT_ROOT: &str = "/www";

/// What the container's own program writes into each document and script it leaves behind, so a
/// body anything else produced fails its row.
const ROOT_BODY: &str = "ALB-TARGET-ROOT";
const NESTED_BODY: &str = "ALB-TARGET-NESTED";
const REFUSED_BODY: &str = "ALB-TARGET-REFUSED";

/// The word that ends each script's text in the program below: the container writes a script as
/// the document of a here-document, with the word QUOTED so nothing inside the script is expanded
/// by the shell writing it out.
const SCRIPT_DELIMITER: &str = "WHOLETARGETSCRIPT";

/// The PROGRAM the container runs: it makes the directory its server serves, the nested directory
/// and the directory that server executes, writes the documents and the scripts of the rows below,
/// and then holds the container by running its server in the foreground.
fn container_program() -> String {
    format!(
        "mkdir -p {DOCUMENT_ROOT}/cgi-bin {DOCUMENT_ROOT}/api\n\
         echo {ROOT_BODY} > {DOCUMENT_ROOT}/index.html\n\
         echo {NESTED_BODY} > {DOCUMENT_ROOT}/api/report.txt\n\
         cat > {DOCUMENT_ROOT}/cgi-bin/report <<'{SCRIPT_DELIMITER}'\n\
         #!/bin/sh\n\
         echo \"$REQUEST_METHOD $SCRIPT_NAME $PATH_INFO $QUERY_STRING\"\n\
         {SCRIPT_DELIMITER}\n\
         cat > {DOCUMENT_ROOT}/cgi-bin/refuse <<'{SCRIPT_DELIMITER}'\n\
         #!/bin/sh\n\
         printf 'Status: 503 Service Unavailable\\nContent-Type: text/plain\\n\\n'\n\
         echo {REFUSED_BODY}\n\
         {SCRIPT_DELIMITER}\n\
         httpd -f -p {PORT} -h {DOCUMENT_ROOT}\n"
    )
}

/// One request this suite makes to the address the load balancer published, and what the rule says
/// the client is answered with.
struct Row {
    case: &'static str,
    /// The request target the client writes, which is what has to reach the container's server.
    target: &'static str,
    status: u16,
    /// The whole body the answer carries — the document the program wrote, the output the run it
    /// names produced, or nothing at all for a status no document came with.
    body: &'static str,
}

/// The requests this suite makes of the one container the service runs.
const ROWS: &[Row] = &[
    Row {
        case: "the root, which is the document the program wrote there",
        target: "/",
        status: 200,
        body: "ALB-TARGET-ROOT\n",
    },
    Row {
        case: "a document under a nested path",
        target: "/api/report.txt",
        status: 200,
        body: "ALB-TARGET-NESTED\n",
    },
    Row {
        case: "that same document asked for with a query after it",
        target: "/api/report.txt?version=2",
        status: 200,
        body: "ALB-TARGET-NESTED\n",
    },
    Row {
        case: "a nested path the served directory holds nothing at",
        target: "/api/absent.txt",
        status: 404,
        body: "",
    },
    Row {
        case: "a script under the directory the server executes",
        target: "/cgi-bin/report",
        status: 200,
        body: "GET /cgi-bin/report  \n",
    },
    Row {
        case: "that script with a query, which is what the run is given",
        target: "/cgi-bin/report?who=client&n=2",
        status: 200,
        body: "GET /cgi-bin/report  who=client&n=2\n",
    },
    Row {
        case: "that script with extra path and a query after it",
        target: "/cgi-bin/report/deeper/still?who=client&n=2",
        status: 200,
        body: "GET /cgi-bin/report /deeper/still who=client&n=2\n",
    },
    Row {
        case: "a script asking for a status of its own",
        target: "/cgi-bin/refuse",
        status: 503,
        body: "ALB-TARGET-REFUSED\n",
    },
];

/// RULE: every request target a client addresses the load balancer with reaches the container's
/// own server as the client wrote it — path and query — and the client is answered with what that
/// server produced for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_forward_hands_its_ecs_target_every_path_and_query_the_client_addressed() {
    let case = "an ALB-fronted awsvpc Fargate service whose container serves more than its root";
    let router = emulator();
    let network = seed_network(&router).await;
    ecs_ok(&router, "CreateCluster", json!({ "clusterName": CLUSTER })).await;
    let program = container_program();
    // The small server's own invocation of the directory it serves, as the row of the owning suite
    // that runs it writes one.
    let command: Vec<&str> = vec!["/bin/sh", "-c", program.as_str()];
    let revision = register_revision(&router, FAMILY, PORT, &command).await;
    let (group, dns_name) = front_door(
        &router,
        &network,
        case,
        GROUP_NAME,
        LOAD_BALANCER_NAME,
        PORT,
    )
    .await;
    create_service(&router, &network, SERVICE, &revision, &group, PORT).await;

    // A load balancer forwards only to a target its own checks found healthy, so the registration
    // and its verdict come before anything is asked of the plane.
    let registered = healthy_target(&router, case, &group, SERVICE).await;
    assert!(
        registered.starts_with("10.90."),
        "case {case:?}: the registration must name the task's own address in the VPC, got \
         {registered:?}"
    );

    for row in ROWS {
        let answered = get(&router, &dns_name, row.target).await;
        assert_eq!(
            answered.status, row.status,
            "case {:?}: expected HTTP {} for {}, got {} with body {:?}",
            row.case, row.status, row.target, answered.status, answered.body
        );
        assert_eq!(
            answered.body, row.body,
            "case {:?}: expected the body {:?} for {}, got {:?}",
            row.case, row.body, row.target, answered.body
        );
    }
}
