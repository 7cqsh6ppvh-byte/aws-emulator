// SPDX-License-Identifier: CC0-1.0

//! Amazon RDS ENHANCED MONITORING, across the two services that have to agree for a client to
//! read it: the OS metric documents a monitored DB instance publishes, and the CloudWatch Logs
//! group they are published into.
//!
//! RULE: a DB instance that carries a `MonitoringInterval` other than zero and a
//! `MonitoringRoleArn` is one Amazon RDS collects OS metrics for, and what it does with them
//! is publish a JSON document per collection into the `RDSOSMetrics` log group, in a log
//! stream named after the instance's own `DbiResourceId`, about one interval apart, for as
//! long as that configuration stands: setting the interval back to 0 stops the documents and
//! restoring it resumes them, while an interval outside the values the member publishes
//! ("Valid Values: 0 | 1 | 5 | 10 | 15 | 30 | 60") is refused. Each document carries what the
//! service holds about the instance — the engine it runs, the identifier and the resource id
//! it is published under, the instant it was collected, its engine's uptime and the hardware
//! its DB instance class publishes.
//!
//! Only a cross-service suite can pin this: the documents are published by Amazon RDS and read
//! back through CloudWatch Logs' own readers, over ONE engine, exactly as
//! `core/router/src/lib.rs` mounts them.
//!
//! Nothing here is timed. The stop is established by a WITNESS instance that keeps publishing:
//! the suite waits for the witness's own documents to advance — a condition, under a generous
//! deadline — and asserts that the stopped instance's stream did not grow across that span,
//! so the assertion is about which instance publishes rather than about how fast the host
//! runs. Two instances in all, and the shortest published interval, so the suite's own
//! footprint in this test binary stays small.

use std::sync::Arc;
use std::time::Instant;

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::Value;
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{element, opt_element};
use super::rds_cluster_lifecycle_calls::{rds, served, DEADLINE, LOOK};
use super::rds_engine_log_export_to_cloudwatch_logs::{filtered_events, BOOT_STACK_SIZE};

/// The log group Amazon RDS publishes Enhanced Monitoring OS metric documents into.
const OS_METRICS_GROUP: &str = "RDSOSMetrics";

/// The role a monitored instance publishes under, in the form the member's own documented
/// example takes (`MonitoringRoleArn`: "for example `arn:aws:iam:123456789012:role/emaccess`").
const MONITORING_ROLE: &str = "arn:aws:iam::000000000000:role/emaccess";

/// The interval every monitored instance below is created with: the shortest period
/// `MonitoringInterval` publishes, so the suite reads several documents of one instance
/// without waiting out a long collection period.
const INTERVAL: &str = "1";

/// An interval the member does NOT publish, which is refused.
const UNPUBLISHED_INTERVAL: &str = "7";

/// The engine and class every instance below runs, and the vCPU count and memory that class
/// publishes ("DB instance classes — hardware specifications", Amazon RDS User Guide:
/// `db.t3.micro`, 2 vCPUs, 1 GiB).
const ENGINE: &str = "postgres";
/// The engine name an OS metric document carries for that engine: the family in upper case,
/// which is the form the documents Amazon RDS publishes use.
const DOCUMENT_ENGINE: &str = "POSTGRES";
const CLASS: &str = "db.t3.micro";
const CLASS_VCPUS: u64 = 2;
const CLASS_MEMORY_KILOBYTES: u64 = 1024 * 1024;

/// One monitored instance: the identifier it is created under and the resource id it
/// publishes its documents in the stream of.
struct Monitored {
    identifier: String,
    resource_id: String,
}

/// Create a DB instance with Enhanced Monitoring on and poll it to `available`, answering what
/// its documents are published under.
async fn monitored_instance(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
) -> Monitored {
    served(
        router,
        case,
        "CreateDBInstance",
        &[
            ("DBInstanceIdentifier", identifier),
            ("Engine", ENGINE),
            ("DBInstanceClass", CLASS),
            ("AllocatedStorage", "20"),
            ("MonitoringInterval", INTERVAL),
            ("MonitoringRoleArn", MONITORING_ROLE),
        ],
    )
    .await;
    let reported = poll_instance(router, case, identifier).await;
    assert_eq!(
        element(&reported, "MonitoringInterval"),
        INTERVAL,
        "case {case:?}: the instance reports the interval it is monitored at: {reported}"
    );
    assert_eq!(
        element(&reported, "MonitoringRoleArn"),
        MONITORING_ROLE,
        "case {case:?}: the instance reports the role it publishes under: {reported}"
    );
    Monitored {
        identifier: identifier.to_string(),
        resource_id: element(&reported, "DbiResourceId"),
    }
}

