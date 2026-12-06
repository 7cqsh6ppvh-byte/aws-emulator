// SPDX-License-Identifier: CC0-1.0

//! Where a FireLens-routed container's output is DISCOVERED: the log group and the log stream a
//! client finds the routed lines under, read through CloudWatch Logs' own listing operations.
//!
//! RULE under test, over the whole class rather than one launch:
//!
//! > A container whose `LogConfiguration$logDriver` is `awsfirelens` has its output handed to the
//! > task's log router — the container carrying a `firelensConfiguration`, "used to specify and
//! > configure a log router for container logs" — and the routed container's own
//! > `logConfiguration$options` ("the configuration options to send to the log driver") are the
//! > output plugin that router sends through. So the destination those options name HOLDS the
//! > routed lines: the log stream they name exists in the log group they name, in the Region they
//! > name or else the one the task was launched in, and it carries one delivery per line the
//! > container wrote.
//!
//! What this suite pins is the DISCOVERY path a client uses when it does not know the stream
//! beforehand — `DescribeLogGroups` and `DescribeLogStreams`, then `GetLogEvents` — rather than
//! reading a stream it names outright. A destination nothing creates is a destination a client
//! cannot find, so each row looks the group and the stream up by prefix before reading a line.
//!
//! Sources: `smithy_query(query="shape",shape="LogConfiguration,FirelensConfiguration")` for the
//! members the revision carries, and
//! `smithy_query(query="operation",operation="DescribeLogGroups,DescribeLogStreams,GetLogEvents")`
//! on the CloudWatch Logs model for the listings read back.
//!
//! The rows differ along what the rule generalises over: WHERE the Region comes from (the
//! plugin's own option, or the Region the task was launched in), HOW the stream is named (a name
//! outright, a prefix the records' tag completes), and WHO creates the log group (the client
//! before the launch, or the plugin configured to create it).
//!
//! Amazon ECS and CloudWatch Logs are mounted on ONE shared engine the way the production router
//! mounts them, so every group, stream and event here is read back through CloudWatch Logs' own
//! API. Every wait polls for its CONDITION until a generous deadline passes; no assertion is
//! about how long anything took.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    awsvpc_network_configuration, create_cluster, emulator_with_cloudwatch_and_logs, list, logs,
    ok, poll_until, present_count, string, SIGNED_REGION,
};

/// The cluster every task below is placed in.
const CLUSTER: &str = "firelensdiscovery";

/// The routed container: the one whose `logConfiguration` names the `awsfirelens` driver.
const APP: &str = "app";

/// The task's log router: the container carrying a `firelensConfiguration`.
const ROUTER: &str = "log_router";

/// The image both containers start from: a release of the one public gallery this emulator
/// serves.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The log group the rows whose client creates it up front deliver into.
const CLIENT_GROUP: &str = "/emulator/ecs/firelens-discovery";

/// The log group only the plugin's own `auto_create_group` brings into being, so a row that finds
/// it proves the plugin created it.
const PLUGIN_GROUP: &str = "/emulator/ecs/firelens-plugin-created";

/// The lines the routed container writes: one on standard output and one on standard error, so a
/// row reads back which stream each delivery came from.
const OUT_LINE: &str = "DISCOVER-OUT";
const ERROR_LINE: &str = "DISCOVER-ERR";

/// The names of the two standard streams, as a record of a line written on one carries it.
const STDOUT: &str = "stdout";
const STDERR: &str = "stderr";

/// The field of each delivered record carrying the line the container wrote, and the one carrying
/// the stream it wrote it on. Spelled out here rather than imported, so a wrong constant in the
/// implementation cannot make this suite pass.
const RECORD_LINE: &str = "log";
const RECORD_SOURCE: &str = "source";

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

/// One row: how the plugin's options name the destination, and who creates the group.
struct Row {
    case: &'static str,
    /// The log group the plugin's options name.
    group: &'static str,
    /// Whether the client creates that group before the task is placed.
    client_creates_group: bool,
    /// Whether the plugin is configured to create the group itself.
    auto_create_group: bool,
    /// The Region the plugin's options name, and `None` for options that name none — which is
    /// the Region the task was launched in.
    region: Option<&'static str>,
    stream: Stream,
}

