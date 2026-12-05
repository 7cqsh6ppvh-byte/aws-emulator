// SPDX-License-Identifier: CC0-1.0

//! The SENTENCE an audit-logging configuration change is refused with on a
//! cluster that is not serving, end to end over the awsQuery wire.
//!
//! The RULE under test: a change to a cluster's audit-log delivery is admitted
//! only while the cluster is `available`, and the `InvalidClusterState` refusal
//! carries the sentence for THAT change — `Logging cannot be enabled at this
//! time. Please try again later.` for `EnableLogging` and the mirror of it for
//! `DisableLogging`. The text is fixed: it names the configuration change that
//! cannot be made and asks the caller to come back for it, and it names neither
//! the cluster nor the state the cluster happens to be in. So one sentence
//! covers every state the change cannot be made from, and a client that
//! waits-and-retries on the text recognises the refusal as the transient one it
//! is whichever of those states the cluster is in.
//!
//! The rows differ along what the rule generalises over: which configuration
//! change is asked for (on, off), which state the cluster is in (still being
//! provisioned, compute suspended, already restarting), which destination type
//! the change names (none at all, `s3`, `cloudwatch`, `s3table`) and which log
//! types it lists. The other half of the rule is asserted too: each of those
//! clusters takes both changes once it is serving, so the refusals are about the
//! state and not about the operation.
//!
//! The harness is shared with [`crate::cluster_lifecycle`], which owns it. No
//! Amazon S3 is mounted, which establishes nothing about any bucket and so
//! refuses nothing — the state gate is reached before the bucket is resolved,
//! which is itself part of the rule a row naming a bucket asserts.

use service_com_amazonaws_redshift_redshiftserviceversion20121201::state;

use crate::cluster_lifecycle::{Answer, Emulator};

/// The sentence `EnableLogging` refuses a cluster that is not serving with,
/// spelled out here rather than read off the crate under test, so a row cannot
/// pass by restating whatever the handler happened to build.
const ENABLE_REFUSAL: &str = "Logging cannot be enabled at this time. Please try again later.";

/// The sentence `DisableLogging` refuses such a cluster with. See
/// [`ENABLE_REFUSAL`].
const DISABLE_REFUSAL: &str = "Logging cannot be disabled at this time. Please try again later.";

/// One case: the configuration change, the cluster it is asked on and the
/// members it carries beside the cluster identifier.
struct Case {
    case: &'static str,
    /// `EnableLogging` or `DisableLogging`.
    operation: &'static str,
    /// Which of the clusters below — that is, which state — the row asks on.
    cluster: Cluster,
    /// `LogDestinationType`, or `None` for a request that names none.
    destination: Option<&'static str>,
    /// The `LogExports` entries the row lists, in order.
    log_exports: &'static [&'static str],
    /// The sentence the refusal must carry.
    expected: &'static str,
}

/// Which cluster, by the state it is in, a row asks its change on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cluster {
    /// A cluster the service is still bringing up.
    Provisioning,
    /// A cluster whose compute is suspended.
    Suspended,
    /// A cluster the service is already restarting.
    Restarting,
}

/// The identifier of each cluster above. The identifiers name no state, so a
/// state named in a refusal could only be the handler's own.
const PROVISIONING_CLUSTER: &str = "logging-gate-first";
const SUSPENDED_CLUSTER: &str = "logging-gate-second";
const RESTARTING_CLUSTER: &str = "logging-gate-third";

impl Cluster {
    fn identifier(self) -> &'static str {
        match self {
            Self::Provisioning => PROVISIONING_CLUSTER,
            Self::Suspended => SUSPENDED_CLUSTER,
            Self::Restarting => RESTARTING_CLUSTER,
        }
    }
}

