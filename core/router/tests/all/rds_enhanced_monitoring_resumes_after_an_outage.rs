// SPDX-License-Identifier: CC0-1.0

//! Amazon RDS ENHANCED MONITORING across an instance that LEAVES SERVICE and comes back,
//! over the two services that have to agree for a client to read it: the OS metric documents
//! a monitored DB instance publishes, and the CloudWatch Logs group they are published into.
//!
//! RULE: a DB instance that carries a `MonitoringInterval` other than zero and a
//! `MonitoringRoleArn` collects OS metrics for as long as that configuration stands, and an
//! instance that is momentarily not running a database — applying a modification it asked to
//! apply at once, restarting, started again after a stop — collects them again from the moment
//! it is back in service. So the publisher's own clock may stand down only when nothing is
//! owed: whether an instance that is not publishing NOW will publish again is read from the
//! status transition this service already owes it, never from the instant it first became
//! ready, which for an instance that has been up for a while is long in the past.
//!
//! The table spans the ways one monitored instance leaves service and comes back: a
//! modification applied at once that turns its interval back on, a reboot, and a stop followed
//! by a start. Each leg is established by a CONDITION under a generous deadline — the
//! instance's own reported status, then the group growing by a document — never by a wall
//! clock, and the suite holds ONE instance, so no second monitored instance can keep the
//! publisher's clock alive on its behalf. That the documents STOP while the interval is 0 is
//! pinned by `rds_enhanced_monitoring_os_metrics`; what is pinned here is that they come back.
//!
//! Only a cross-service suite can pin this: the documents are published by Amazon RDS and read
//! back through CloudWatch Logs' own readers, over ONE engine, exactly as
//! `core/router/src/lib.rs` mounts them.

use std::sync::Arc;
use std::time::Instant;

use aws_emulator_router::{build_router, InMemoryEngine};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{element, opt_element};
use super::rds_cluster_lifecycle_calls::{rds, served, DEADLINE};
use super::rds_engine_log_export_to_cloudwatch_logs::{filtered_events, BOOT_STACK_SIZE};

/// The log group Amazon RDS publishes Enhanced Monitoring OS metric documents into.
const OS_METRICS_GROUP: &str = "RDSOSMetrics";

/// The role a monitored instance publishes under, in the form the member's own documented
/// example takes (`MonitoringRoleArn`: "for example `arn:aws:iam:123456789012:role/emaccess`").
const MONITORING_ROLE: &str = "arn:aws:iam::000000000000:role/emaccess";

/// The interval the instance below is monitored at: the shortest period
/// `MonitoringInterval` publishes, so the suite reads a document of one instance without
/// waiting out a long collection period.
const INTERVAL: &str = "1";

/// The engine and class the instance runs.
const ENGINE: &str = "postgres";
const CLASS: &str = "db.t3.micro";

/// The instance every leg below drives.
const INSTANCE: &str = "emu-em-outage";

/// How long this suite waits between two looks at the condition it is waiting for.
///
/// A good deal longer than the interval the instance is monitored at: the documents arrive on
/// their own, so looking again a few times per collection is as much as any condition here
/// needs, and this suite shares a test binary with every other cross-service suite.
const LOOK: std::time::Duration = std::time::Duration::from_millis(250);

/// How one leg takes the instance out of service and brings it back.
#[derive(Debug, Clone, Copy)]
enum Outage {
    /// `ModifyDBInstance` turns the interval back to 0 and then restores it, asking for both
    /// to be applied at once — so the instance is `modifying` when the write that restores
    /// its monitoring returns.
    MonitoringRestored,
    /// `RebootDBInstance` restarts the database engine: the instance is `rebooting` and comes
    /// back on its own.
    Rebooted,
    /// `StopDBInstance` takes the database out of service and `StartDBInstance` puts it back.
    StoppedAndStarted,
}

/// One row of the table: the leg, and the case it is reported under.
struct Leg {
    case: &'static str,
    outage: Outage,
}

/// The class the rule generalises over.
const LEGS: &[Leg] = &[
    Leg {
        case: "the interval is set back to 0 and restored, applied at once",
        outage: Outage::MonitoringRestored,
    },
    Leg {
        case: "the instance is rebooted",
        outage: Outage::Rebooted,
    },
    Leg {
        case: "the instance is stopped and started again",
        outage: Outage::StoppedAndStarted,
    },
];

