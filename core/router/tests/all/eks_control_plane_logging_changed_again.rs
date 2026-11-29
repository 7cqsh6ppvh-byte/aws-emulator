// SPDX-License-Identifier: CC0-1.0

//! An Amazon EKS cluster whose control plane logging is CHANGED AGAIN: what
//! `/aws/eks/<cluster name>/cluster` holds after a SEQUENCE of `logging`
//! configurations, each applied by its own `UpdateClusterConfig`.
//!
//! The RULE under test: **`LogSetup$enabled` is "If a log type is enabled, that log
//! type exports its control plane logs to CloudWatch Logs. If a log type isn't
//! enabled, that log type doesn't export its control plane logs. Each individual log
//! type can be enabled or disabled independently", so what a cluster exports is a
//! property of the configuration it holds AT THE TIME: a `logging` change replaces the
//! configuration before it, the one group `/aws/eks/<cluster name>/cluster` is opened
//! by the first type that needs it, and each type that has been enabled at any point
//! has exactly ONE stream in it, named after the control plane component whose logs
//! that type carries. Turning a type off removes neither the group nor the stream it
//! filled — the log records in a group belong to the account, and Amazon EKS publishes
//! no operation that deletes a customer's logs — and no later read of the cluster opens
//! a stream or adds a record for a type the configuration leaves off.**
//!
//! What this suite adds to the ones beside it, all of which apply ONE configuration per
//! cluster and read the export after it: `eks_logging_update_reaches_cloudwatch_logs.rs`
//! (how many types one call enables, and the same call made twice),
//! `eks_disabled_logging_then_enabled_reaches_cloudwatch_logs.rs` (the disabled/enabled
//! contrast under verified signatures, and who OWES an export whose own call could not
//! make it), `eks_stack_deployed_cluster_logging_enabled_afterwards.rs` (a cluster
//! CloudFormation created) and `eks_control_plane_logs.rs` /
//! `eks_control_plane_log_suppression.rs` (the export read straight after the accepted
//! call). None of them changes a cluster's configuration to a DIFFERENT one, which is
//! what a client that enables `api` first and audits later does — and it is the only
//! path on which a group that already exists has to be joined rather than opened, and
//! the only one on which a type can be turned off after it has exported.
//!
//! The rows differ along what the rule generalises over: how many changes one cluster
//! goes through, whether a change ADDS a type to the ones already exporting or REPLACES
//! them with a type the cluster never carried, which types they are, and whether the
//! last change leaves any type enabled at all — with a control row whose only change
//! enables nothing, after which there is no group to join.
//!
//! Two crates have to agree for it to hold (Amazon EKS provisions the export, Amazon
//! CloudWatch Logs owns the group and the streams), so the suite lives here. The EKS
//! driver is the test crate's own (`eks_wire`); the CloudWatch Logs half is one more
//! driver here, because that wire carries an `X-Amz-Target` no `eks_wire` driver sends.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::eks_wire::{cluster_body, eks, Answer, REGION};

/// The `X-Amz-Target` prefix CloudWatch Logs names an operation under: its service
/// shape's name. (Amazon EKS is `restJson1` and carries none.)
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";

/// The `UpdateStatus` an update still running reports, and the terminal one a
/// configuration change that was applied settles on
/// (`smithy_query(query="shape",shape="UpdateStatus")`).
const UPDATE_IN_PROGRESS: &str = "InProgress";
const UPDATE_SUCCESSFUL: &str = "Successful";

/// The control plane component each log type's streams are named after, as the Amazon
/// EKS control plane logging documentation publishes them — one entry per member of
/// `LogType`, in the order that model declares them
/// (`smithy_query(query="shape",shape="LogType")`).
const COMPONENT_OF_LOG_TYPE: &[(&str, &str)] = &[
    ("api", "kube-apiserver"),
    ("audit", "kube-apiserver-audit"),
    ("authenticator", "authenticator"),
    ("controllerManager", "kube-controller-manager"),
    ("scheduler", "kube-scheduler"),
];

/// How long one poll waits before looking again, and how many times it looks: a
/// cluster's activation and an update's completion are each owed from an instant no
/// fixed sleep can name, so every condition here is polled rather than waited for.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`]: 600 looks at 50ms is a 30-second deadline, far above every
/// span this service owes.
const POLLS: usize = 600;

/// How many times the cluster is read after its last change, to show that reading it
/// exports nothing further. More than one, because the export is owed by the cluster
/// rather than by a call, so a second and a third read are what a repeat would show up
/// on.
const READS_AFTER_THE_LAST_CHANGE: usize = 3;