/// One audit-logging configuration change over the wire.
async fn configure_logging(emulator: &Emulator, row: &Case) -> Answer {
    let identifier = row.cluster.identifier();
    let exports: Vec<(String, String)> = row
        .log_exports
        .iter()
        .enumerate()
        .map(|(index, log_type)| {
            (
                format!("LogExports.member.{}", index + 1),
                (*log_type).to_string(),
            )
        })
        .collect();
    let mut params: Vec<(&str, &str)> = vec![("ClusterIdentifier", identifier)];
    if let Some(destination) = row.destination {
        params.push(("LogDestinationType", destination));
    }
    // An S3 delivery names the bucket Amazon S3 would be asked about: the state
    // gate is reached first, so the bucket is never resolved at all.
    if row.destination.is_none_or(|named| named == state::LOG_DESTINATION_S3) {
        params.push(("BucketName", "redshift-logging-gate-bucket"));
    }
    params.extend(
        exports
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
    );
    emulator.call(row.operation, &params).await
}

/// Create one cluster and bring it to the state a logging change is admitted in,
/// by ADVANCING this emulator's clock across the provisioning span rather than
/// waiting for it.
async fn available_cluster(emulator: &Emulator, identifier: &str) {
    let created = emulator.create_minimal(identifier).await;
    assert_eq!(
        created.status, 200,
        "case seed {identifier}: expected 200, got {} with body {}",
        created.status, created.body
    );
    emulator.advance_clock(state::PROVISIONING_SPAN);
}

/// The cluster status Amazon Redshift reports for one cluster, read back through
/// its own `DescribeClusters`.
async fn reported_status(emulator: &Emulator, identifier: &str) -> String {
    let read = emulator
        .call("DescribeClusters", &[("ClusterIdentifier", identifier)])
        .await;
    read.text("ClusterStatus").unwrap_or_default()
}

