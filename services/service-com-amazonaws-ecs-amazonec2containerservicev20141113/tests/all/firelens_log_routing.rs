// SPDX-License-Identifier: CC0-1.0

//! FireLens log ROUTING: where the output of a container whose log driver is `awsfirelens`
//! ends up, and what the task's log router delivers for each line it wrote — over HTTP, end to
//! end.
//!
//! RULE under test, over the whole class rather than one launch:
//!
//! > `LogConfiguration$logDriver` `awsfirelens` hands a container's standard output and
//! > standard error to the task's LOG ROUTER — the container carrying a
//! > `firelensConfiguration`, "used to specify and configure a log router for container logs"
//! > — and that container's own `logConfiguration$options` ("the configuration options to send
//! > to the log driver") are the output plugin the router is configured with, so its lines are
//! > delivered to the destination those options name. What the router delivers for each line
//! > is a RECORD: the line itself, the stream it was written on, the container that wrote it,
//! > and — unless the router's own `firelensConfiguration` options turn it off
//! > (`"options":{"enable-ecs-log-metadata":"true|false", …}`) — the ECS metadata of the
//! > cluster, task and revision it belongs to. A plugin configured with a `log_key` sends the
//! > value of that one field instead of the record.
//!
//! None of that changes what the container itself did: `Container$exitCode` is "the exit code
//! returned from the container" and a task whose essential container exits is stopped with the
//! sentence Amazon ECS words that stop with, whatever carries the container's lines.
//!
//! Sources: `smithy_query(query="shape",shape="LogConfiguration,FirelensConfiguration,Container")`
//! for those members and their documentation, and
//! `smithy_query(query="operation",operation="RunTask,DescribeTasks")` for the placement and
//! the projection read back.
//!
//! The rows differ along what the rule generalises over: HOW the destination stream is named (a
//! stream named outright, a prefix the records' own tag completes), WHICH plugin name states the
//! same destination, whether the router adds the ECS metadata, and whether the plugin sends the
//! whole record or one field of it.
//!
//! Amazon ECS and CloudWatch Logs are mounted on ONE shared engine the way the production
//! router mounts them: the group is created through CloudWatch Logs' own `CreateLogGroup` and
//! every record is read back through that service's own `GetLogEvents`, so nothing here reads
//! the producer's own buffer. Every wait polls for its CONDITION until a generous deadline
//! passes; no assertion is about how long anything took.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, create_cluster, emulator_with_cloudwatch_and_logs, list, logs,
    ok, poll_until, present_count, string, SIGNED_REGION,
};

/// The cluster every task below is placed in.
const CLUSTER: &str = "firelensrouting";

/// The routed container of every revision below: the one whose `logConfiguration` names the
/// `awsfirelens` driver.
const APP: &str = "app";

/// The task's log router: the container carrying a `firelensConfiguration`.
const ROUTER: &str = "log_router";

/// The image both containers start from: a release of the one public gallery this emulator
/// serves.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The log group every row's records are delivered to, created through CloudWatch Logs' own API
/// before any task is placed.
const LOG_GROUP: &str = "/emulator/ecs/firelens";

/// The lines the routed container writes, in order: two on standard output and one on standard
/// error, so a row reads back WHICH stream each record came from.
const OUT_LINES: [&str; 2] = ["FL-ONE", "FL-TWO"];
const ERROR_LINE: &str = "FL-ERR";

/// How many records one row's container therefore produces.
const RECORDS: usize = OUT_LINES.len() + 1;

/// The names of the two standard streams, as a record of a line written on one carries it.
const STDOUT: &str = "stdout";
const STDERR: &str = "stderr";

/// `Task$lastStatus` of a task whose containers are gone, and the sentence Amazon ECS words the
/// stop of a task whose essential container exited with. Spelled out here rather than imported,
/// so a wrong constant in the implementation cannot make this suite pass.
const STOPPED: &str = "STOPPED";
const ESSENTIAL_CONTAINER_EXITED_REASON: &str = "Essential container in task exited";