/// The two services over ONE shared engine, as `core/router/src/lib.rs` mounts them:
/// Amazon EKS makes the export, Amazon CloudWatch Logs owns what it lands in.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These rows exercise handler behaviour, not request signing.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_eks_awswesleyfrontend::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(engine),
    );
    router
}

/// Drive one Amazon CloudWatch Logs operation over its awsJson1_1 wire.
fn logs(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    operation: &str,
    body: &Value,
) -> Answer {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://logs.{REGION}.amazonaws.com/"))
        .header("host", format!("logs.{REGION}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/logs/aws4_request, \
                 SignedHeaders=host, Signature=deadbeef"
            ),
        )
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("{LOGS_TARGET_PREFIX}.{operation}"))
        .body(bytes::Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let status = response.status().as_u16();
    let text = String::from_utf8_lossy(response.body()).to_string();
    let parsed = serde_json::from_str(&text).unwrap_or(Value::Null);
    Answer {
        status,
        error_type: None,
        text,
        body: parsed,
    }
}

/// The log group one cluster's control plane logs are exported to.
fn cluster_log_group(cluster: &str) -> String {
    format!("/aws/eks/{cluster}/cluster")
}

/// The component a log type's stream is named after.
fn component_of(log_type: &str) -> &'static str {
    COMPONENT_OF_LOG_TYPE
        .iter()
        .find(|(declared, _)| *declared == log_type)
        .map(|(_, component)| *component)
        .unwrap_or_else(|| panic!("{log_type:?} is not a declared log type"))
}

/// The component one stream belongs to: the LONGEST published component name the stream
/// is that component's name followed by a suffix. The longest, because one component's
/// name is a prefix of another's (`kube-apiserver` of `kube-apiserver-audit`).
fn component_of_stream(stream: &str) -> Option<&'static str> {
    COMPONENT_OF_LOG_TYPE
        .iter()
        .map(|(_, component)| *component)
        .filter(|component| {
            stream
                .strip_prefix(component)
                .is_some_and(|suffix| suffix.starts_with('-'))
        })
        .max_by_key(|component| component.len())
}

/// `types` in the order the model declares `LogType`'s members, which is the order a
/// cluster reports its enabled set in.
fn in_declared_order(types: &[&str]) -> Vec<String> {
    COMPONENT_OF_LOG_TYPE
        .iter()
        .filter(|(declared, _)| types.contains(declared))
        .map(|(declared, _)| (*declared).to_string())
        .collect()
}

/// The `logging` one change carries: the types it ENABLES in one entry, and — for a
/// change that enables none — every declared type in one disabling entry, which is how
/// a client turns logging off.
fn logging_enabling(types: &[&str]) -> Value {
    if types.is_empty() {
        let every: Vec<&str> = COMPONENT_OF_LOG_TYPE
            .iter()
            .map(|(declared, _)| *declared)
            .collect();
        return json!({ "clusterLogging": [{ "types": every, "enabled": false }] });
    }
    json!({ "clusterLogging": [{ "types": types, "enabled": true }] })
}

/// One Amazon EKS call that must be answered.
fn eks_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> Value {
    let answer = eks(router, runtime, method, uri, body);
    assert_eq!(
        answer.status, 200,
        "case {case:?}: eks {method} {uri} must answer 200, got {answer:?}"
    );
    answer.body
}

/// The cluster as `DescribeCluster` reports it — the read a client polls, and the read
/// that materialises whatever the clock has made due for it.
fn described_cluster(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
) -> Value {
    eks_ok(
        router,
        runtime,
        case,
        "GET",
        &format!("/clusters/{cluster}"),
        None,
    )["cluster"]
        .clone()
}