#[tokio::test]
async fn the_logging_state_gate_refusal_is_this_operations_own_sentence() {
    let emulator = Emulator::new();

    // A cluster whose compute is suspended: paused, and the pause allowed to
    // fall due.
    available_cluster(&emulator, SUSPENDED_CLUSTER).await;
    let suspended = emulator
        .call("PauseCluster", &[("ClusterIdentifier", SUSPENDED_CLUSTER)])
        .await;
    assert_eq!(
        suspended.status, 200,
        "case seed the suspended cluster: expected 200, got {} with body {}",
        suspended.status, suspended.body
    );
    emulator.advance_clock(state::PROVISIONING_SPAN);

    // A cluster the service is already restarting, and one still being
    // provisioned. The clock is STOPPED from here, so neither transient state
    // can fall due while the table runs — whatever the host is doing.
    available_cluster(&emulator, RESTARTING_CLUSTER).await;
    emulator.stop_clock();
    let restarting = emulator
        .call("RebootCluster", &[("ClusterIdentifier", RESTARTING_CLUSTER)])
        .await;
    assert_eq!(
        restarting.status, 200,
        "case seed the restarting cluster: expected its restart to be accepted, got {} with \
         body {}",
        restarting.status, restarting.body
    );
    let created = emulator.create_minimal(PROVISIONING_CLUSTER).await;
    assert_eq!(
        created.status, 200,
        "case seed the provisioning cluster: expected 200, got {} with body {}",
        created.status, created.body
    );

    for row in [
        Case {
            case: "turning logging on, a cluster still being provisioned, no destination named",
            operation: "EnableLogging",
            cluster: Cluster::Provisioning,
            destination: None,
            log_exports: &[],
            expected: ENABLE_REFUSAL,
        },
        Case {
            case: "turning logging on, a cluster still being provisioned, delivery to CloudWatch \
                   Logs",
            operation: "EnableLogging",
            cluster: Cluster::Provisioning,
            destination: Some(state::LOG_DESTINATION_CLOUDWATCH),
            log_exports: &["connectionlog", "userlog"],
            expected: ENABLE_REFUSAL,
        },
        Case {
            case: "turning logging on, a cluster whose compute is suspended, system tables to S3 \
                   Tables",
            operation: "EnableLogging",
            cluster: Cluster::Suspended,
            destination: Some(state::LOG_DESTINATION_S3_TABLE),
            log_exports: &["all"],
            expected: ENABLE_REFUSAL,
        },
        Case {
            case: "turning logging on, a cluster the service is already restarting, delivery to \
                   a bucket",
            operation: "EnableLogging",
            cluster: Cluster::Restarting,
            destination: Some(state::LOG_DESTINATION_S3),
            log_exports: &[],
            expected: ENABLE_REFUSAL,
        },
        Case {
            case: "turning logging off, a cluster still being provisioned",
            operation: "DisableLogging",
            cluster: Cluster::Provisioning,
            destination: None,
            log_exports: &[],
            expected: DISABLE_REFUSAL,
        },
        Case {
            case: "turning logging off, a cluster whose compute is suspended, one log type",
            operation: "DisableLogging",
            cluster: Cluster::Suspended,
            destination: None,
            log_exports: &["useractivitylog"],
            expected: DISABLE_REFUSAL,
        },
        Case {
            case: "turning logging off, a cluster the service is already restarting",
            operation: "DisableLogging",
            cluster: Cluster::Restarting,
            destination: None,
            log_exports: &[],
            expected: DISABLE_REFUSAL,
        },
    ] {
        let refused = configure_logging(&emulator, &row).await;
        assert_eq!(
            (refused.status, refused.error_code().as_deref()),
            (400, Some("InvalidClusterState")),
            "case {}: expected 400 InvalidClusterState, got {} / {:?} with body {}",
            row.case,
            refused.status,
            refused.error_code(),
            refused.body
        );
        assert_eq!(
            refused.text("Message").as_deref(),
            Some(row.expected),
            "case {}: expected the message {:?}, got {:?} with body {}",
            row.case,
            row.expected,
            refused.text("Message"),
            refused.body
        );
        // The sentence names neither the cluster the request asked on nor the
        // state that cluster is in: one text covers every state the change
        // cannot be made from.
        let message = refused.text("Message").unwrap_or_default();
        let identifier = row.cluster.identifier();
        assert!(
            !message.contains(identifier),
            "case {}: expected the refusal not to name the cluster {identifier:?}, got {message:?}",
            row.case
        );
        let reported = reported_status(&emulator, identifier).await;
        assert!(
            !reported.is_empty() && !message.contains(&reported),
            "case {}: expected the refusal not to name the current state {reported:?}, got \
             {message:?}",
            row.case
        );
    }

    // The other half of the rule: every one of those clusters takes both changes
    // once it is serving again — so the refusals above were about the state and
    // not about the operation.
    emulator.advance_clock(state::PROVISIONING_SPAN);
    let resumed = emulator
        .call("ResumeCluster", &[("ClusterIdentifier", SUSPENDED_CLUSTER)])
        .await;
    assert_eq!(
        resumed.status, 200,
        "case resume the suspended cluster: expected 200, got {} with body {}",
        resumed.status, resumed.body
    );
    emulator.advance_clock(state::PROVISIONING_SPAN);
    for cluster in [
        Cluster::Provisioning,
        Cluster::Suspended,
        Cluster::Restarting,
    ] {
        let identifier = cluster.identifier();
        let served = reported_status(&emulator, identifier).await;
        assert_eq!(
            served,
            state::STATUS_AVAILABLE,
            "case the serving cluster {identifier}: expected it to be available, got {served:?}"
        );
        for (operation, destination) in [
            ("EnableLogging", Some(state::LOG_DESTINATION_CLOUDWATCH)),
            ("DisableLogging", None),
        ] {
            let row = Case {
                case: "the serving cluster",
                operation,
                cluster,
                destination,
                log_exports: &["connectionlog"],
                expected: "",
            };
            let answered = configure_logging(&emulator, &row).await;
            assert_eq!(
                answered.status, 200,
                "case the serving cluster {identifier}: expected {operation} to be accepted, got \
                 {} with body {}",
                answered.status, answered.body
            );
        }
    }
}