/// HOW one row's destination stream is named by the plugin's options.
#[derive(Debug, Clone, Copy)]
enum Stream {
    /// `log_stream_name`: the stream is that name.
    Named(&'static str),
    /// `log_stream_prefix`: the stream is that prefix with the records' own tag appended —
    /// `<container name>-firelens-<task id>`, the tagging Amazon ECS gives a routed container's
    /// logs.
    Prefixed(&'static str),
}

/// WHAT one row's plugin delivers per line.
#[derive(Debug, Clone, Copy)]
enum Delivers {
    /// The whole record, with the ECS metadata present or turned off.
    Record { metadata: bool },
    /// The value of the ONE field the plugin's `log_key` names, which for the line's own field
    /// is the line itself.
    OneField,
}

/// One row: the plugin options the routed container's `logConfiguration` carries beside the
/// plugin name, the log router's own options, and what the row then expects.
struct Row {
    case: &'static str,
    /// The output PLUGIN the options name, which is the destination's own name.
    plugin: &'static str,
    /// The options added to that plugin's configuration beside the group and the plugin name.
    options: &'static [(&'static str, &'static str)],
    /// The log router's own `firelensConfiguration` options.
    router_options: &'static [(&'static str, &'static str)],
    stream: Stream,
    delivers: Delivers,
}

const ROWS: &[Row] = &[
    Row {
        // The reported class: a fluent-bit router beside a container routed through it, with
        // the stream named outright.
        case: "a named stream carries the records with the metadata the router adds",
        plugin: "cloudwatch",
        options: &[("log_stream_name", "fl-named")],
        router_options: &[],
        stream: Stream::Named("fl-named"),
        delivers: Delivers::Record { metadata: true },
    },
    Row {
        // The same destination under the plugin's other name.
        case: "the cloudwatch_logs plugin names the same destination",
        plugin: "cloudwatch_logs",
        options: &[("log_stream_name", "fl-other-plugin-name")],
        router_options: &[],
        stream: Stream::Named("fl-other-plugin-name"),
        delivers: Delivers::Record { metadata: true },
    },
    Row {
        // A PREFIX instead of a name: the stream is the prefix with the records' tag on it.
        case: "a stream prefix is completed with the records' own tag",
        plugin: "cloudwatch",
        options: &[("log_stream_prefix", "fl-prefixed-")],
        router_options: &[],
        stream: Stream::Prefixed("fl-prefixed-"),
        delivers: Delivers::Record { metadata: true },
    },
    Row {
        // The router's own option turns the ECS metadata off.
        case: "enable-ecs-log-metadata false leaves the ECS metadata off the records",
        plugin: "cloudwatch",
        options: &[("log_stream_name", "fl-no-metadata")],
        router_options: &[("enable-ecs-log-metadata", "false")],
        stream: Stream::Named("fl-no-metadata"),
        delivers: Delivers::Record { metadata: false },
    },
    Row {
        // A `log_key` sends the value of that field alone, so what lands is the bare line.
        case: "a log_key sends that field of the record alone",
        plugin: "cloudwatch",
        options: &[("log_stream_name", "fl-log-key"), ("log_key", "log")],
        router_options: &[],
        stream: Stream::Named("fl-log-key"),
        delivers: Delivers::OneField,
    },
];

/// Create the log group every row's records are delivered to, through CloudWatch Logs' own API.
async fn create_log_group(router: &MultiServiceRouter) {
    let (status, body) = logs(
        router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: CreateLogGroup must answer 200, got {status} with {body}"
    );
}

/// The messages CloudWatch Logs holds in `stream`, oldest first. A stream nothing has been
/// delivered to yet reads as no messages, which is what the poll waits out.
async fn delivered(router: &MultiServiceRouter, stream: &str) -> Vec<String> {
    let (status, body) = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": stream,
            "startFromHead": true,
        }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// Register one row's FARGATE/`awsvpc` revision — the routed container and the log router
/// beside it — and place one task of it. Answers the task's ARN and the family it runs.
async fn place(router: &MultiServiceRouter, index: usize, row: &Row) -> (String, String) {
    let case = row.case;
    let family = format!("firelens-{index}");
    let mut options = json!({
        "Name": row.plugin,
        "region": SIGNED_REGION,
        "log_group_name": LOG_GROUP,
    });
    for (name, value) in row.options {
        options[*name] = json!(value);
    }
    // The routed container: its program writes two lines on standard output and one on
    // standard error, then ends successfully.
    let program = format!(
        "echo {}; echo {}; echo {ERROR_LINE} >&2; exit 0",
        OUT_LINES[0], OUT_LINES[1]
    );
    let app = json!({
        "name": APP,
        "image": IMAGE,
        "essential": true,
        "command": ["sh", "-c", program],
        "logConfiguration": { "logDriver": "awsfirelens", "options": options },
    });
    let mut log_router = json!({
        "name": ROUTER,
        "image": IMAGE,
        "essential": false,
        "firelensConfiguration": { "type": "fluentbit" },
    });
    if !row.router_options.is_empty() {
        let mut router_options = json!({});
        for (name, value) in row.router_options {
            router_options[*name] = json!(value);
        }
        log_router["firelensConfiguration"]["options"] = router_options;
    }
    let registered = ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": &family,
            "networkMode": "awsvpc",
            "requiresCompatibilities": ["FARGATE"],
            "cpu": "256",
            "memory": "512",
            "containerDefinitions": [app, log_router],
        }),
        case,
    )
    .await;
    let revision = present_count(&registered["taskDefinition"], "revision", case)
        .unwrap_or_else(|| panic!("case {case:?}: expected a revision number, got {registered}"));
    let placed = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": &family,
            "launchType": "FARGATE",
            "count": 1,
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
    assert!(
        list(&placed, "failures", case).is_empty(),
        "case {case:?}: expected the placement to report no failure, got {placed}"
    );
    (
        string(&tasks[0], "taskArn", case),
        format!("{family}:{revision}"),
    )
}