/// Wait for the cluster to report `ACTIVE` — the status `UpdateClusterConfig` needs,
/// which a create and the completion of an earlier update each owe it.
fn wait_until_active(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
) {
    for _ in 0..POLLS {
        if described_cluster(router, runtime, case, cluster)["status"] == json!("ACTIVE") {
            return;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    panic!("case {case:?}: the cluster {cluster:?} never reached ACTIVE");
}

/// The log types one cluster reports as enabled, in the order it reports them.
fn reported_enabled_types(cluster: &Value) -> Vec<String> {
    cluster["logging"]["clusterLogging"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|setup| setup["enabled"] == json!(true))
        .flat_map(|setup| {
            setup["types"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|named| named.as_str().map(str::to_owned))
                .collect::<Vec<String>>()
        })
        .collect()
}

/// Start one `logging` change and answer the id of the update it minted.
fn start_logging_change(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
    logging: Value,
) -> String {
    let answer = eks_ok(
        router,
        runtime,
        case,
        "POST",
        &format!("/clusters/{cluster}/update-config"),
        Some(json!({ "logging": logging })),
    );
    assert_eq!(
        answer["update"]["type"],
        json!("LoggingUpdate"),
        "case {case:?}: a logging change is a LoggingUpdate, got {answer}"
    );
    answer["update"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the update must carry an id, got {answer}"))
        .to_string()
}

/// Poll `DescribeUpdate` until the update leaves `InProgress`, and answer the status it
/// settled on — the step a client takes before it goes looking for the logs.
fn settled_update_status(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
    update_id: &str,
) -> String {
    for _ in 0..POLLS {
        let answer = eks_ok(
            router,
            runtime,
            case,
            "GET",
            &format!("/clusters/{cluster}/updates/{update_id}"),
            None,
        );
        let status = answer["update"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if status != UPDATE_IN_PROGRESS {
            return status;
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    panic!("case {case:?}: the update {update_id:?} never left {UPDATE_IN_PROGRESS}");
}

/// Whether CloudWatch Logs holds the cluster's group, found the way a client finds it:
/// `DescribeLogGroups` narrowed to that name as a prefix.
fn holds_log_group(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
) -> bool {
    let group = cluster_log_group(cluster);
    let answer = logs(
        router,
        runtime,
        "DescribeLogGroups",
        &json!({ "logGroupNamePrefix": group }),
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: DescribeLogGroups must answer, got {answer:?}"
    );
    answer.body["logGroups"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .any(|held| held["logGroupName"] == json!(group))
}

/// The streams the cluster's group holds, by name, sorted so two reads compare.
fn log_streams(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
) -> Vec<String> {
    let answer = logs(
        router,
        runtime,
        "DescribeLogStreams",
        &json!({ "logGroupName": cluster_log_group(cluster) }),
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: DescribeLogStreams must answer, got {answer:?}"
    );
    let mut names: Vec<String> = answer.body["logStreams"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|stream| stream["logStreamName"].as_str().map(str::to_owned))
        .collect();
    names.sort();
    names
}

/// The messages one stream of the cluster's group holds.
fn log_events(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
    stream: &str,
) -> Vec<String> {
    let answer = logs(
        router,
        runtime,
        "GetLogEvents",
        &json!({
            "logGroupName": cluster_log_group(cluster),
            "logStreamName": stream,
        }),
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: GetLogEvents must answer for {stream:?}, got {answer:?}"
    );
    answer.body["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["message"].as_str().map(str::to_owned))
        .collect()
}

/// Every stream of the cluster's group with the number of records in it, sorted by
/// stream name — the reading two passes are compared on.
fn streams_with_record_counts(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    cluster: &str,
) -> Vec<(String, usize)> {
    log_streams(router, runtime, case, cluster)
        .into_iter()
        .map(|stream| {
            let records = log_events(router, runtime, case, cluster, &stream).len();
            (stream, records)
        })
        .collect()
}

/// One row: the cluster, and the sequence of configurations it is put through — each
/// entry the types that change ENABLES, empty for a change that enables none.
struct Row {
    case: &'static str,
    cluster: &'static str,
    changes: &'static [&'static [&'static str]],
}

const ROWS: &[Row] = &[
    Row {
        case: "a second type added to a cluster already exporting one",
        cluster: "logging-again-added",
        changes: &[&["api"], &["api", "audit"]],
    },
    Row {
        case: "the configuration replaced by a type the cluster never carried",
        cluster: "logging-again-replaced",
        changes: &[&["scheduler"], &["authenticator"]],
    },
    Row {
        case: "two types turned on in turn, then every type turned off",
        cluster: "logging-again-disabled",
        changes: &[&["controllerManager"], &["controllerManager", "api"], &[]],
    },
    Row {
        case: "a cluster whose only change enables nothing",
        cluster: "logging-again-never",
        changes: &[&[]],
    },
];

#[test]
fn a_cluster_whose_logging_changes_again_keeps_one_group_and_every_stream_it_opened() {
    let router = emulator();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
        .expect("a current-thread runtime");

    for row in ROWS {
        let case = row.case;
        let cluster = row.cluster;
        let subnets = vec!["subnet-0a1b2c3d".to_string(), "subnet-1a2b3c4d".to_string()];
        let created = eks(
            &router,
            &runtime,
            "POST",
            "/clusters",
            Some(cluster_body(cluster, &subnets)),
        );
        assert_eq!(
            created.status, 200,
            "case {case:?}: CreateCluster must answer 200, got {created:?} ({})",
            created.message()
        );
        wait_until_active(&router, &runtime, case, cluster);
        // The create carried no logging at all, so nothing exports yet.
        assert!(
            !holds_log_group(&router, &runtime, case, cluster),
            "case {case:?}: a cluster that enables no log type must have no {} group",
            cluster_log_group(cluster)
        );

        // Every type this cluster has had enabled at ANY point, which is what the group
        // holds a stream for however the configuration changes afterwards.
        let mut ever_enabled: Vec<&'static str> = Vec::new();

        for (ordinal, enabling) in row.changes.iter().enumerate() {
            wait_until_active(&router, &runtime, case, cluster);
            let update_id = start_logging_change(
                &router,
                &runtime,
                case,
                cluster,
                logging_enabling(enabling),
            );
            let status = settled_update_status(&router, &runtime, case, cluster, &update_id);
            assert_eq!(
                status, UPDATE_SUCCESSFUL,
                "case {case:?}: change {ordinal} must settle on {UPDATE_SUCCESSFUL}, got \
                 {status:?}"
            );

            // WHAT THE CLUSTER REPORTS: the configuration this change carried, which
            // REPLACES the one before it rather than being merged into it.
            let reported =
                reported_enabled_types(&described_cluster(&router, &runtime, case, cluster));
            let expected = in_declared_order(enabling);
            assert_eq!(
                reported, expected,
                "case {case:?}: after change {ordinal} the cluster must report {expected:?} as \
                 enabled, got {reported:?}"
            );

            for log_type in enabling.iter() {
                if !ever_enabled.contains(log_type) {
                    ever_enabled.push(log_type);
                }
            }

            if ever_enabled.is_empty() {
                // Nothing has ever been enabled, so there is no group to join.
                assert!(
                    !holds_log_group(&router, &runtime, case, cluster),
                    "case {case:?}: after change {ordinal} a cluster that has never enabled a \
                     type must have no {} group",
                    cluster_log_group(cluster)
                );
                continue;
            }

            // WHAT CLOUDWATCH LOGS HOLDS: the ONE group, and one stream per type this
            // cluster has ever enabled — the streams of the types this change left off
            // included, since nothing a `logging` change does removes a record.
            assert!(
                holds_log_group(&router, &runtime, case, cluster),
                "case {case:?}: after change {ordinal} the group {} must be served",
                cluster_log_group(cluster)
            );
            let streams = log_streams(&router, &runtime, case, cluster);
            assert_eq!(
                streams.len(),
                ever_enabled.len(),
                "case {case:?}: after change {ordinal} the group must hold one stream per type \
                 ever enabled {ever_enabled:?}, got {streams:?}"
            );
            for log_type in &ever_enabled {
                let component = component_of(log_type);
                let found: Vec<&String> = streams
                    .iter()
                    .filter(|stream| component_of_stream(stream) == Some(component))
                    .collect();
                assert_eq!(
                    found.len(),
                    1,
                    "case {case:?}: after change {ordinal} {log_type:?} must have exactly one \
                     {component:?} stream, got {streams:?}"
                );
                let records = log_events(&router, &runtime, case, cluster, found[0]);
                assert!(
                    !records.is_empty(),
                    "case {case:?}: after change {ordinal} the stream {:?} of {log_type:?} must \
                     still hold its records, got {records:?}",
                    found[0]
                );
            }
        }

        if ever_enabled.is_empty() {
            continue;
        }

        // AND READING THE CLUSTER EXPORTS NOTHING FURTHER: the configuration in force has
        // already exported, and the types it leaves off export nothing at all, so neither
        // a stream nor a record is added by looking.
        let before = streams_with_record_counts(&router, &runtime, case, cluster);
        for _ in 0..READS_AFTER_THE_LAST_CHANGE {
            described_cluster(&router, &runtime, case, cluster);
        }
        let after = streams_with_record_counts(&router, &runtime, case, cluster);
        assert_eq!(
            after, before,
            "case {case:?}: reading the cluster must add no stream and no record, got {after:?} \
             against {before:?}"
        );
    }
}