const ROWS: &[Row] = &[
    Row {
        // The reported class: a stream named outright in a group the client made, with the
        // Region stated.
        case: "a group the client created, the Region named, the stream named outright",
        group: CLIENT_GROUP,
        client_creates_group: true,
        auto_create_group: false,
        region: Some(SIGNED_REGION),
        stream: Stream::Named("fl-discovered"),
    },
    Row {
        // No Region option: the group is the one in the Region the task was launched in, and
        // the stream is built from a prefix.
        case: "no Region option and a stream prefix completed by the records' tag",
        group: CLIENT_GROUP,
        client_creates_group: true,
        auto_create_group: false,
        region: None,
        stream: Stream::Prefixed("disc-"),
    },
    Row {
        // Nobody creates the group up front: the plugin's own option does, so the client finds
        // a group it never created.
        case: "auto_create_group brings the destination group into being",
        group: PLUGIN_GROUP,
        client_creates_group: false,
        auto_create_group: true,
        region: Some(SIGNED_REGION),
        stream: Stream::Named("fl-plugin-created"),
    },
];

/// The log groups CloudWatch Logs holds whose name starts with `prefix`.
async fn log_groups(router: &MultiServiceRouter, prefix: &str) -> Vec<String> {
    let (status, body) = logs(
        router,
        "DescribeLogGroups",
        json!({ "logGroupNamePrefix": prefix }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    names(&body, "logGroups", "logGroupName")
}

/// The log streams CloudWatch Logs holds in `group` whose name starts with `prefix`.
async fn log_streams(router: &MultiServiceRouter, group: &str, prefix: &str) -> Vec<String> {
    let (status, body) = logs(
        router,
        "DescribeLogStreams",
        json!({ "logGroupName": group, "logStreamNamePrefix": prefix }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    names(&body, "logStreams", "logStreamName")
}

/// The `member` of every entry of the list `list_member` of `body`, as the names a listing
/// answers with.
fn names(body: &Value, list_member: &str, member: &str) -> Vec<String> {
    body[list_member]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| entry[member].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The messages CloudWatch Logs holds in `stream` of `group`, oldest first. A stream nothing has
/// been delivered to yet reads as no messages, which is what a poll waits out.
async fn delivered(router: &MultiServiceRouter, group: &str, stream: &str) -> Vec<String> {
    let (status, body) = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": group,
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

/// Register one row's FARGATE/`awsvpc` revision — the routed container and the log router beside
/// it — and place one task of it. Answers the task's ARN.
async fn place(router: &MultiServiceRouter, index: usize, row: &Row) -> String {
    let case = row.case;
    let family = format!("firelensdiscovery-{index}");
    let mut options = json!({
        "Name": "cloudwatch_logs",
        "log_group_name": row.group,
    });
    if let Some(region) = row.region {
        options["region"] = json!(region);
    }
    if row.auto_create_group {
        options["auto_create_group"] = json!("true");
    }
    match row.stream {
        Stream::Named(name) => options["log_stream_name"] = json!(name),
        Stream::Prefixed(prefix) => options["log_stream_prefix"] = json!(prefix),
    }
    let program = format!("echo {OUT_LINE}; echo {ERROR_LINE} >&2; exit 0");
    let app = json!({
        "name": APP,
        "image": IMAGE,
        "essential": true,
        "command": ["sh", "-c", program],
        "logConfiguration": { "logDriver": "awsfirelens", "options": options },
    });
    let log_router = json!({
        "name": ROUTER,
        "image": IMAGE,
        "essential": false,
        "firelensConfiguration": { "type": "fluentbit" },
    });
    ok(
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
    assert!(
        list(&placed, "failures", case).is_empty(),
        "case {case:?}: expected the placement to report no failure, got {placed}"
    );
    let tasks = list(&placed, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {placed}"
    );
    string(&tasks[0], "taskArn", case)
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

/// RULE: the destination a routed container's output plugin names holds that container's lines —
/// the group and the stream are there to be found through CloudWatch Logs' own listings, whatever
/// names them and whoever created the group.
#[tokio::test]
async fn a_firelens_routed_containers_destination_is_discoverable_and_holds_its_lines() {
    let router = emulator_with_cloudwatch_and_logs();
    create_cluster(&router, CLUSTER, "the cluster every row's task is placed into").await;
    // The groups the rows whose CLIENT owns them deliver into, created through CloudWatch Logs'
    // own API. A group only a plugin's own option brings into being is deliberately left
    // uncreated, and is asserted absent first so finding it later can only be the plugin's work.
    let mut created: Vec<&str> = Vec::new();
    for row in ROWS {
        if !row.client_creates_group || created.contains(&row.group) {
            continue;
        }
        let (status, body) = logs(
            &router,
            "CreateLogGroup",
            json!({ "logGroupName": row.group }),
        )
        .await;
        assert_eq!(
            status, 200,
            "setup for {:?}: CreateLogGroup must answer 200 for {}, got {body}",
            row.case, row.group
        );
        created.push(row.group);
    }
    for row in ROWS {
        if row.client_creates_group {
            continue;
        }
        assert!(
            log_groups(&router, row.group).await.is_empty(),
            "setup for {:?}: expected {} not to exist before any task is placed",
            row.case,
            row.group
        );
    }

    // Every row's task is placed up front, so each row's clock-owed start runs beside the
    // others rather than one row's after another's.
    let mut placed: Vec<String> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        placed.push(place(&router, index, row).await);
    }

    for (row, task_arn) in ROWS.iter().zip(&placed) {
        let case = row.case;
        let stream = stream_of(row, task_arn);

        // The group: listed by prefix, whether the client or the plugin created it.
        let groups = poll_until(
            case,
            &format!("the log group {} to be listed", row.group),
            || async { json!(log_groups(&router, row.group).await) },
            |read| {
                read.as_array()
                    .is_some_and(|read| read.iter().any(|name| name == &json!(row.group)))
            },
        )
        .await;
        assert!(
            groups
                .as_array()
                .is_some_and(|read| read.iter().any(|name| name == &json!(row.group))),
            "case {case:?}: expected {} among the listed groups, got {groups}",
            row.group
        );
        // The stream: found in that group by the prefix a client knows, rather than named
        // outright.
        let lookup_prefix = match row.stream {
            Stream::Named(name) => name.to_string(),
            Stream::Prefixed(prefix) => prefix.to_string(),
        };
        let streams = poll_until(
            case,
            &format!("the log stream {stream} to be listed in {}", row.group),
            || async { json!(log_streams(&router, row.group, &lookup_prefix).await) },
            |read| {
                read.as_array()
                    .is_some_and(|read| read.iter().any(|name| name == &json!(stream)))
            },
        )
        .await;
        let listed: Vec<String> = streams
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|name| name.as_str().map(str::to_string))
            .collect();
        assert_eq!(
            listed,
            vec![stream.clone()],
            "case {case:?}: expected exactly the stream the plugin's options name under the \
             prefix {lookup_prefix:?}, got {listed:?}"
        );

        // The lines: one delivery per line the container wrote, carrying the stream it was
        // written on.
        let expected: [(&str, &str); 2] = [(OUT_LINE, STDOUT), (ERROR_LINE, STDERR)];
        let read = poll_until(
            case,
            &format!("{} record(s) delivered to {stream}", expected.len()),
            || async { json!(delivered(&router, row.group, &stream).await) },
            |read| {
                read.as_array()
                    .is_some_and(|read| read.len() >= expected.len())
            },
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
            expected.len(),
            "case {case:?}: expected one delivery per line the container wrote in {stream}, got \
             {messages:?}"
        );
        for (message, (line, source)) in messages.iter().zip(expected) {
            let record: Value = serde_json::from_str(message).unwrap_or_else(|_| {
                panic!("case {case:?}: expected a JSON record, got {message:?}")
            });
            assert_eq!(
                record[RECORD_LINE].as_str(),
                Some(line),
                "case {case:?}: expected the line under {RECORD_LINE}, got {message:?}"
            );
            assert_eq!(
                record[RECORD_SOURCE].as_str(),
                Some(source),
                "case {case:?}: expected the stream {source:?} under {RECORD_SOURCE}, got \
                 {message:?}"
            );
        }

        // Nothing about the delivery changes what the container itself did: its program ended
        // successfully, which is what the task reports for it.
        let described = poll_until(
            case,
            "the routed container to report the status its program ended with",
            || async {
                ok(
                    &router,
                    "DescribeTasks",
                    json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
                    case,
                )
                .await
            },
            |body| {
                body["tasks"][0]["containers"]
                    .as_array()
                    .is_some_and(|containers| {
                        containers.iter().any(|reported| {
                            reported["name"].as_str() == Some(APP) && !reported["exitCode"].is_null()
                        })
                    })
            },
        )
        .await;
        let app = list(&described, "tasks", case)
            .into_iter()
            .next()
            .map(|task| {
                list(&task, "containers", case)
                    .into_iter()
                    .find(|container| container["name"].as_str() == Some(APP))
                    .unwrap_or_else(|| panic!("case {case:?}: expected the container {APP}"))
            })
            .unwrap_or_else(|| panic!("case {case:?}: expected the task back, got {described}"));
        assert_eq!(
            present_count(&app, "exitCode", case),
            Some(0),
            "case {case:?}: expected the status the routed container's program ended with, got \
             {app}"
        );
    }
}