/// Poll `DescribeDBInstances` until the instance reports `status`, answering the body.
async fn poll_status(router: &MultiServiceRouter, case: &str, status: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (code, body) = rds(
            router,
            "DescribeDBInstances",
            &[("DBInstanceIdentifier", INSTANCE)],
        )
        .await;
        if code == 200 && opt_element(&body, "DBInstanceStatus").as_deref() == Some(status) {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {INSTANCE} must reach {status:?}, last answer HTTP {code}: {body}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// How many OS metric documents the group holds in the stream of `resource_id`.
async fn documents(router: &MultiServiceRouter, case: &str, resource_id: &str) -> usize {
    filtered_events(router, case, OS_METRICS_GROUP, None)
        .await
        .into_iter()
        .filter(|(stream, message)| {
            // The stream is the instance's own `DbiResourceId`, and the document names it
            // too: both are read, so a message of some other instance cannot be counted.
            *stream == resource_id && message.contains(resource_id)
        })
        .count()
}

/// Wait until the group holds MORE than `baseline` documents for `resource_id`.
async fn poll_more_documents(
    router: &MultiServiceRouter,
    case: &str,
    resource_id: &str,
    baseline: usize,
) -> usize {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let held = documents(router, case, resource_id).await;
        if held > baseline {
            return held;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: {INSTANCE} must publish an OS metric document into \
             {OS_METRICS_GROUP} once it is back in service, still {held} after {baseline}"
        );
        tokio::time::sleep(LOOK).await;
    }
}

/// Take the instance out of service, the way this leg does — and leave it out, so the
/// baseline the caller then reads is a count no document can be added to until the instance
/// is back.
async fn drive(router: &MultiServiceRouter, case: &str, outage: Outage) {
    match outage {
        Outage::MonitoringRestored => {
            served(
                router,
                case,
                "ModifyDBInstance",
                &[
                    ("DBInstanceIdentifier", INSTANCE),
                    ("MonitoringInterval", "0"),
                    ("ApplyImmediately", "true"),
                ],
            )
            .await;
            // The modification applies over the span the instance reports `modifying` for, so
            // the baseline is taken once it is back in service: by then an interval of 0 has
            // been in force for longer than the period it was publishing at, and nothing is
            // going to publish until the interval is restored.
            poll_status(router, case, "available").await;
        }
        Outage::Rebooted => {
            // "Rebooting a DB instance restarts the database engine service": from the moment
            // this call is accepted the instance is `rebooting` and collects nothing, and it
            // comes back on its own — so this leg's restore is the WAIT below rather than a
            // second call.
            served(
                router,
                case,
                "RebootDBInstance",
                &[("DBInstanceIdentifier", INSTANCE)],
            )
            .await;
        }
        Outage::StoppedAndStarted => {
            served(
                router,
                case,
                "StopDBInstance",
                &[("DBInstanceIdentifier", INSTANCE)],
            )
            .await;
            // A stopped instance runs no database at all, and stays stopped until a start:
            // the baseline read after this is one nothing can add to.
            poll_status(router, case, "stopped").await;
        }
    }
}

/// Put the instance back into service, the way this leg does.
async fn restore(router: &MultiServiceRouter, case: &str, outage: Outage) {
    match outage {
        Outage::MonitoringRestored => {
            served(
                router,
                case,
                "ModifyDBInstance",
                &[
                    ("DBInstanceIdentifier", INSTANCE),
                    ("MonitoringInterval", INTERVAL),
                    ("ApplyImmediately", "true"),
                ],
            )
            .await;
        }
        // The restart brings the instance back by itself; the wait below is what this leg's
        // restore is.
        Outage::Rebooted => {}
        Outage::StoppedAndStarted => {
            served(
                router,
                case,
                "StartDBInstance",
                &[("DBInstanceIdentifier", INSTANCE)],
            )
            .await;
        }
    }
    // Whatever the leg, the instance is back in service on the clock's own schedule.
    let reported = poll_status(router, case, "available").await;
    assert_eq!(
        element(&reported, "MonitoringInterval"),
        INTERVAL,
        "case {case:?}: the instance is monitored again at the interval it carries: {reported}"
    );
}

/// A monitored instance that leaves service and comes back publishes OS metric documents
/// again, with no further call of any kind.
#[test]
fn a_monitored_db_instance_publishes_again_once_it_is_back_in_service() {
    std::thread::Builder::new()
        .name("rds-enhanced-monitoring-outage".to_string())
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
                served(
                    &router,
                    CASE,
                    "CreateDBInstance",
                    &[
                        ("DBInstanceIdentifier", INSTANCE),
                        ("Engine", ENGINE),
                        ("DBInstanceClass", CLASS),
                        ("AllocatedStorage", "20"),
                        ("MonitoringInterval", INTERVAL),
                        ("MonitoringRoleArn", MONITORING_ROLE),
                    ],
                )
                .await;
                let reported = poll_status(&router, CASE, "available").await;
                let resource_id = element(&reported, "DbiResourceId");
                // The documents arrive on their own first, so each leg below is about losing
                // and regaining them rather than about getting the first one.
                poll_more_documents(&router, CASE, &resource_id, 0).await;

                for leg in LEGS {
                    let case = leg.case;
                    drive(&router, case, leg.outage).await;
                    // What the group holds while the instance is out of service: the count the
                    // leg below must grow, read at a point nothing can add a document to
                    // until the instance is back in service.
                    let baseline = documents(&router, case, &resource_id).await;
                    restore(&router, case, leg.outage).await;
                    let resumed = poll_more_documents(&router, case, &resource_id, baseline).await;
                    assert!(
                        resumed > baseline,
                        "case {case:?}: expected more than {baseline} documents once the \
                         instance was back in service, got {resumed}"
                    );
                }
            });
        })
        .expect("a thread with the boot stack")
        .join()
        .expect("the suite thread");
}