/// The stream one row's records are delivered to, spelled out here rather than imported so a
/// wrong naming in the implementation cannot make a row pass.
fn stream_of(row: &Row, task_arn: &str) -> String {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    match row.stream {
        Stream::Named(name) => name.to_string(),
        Stream::Prefixed(prefix) => format!("{prefix}{APP}-firelens-{task_id}"),
    }
}

/// The task, once its essential container has stopped and reported the status its program ended
/// with.
async fn stopped_task(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let body = poll_until(
        case,
        "the task to stop on its essential container's exit",
        || async {
            ok(
                router,
                "DescribeTasks",
                json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
                case,
            )
            .await
        },
        |body| {
            body["tasks"][0]["lastStatus"] == json!(STOPPED)
                && body["tasks"][0]["containers"]
                    .as_array()
                    .is_some_and(|containers| {
                        containers.iter().any(|reported| {
                            reported["name"].as_str() == Some(APP)
                                && !reported["exitCode"].is_null()
                        })
                    })
        },
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task {task_arn} back, got {body}"))
}

/// The container `name` of a described task.
fn container_of(task: &Value, name: &str, case: &str) -> Value {
    list(task, "containers", case)
        .into_iter()
        .find(|reported| reported["name"].as_str() == Some(name))
        .unwrap_or_else(|| panic!("case {case:?}: expected the container {name}, got {task}"))
}

/// What a row's records are read against: the container that wrote the lines and the task it
/// belongs to, as the API reports them.
struct Produced<'a> {
    /// The routed container, as `DescribeTasks` reports it.
    app: &'a Value,
    /// The ARN of the task it belongs to.
    task_arn: &'a str,
    /// The revision that task runs, as the `family:revision` reference naming one.
    task_definition: &'a str,
}