/// Poll `DescribeDBInstances` until the instance reports `available`, answering the body.
async fn poll_instance(router: &MultiServiceRouter, case: &str, identifier: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) = rds(
            router,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", identifier)],
        )
        .await;
        if status == 200 && opt_element(&body, "DBInstanceStatus").as_deref() == Some("available")
        {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {identifier} must reach available, last answer HTTP {status}: {body}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// The OS metric documents the group holds for one instance, in the order they were ingested.
async fn documents_of(
    router: &MultiServiceRouter,
    case: &str,
    instance: &Monitored,
) -> Vec<Value> {
    filtered_events(router, case, OS_METRICS_GROUP, None)
        .await
        .into_iter()
        .filter(|(stream, _)| *stream == instance.resource_id)
        .map(|(_, message)| {
            serde_json::from_str(&message).unwrap_or_else(|error| {
                panic!("case {case:?}: an OS metric document is JSON, got {error} in {message}")
            })
        })
        .collect()
}

/// Wait until the group holds at least `wanted` documents for `instance`, answering them.
async fn poll_documents(
    router: &MultiServiceRouter,
    case: &str,
    instance: &Monitored,
    wanted: usize,
) -> Vec<Value> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let documents = documents_of(router, case, instance).await;
        if documents.len() >= wanted {
            return documents;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {} must publish at least {wanted} OS metric document(s) into \
             {OS_METRICS_GROUP}, got {}",
            instance.identifier,
            documents.len()
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// What every document of `instance` must carry: the facts this service holds about it.
fn assert_document(case: &str, instance: &Monitored, document: &Value) {
    assert_eq!(
        document["instanceResourceID"].as_str(),
        Some(instance.resource_id.as_str()),
        "case {case:?}: the document names the resource id it is published for: {document}"
    );
    assert_eq!(
        document["instanceID"].as_str(),
        Some(instance.identifier.as_str()),
        "case {case:?}: the document names the instance it is of: {document}"
    );
    assert_eq!(
        document["engine"].as_str(),
        Some(DOCUMENT_ENGINE),
        "case {case:?}: the document names the engine the instance runs: {document}"
    );
    assert_eq!(
        document["version"].as_f64(),
        Some(1.0),
        "case {case:?}: the document names the version of the format it is written in: \
         {document}"
    );
    assert_eq!(
        document["numVCPUs"].as_u64(),
        Some(CLASS_VCPUS),
        "case {case:?}: the document reports the vCPUs the instance's class publishes: \
         {document}"
    );
    assert_eq!(
        document["memory"]["total"].as_u64(),
        Some(CLASS_MEMORY_KILOBYTES),
        "case {case:?}: the document reports the memory the instance's class publishes, in \
         kilobytes: {document}"
    );
    let timestamp = document["timestamp"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the document is stamped: {document}"));
    assert!(
        timestamp.ends_with('Z') && timestamp.contains('T') && !timestamp.contains('.'),
        "case {case:?}: the document is stamped in the ISO 8601 form, in whole seconds, got \
         {timestamp:?}"
    );
    let uptime = document["uptime"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the document reports uptime: {document}"));
    assert_eq!(
        uptime.split(':').count(),
        3,
        "case {case:?}: uptime is written as HH:MM:SS, got {uptime:?}"
    );
}

/// The documents of a monitored instance arrive on their own, stop when the interval is set
/// back to 0, and resume when it is restored; an unpublished interval is refused.
#[test]
fn a_monitored_db_instance_publishes_os_metric_documents_until_its_interval_is_cleared() {
    std::thread::Builder::new()
        .name("rds-enhanced-monitoring".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            // `enable_all`, which is what the emulator's own boot path builds: an instance
            // create opens the engine's listener through the core, and binding a socket needs
            // the runtime's I/O driver.
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");
            runtime.block_on(async {
                const CASE: &str = "a monitored postgres instance";
                let monitored = monitored_instance(&router, CASE, "emu-em-watched").await;
                // The WITNESS: a second monitored instance, which keeps publishing while the
                // first one's monitoring is turned off and back on. It is what makes the stop
                // observable without timing anything.
                let witness = monitored_instance(&router, CASE, "emu-em-witness").await;

                // The documents arrive with no further call of any kind.
                let documents = poll_documents(&router, CASE, &monitored, 2).await;
                for document in &documents {
                    assert_document(CASE, &monitored, document);
                }
                // Each document is its own collection: they are stamped in order, and the one
                // the group holds last is the newest.
                let stamps: Vec<&str> = documents
                    .iter()
                    .filter_map(|document| document["timestamp"].as_str())
                    .collect();
                let mut ordered = stamps.clone();
                ordered.sort_unstable();
                assert_eq!(
                    stamps, ordered,
                    "case {CASE:?}: the documents are published in the order they were \
                     collected, got {stamps:?}"
                );
                // The group is the one CloudWatch Logs holds, with one stream per instance:
                // the witness publishes into its own, which is waited for rather than assumed.
                poll_documents(&router, CASE, &witness, 1).await;
                let streams = filtered_events(&router, CASE, OS_METRICS_GROUP, None).await;
                assert!(
                    streams
                        .iter()
                        .any(|(stream, _)| *stream == witness.resource_id),
                    "case {CASE:?}: each monitored instance publishes into its own stream, \
                     got {streams:?}"
                );

                // An interval of 0 is what "stops the collection of Enhanced Monitoring
                // metrics": from here on the instance publishes nothing.
                served(
                    &router,
                    CASE,
                    "ModifyDBInstance",
                    &[
                        ("DBInstanceIdentifier", monitored.identifier.as_str()),
                        ("MonitoringInterval", "0"),
                        ("ApplyImmediately", "true"),
                    ],
                )
                .await;
                // The witness is the clock here: once it has published two more documents,
                // the span the stopped instance would have published in has passed.
                let witness_before = documents_of(&router, CASE, &witness).await.len();
                poll_documents(&router, CASE, &witness, witness_before + 2).await;
                let stopped = documents_of(&router, CASE, &monitored).await.len();
                let witness_again = documents_of(&router, CASE, &witness).await.len();
                poll_documents(&router, CASE, &witness, witness_again + 2).await;
                assert_eq!(
                    documents_of(&router, CASE, &monitored).await.len(),
                    stopped,
                    "case {CASE:?}: an instance whose interval is 0 publishes nothing, while \
                     the witness beside it published two more documents"
                );
                let reported = served(
                    &router,
                    CASE,
                    "DescribeDBInstances",
                    &[("DBInstanceIdentifier", monitored.identifier.as_str())],
                )
                .await;
                assert_eq!(
                    element(&reported, "MonitoringInterval"),
                    "0",
                    "case {CASE:?}: the instance reports the interval it now carries: \
                     {reported}"
                );

                // Restoring the interval resumes the documents.
                served(
                    &router,
                    CASE,
                    "ModifyDBInstance",
                    &[
                        ("DBInstanceIdentifier", monitored.identifier.as_str()),
                        ("MonitoringInterval", INTERVAL),
                        ("ApplyImmediately", "true"),
                    ],
                )
                .await;
                let resumed = poll_documents(&router, CASE, &monitored, stopped + 1).await;
                assert_document(CASE, &monitored, resumed.last().expect("one document"));

                // And an interval outside the published values is refused, so no instance is
                // left carrying a period Enhanced Monitoring never collects at.
                let (status, body) = rds(
                    &router,
                    "ModifyDBInstance",
                    &[
                        ("DBInstanceIdentifier", monitored.identifier.as_str()),
                        ("MonitoringInterval", UNPUBLISHED_INTERVAL),
                        ("ApplyImmediately", "true"),
                    ],
                )
                .await;
                assert_eq!(
                    status, 400,
                    "case {CASE:?}: an unpublished interval is refused, got {body}"
                );
                assert_eq!(
                    opt_element(&body, "Code").as_deref(),
                    Some("InvalidParameterValue"),
                    "case {CASE:?}: {body}"
                );
                let message = opt_element(&body, "Message").unwrap_or_default();
                assert_eq!(
                    message,
                    "Invalid monitoring interval, please enter a value in \
                     [0, 1, 5, 10, 15, 30, 60]",
                    "case {CASE:?}: the refusal states the values the member publishes, got \
                     {message:?}"
                );
                let reported = served(
                    &router,
                    CASE,
                    "DescribeDBInstances",
                    &[("DBInstanceIdentifier", monitored.identifier.as_str())],
                )
                .await;
                assert_eq!(
                    element(&reported, "MonitoringInterval"),
                    INTERVAL,
                    "case {CASE:?}: the refused modification changed nothing: {reported}"
                );
                // The refusal is the same rule a CREATE is held to.
                let (status, body) = rds(
                    &router,
                    "CreateDBInstance",
                    &[
                        ("DBInstanceIdentifier", "emu-em-refused"),
                        ("Engine", ENGINE),
                        ("DBInstanceClass", CLASS),
                        ("MonitoringInterval", UNPUBLISHED_INTERVAL),
                        ("MonitoringRoleArn", MONITORING_ROLE),
                    ],
                )
                .await;
                assert_eq!(
                    status, 400,
                    "case {CASE:?}: a create naming an unpublished interval is refused, got \
                     {body}"
                );
                let (status, body) = rds(
                    &router,
                    "DescribeDBInstances",
                    &[("DBInstanceIdentifier", "emu-em-refused")],
                )
                .await;
                assert_eq!(
                    status, 404,
                    "case {CASE:?}: the refused create stored nothing, got {body}"
                );
                // An instance monitored at no interval at all publishes nothing: that is the
                // stop leg above, read the other way round — the same instance, now carrying
                // no interval, published nothing across the span the witness advanced through.
                // Nothing is created for it, so this suite holds two instances in all.
            });
        })
        .expect("a thread with the boot stack")
        .join()
        .expect("the suite thread");
}