/// Everything one record has to say about the line it carries, for a row delivering records.
fn assert_record(
    message: &str,
    expected_line: &str,
    expected_source: &str,
    produced: &Produced<'_>,
    metadata: bool,
    case: &str,
) {
    let record: Value = serde_json::from_str(message)
        .unwrap_or_else(|_| panic!("case {case:?}: expected a JSON record, got {message:?}"));
    assert_eq!(
        record["log"].as_str(),
        Some(expected_line),
        "case {case:?}: expected the line under `log`, got {message:?}"
    );
    assert_eq!(
        record["source"].as_str(),
        Some(expected_source),
        "case {case:?}: expected the stream {expected_source:?} under `source`, got {message:?}"
    );
    assert_eq!(
        record["container_name"].as_str(),
        Some(APP),
        "case {case:?}: expected the routed container's name in the record, got {message:?}"
    );
    // The container's id is the one the API reports for it, "the ID of the Docker container".
    assert_eq!(
        record["container_id"].as_str(),
        produced.app["runtimeId"].as_str(),
        "case {case:?}: expected the container's own runtimeId in the record, got {message:?} \
         beside {}",
        produced.app
    );
    let ecs = [
        ("ecs_cluster", Some(CLUSTER)),
        ("ecs_task_arn", Some(produced.task_arn)),
        ("ecs_task_definition", Some(produced.task_definition)),
    ];
    for (key, expected) in ecs {
        let read = record[key].as_str();
        assert_eq!(
            read,
            if metadata { expected } else { None },
            "case {case:?}: expected {key} present={metadata}, got {message:?}"
        );
    }
    // A task hosted on no container instance of its own has no Amazon EC2 instance, so no
    // record of it carries one.
    assert!(
        record["ec2_instance_id"].is_null(),
        "case {case:?}: expected no ec2_instance_id for a task on no container instance, got \
         {message:?}"
    );
}

/// RULE: a container routed through the task's log router has its lines delivered to the
/// destination its own plugin options name, as the record that router makes of each one — and
/// the container's own exit status and its task's stop are what they would be either way.
#[tokio::test]
async fn an_awsfirelens_container_has_its_lines_routed_as_records_by_the_tasks_log_router() {
    let router = emulator_with_cloudwatch_and_logs();
    create_cluster(&router, CLUSTER, "the cluster every row's task is placed into").await;
    create_log_group(&router).await;

    // Every row's task is placed up front, so each row's clock-owed start runs beside the
    // others rather than one row's after another's.
    let mut placed: Vec<(String, String)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        placed.push(place(&router, index, row).await);
    }

    for (row, (task_arn, task_definition)) in ROWS.iter().zip(&placed) {
        let case = row.case;
        let task = stopped_task(&router, task_arn, case).await;
        assert_eq!(
            string(&task, "stoppedReason", case),
            ESSENTIAL_CONTAINER_EXITED_REASON,
            "case {case:?}: expected the sentence Amazon ECS words that stop with, got {task}"
        );
        let app = container_of(&task, APP, case);
        assert_eq!(
            present_count(&app, "exitCode", case),
            Some(0),
            "case {case:?}: expected the status the routed container's program ended with, got \
             {app}"
        );

        let stream = stream_of(row, task_arn);
        let read = poll_until(
            case,
            &format!("{RECORDS} record(s) delivered to {stream}"),
            || async { json!(delivered(&router, &stream).await) },
            |read| read.as_array().is_some_and(|read| read.len() >= RECORDS),
        )
        .await;
        let messages: Vec<String> = read
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|message| message.as_str().map(str::to_string))
            .collect();
        assert_eq!(
            messages.len(),
            RECORDS,
            "case {case:?}: expected one delivery per line the container wrote in {stream}, got \
             {messages:?}"
        );
        let expected: [(&str, &str); RECORDS] = [
            (OUT_LINES[0], STDOUT),
            (OUT_LINES[1], STDOUT),
            (ERROR_LINE, STDERR),
        ];
        for (message, (line, source)) in messages.iter().zip(expected) {
            let produced = Produced {
                app: &app,
                task_arn,
                task_definition,
            };
            match row.delivers {
                Delivers::Record { metadata } => {
                    assert_record(message, line, source, &produced, metadata, case);
                }
                Delivers::OneField => assert_eq!(
                    message, line,
                    "case {case:?}: expected the `log` field alone in {stream}, got {message:?}"
                ),
            }
        }
    }
}
