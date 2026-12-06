// SPDX-License-Identifier: CC0-1.0

//! `DBInstanceStatus` on EVERY report of a DB instance, in every state one passes through, on
//! the ASSEMBLED emulator and through the front door an AWS SDK Amazon Neptune client reaches
//! (all three views of that model sign `rds`, so a graph cluster and its members are held by
//! Amazon RDS).
//!
//! RULE: every answer that carries a `DBInstance` carries that instance's CURRENT lifecycle
//! state in `DBInstanceStatus` — the member is serialized with a non-empty value on every such
//! answer, whatever shape the call took (the create's own answer, a report scoped by
//! identifier, one scoped by ARN, one scoped by a published filter, the Region's whole report,
//! and the answer of a call that MOVES the status) and whichever state the instance is in: the
//! transient `creating` a create is answered in, the terminal `available` the clock owes it,
//! and the transient `rebooting` a restart puts it in before the clock returns it to
//! `available`. That member is what a client polls the lifecycle with, so one that is absent
//! or empty leaves every waiter unable to tell creating from available from failed, and the
//! status a settled instance reports has to be the same through every one of those reports —
//! not one answer per report shape.
//!
//! The suite lives beside the router because the rule is about the ASSEMBLED front door the
//! shared `rds` signing name resolves to, and spans both shapes a DB instance comes in there:
//! a member of a DB cluster (the graph engine, whose instances are always members) and a
//! standalone instance.
//!
//! The span a provisioning instance is owed is deliberately NON-ZERO — a caller reading
//! straight after a create still observes `creating`, exactly as it would against the real
//! service — so every wait here is a poll loop for the CONDITION under a generous deadline,
//! and nothing asserts on how long the host took.
//!
//! Sources: `smithy_query(query="doc", shape="DBInstance", member="DBInstanceStatus")` —
//! "Specifies the current state of this database"; `smithy_query(query="doc",
//! shape="DescribeDBInstancesMessage", member="DBInstanceIdentifier")` — "the user-supplied
//! instance identifier or the Amazon Resource Name (ARN) of the DB instance"; the same
//! message's `Filters` member for the filter names a report may be scoped by (`db-cluster-id`,
//! `db-instance-id`, `dbi-resource-id`, `domain`, `engine`); `smithy_query(query="doc",
//! shape="RebootDBInstance")` — "Rebooting a DB instance results in a momentary outage, during
//! which the DB instance status is set to rebooting"; and `smithy_query(query="doc",
//! shape="CreateDBInstanceMessage", member="Engine")` for the engines a DB instance runs.

use std::time::Instant;

use smithy_server_runtime::MultiServiceRouter;

use crate::pi_source_instance_converges_through_any_report::instance_block;
use crate::query_wire::{element, opt_element};
use crate::rds_cluster_lifecycle_calls::{
    await_available_instance, build_router, served, DEADLINE, LOOK, STATUS_AVAILABLE,
};

/// The transient state a create is answered in, and the one a restart puts a running instance
/// in: "the DB instance status is set to rebooting".
const CREATING: &str = "creating";
const REBOOTING: &str = "rebooting";

/// The master user a standalone instance of an engine that HAS one is created with, and its
/// password: test credentials, and the only place in this suite they appear.
const MASTER_USER: &str = "emuadmin";
const MASTER_PASSWORD: &str = "emu-Secret-57";

/// One row: the instance whose every report must carry its state, and how it is created.
struct StateCase {
    case: &'static str,
    identifier: &'static str,
    /// The engine the instance runs — one of the values `CreateDBInstanceMessage$Engine`
    /// publishes.
    engine: &'static str,
    class: &'static str,
    /// The DB cluster the instance joins, with the members that cluster's own create carries,
    /// or `None` for a standalone instance that belongs to no cluster.
    cluster: Option<Cluster>,
    /// The members this instance's create carries beside its identifier, engine and class.
    extra: &'static [(&'static str, &'static str)],
}

/// The DB cluster a member joins: its identifier and what its create asks for.
struct Cluster {
    identifier: &'static str,
    members: &'static [(&'static str, &'static str)],
}

/// The rows span what the rule generalises over: whether the instance is a MEMBER of a DB
/// cluster or stands alone, the ENGINE it runs (the graph engine of the recorded flow, an
/// Aurora engine, and a standalone one), the CLASS it is ordered in (burstable, Graviton,
/// memory-optimised) and the optional members its create carries. The recorded shape — a
/// `db.t4g.medium` writer joining an encrypted, IAM-authenticated graph cluster — is ONE row
/// among them.
const STATE_CASES: &[StateCase] = &[
    StateCase {
        case: "the writer of an encrypted, IAM-authenticated graph cluster",
        identifier: "emu-state-graph-writer",
        engine: "neptune",
        class: "db.t4g.medium",
        cluster: Some(Cluster {
            identifier: "emu-state-graph",
            members: &[
                ("Engine", "neptune"),
                ("StorageEncrypted", "true"),
                ("EnableIAMDatabaseAuthentication", "true"),
                ("DeletionProtection", "false"),
            ],
        }),
        extra: &[("PubliclyAccessible", "false")],
    },
    StateCase {
        case: "a second member of a graph cluster created with neither setting",
        identifier: "emu-state-graph-reader",
        engine: "neptune",
        class: "db.r5.large",
        cluster: Some(Cluster {
            identifier: "emu-state-graph-plain",
            members: &[("Engine", "neptune")],
        }),
        extra: &[],
    },
    StateCase {
        case: "a member of an Aurora PostgreSQL cluster, on a Graviton class",
        identifier: "emu-state-aurora-writer",
        engine: "aurora-postgresql",
        class: "db.r6g.large",
        cluster: Some(Cluster {
            identifier: "emu-state-aurora",
            members: &[
                ("Engine", "aurora-postgresql"),
                ("MasterUsername", MASTER_USER),
                ("MasterUserPassword", MASTER_PASSWORD),
            ],
        }),
        extra: &[("PubliclyAccessible", "false")],
    },
    StateCase {
        case: "a standalone MySQL instance, which belongs to no cluster at all",
        identifier: "emu-state-standalone-mysql",
        engine: "mysql",
        class: "db.t3.medium",
        cluster: None,
        extra: &[
            ("AllocatedStorage", "20"),
            ("MasterUsername", MASTER_USER),
            ("MasterUserPassword", MASTER_PASSWORD),
            ("BackupRetentionPeriod", "0"),
            ("MultiAZ", "false"),
        ],
    },
];

/// How one report of an instance is addressed. Each is a published way to ask for the
/// instance, and each must answer with its state.
#[derive(Debug, Clone, Copy)]
enum ReportBy {
    /// `DescribeDBInstances(DBInstanceIdentifier=<identifier>)` — the recorded flow.
    Identifier,
    /// The same report addressed by the instance's ARN, the other form that member takes.
    Arn,
    /// The Region's whole report, which names no instance at all.
    Region,
    /// Scoped by the `engine` filter.
    EngineFilter,
    /// Scoped by the `db-instance-id` filter.
    InstanceIdFilter,
    /// Scoped by the `db-cluster-id` filter — only a MEMBER of a cluster is reachable this
    /// way, so it is asked only for a row that has one.
    ClusterIdFilter,
}

/// The reports every row is read through, in the order they are asked.
const REPORTS: &[ReportBy] = &[
    ReportBy::Identifier,
    ReportBy::Arn,
    ReportBy::Region,
    ReportBy::EngineFilter,
    ReportBy::InstanceIdFilter,
    ReportBy::ClusterIdFilter,
];

/// Read `row`'s instance through `report`, answered with the whole XML body, or `None` where
/// this row cannot be addressed that way.
async fn report(
    router: &MultiServiceRouter,
    row: &StateCase,
    report_by: ReportBy,
    arn: &str,
) -> Option<String> {
    let members: Vec<(&str, &str)> = match report_by {
        ReportBy::Identifier => vec![("DBInstanceIdentifier", row.identifier)],
        ReportBy::Arn => vec![("DBInstanceIdentifier", arn)],
        ReportBy::Region => Vec::new(),
        ReportBy::EngineFilter => vec![
            ("Filters.Filter.1.Name", "engine"),
            ("Filters.Filter.1.Values.Value.1", row.engine),
        ],
        ReportBy::InstanceIdFilter => vec![
            ("Filters.Filter.1.Name", "db-instance-id"),
            ("Filters.Filter.1.Values.Value.1", row.identifier),
        ],
        ReportBy::ClusterIdFilter => vec![
            ("Filters.Filter.1.Name", "db-cluster-id"),
            (
                "Filters.Filter.1.Values.Value.1",
                row.cluster.as_ref()?.identifier,
            ),
        ],
    };
    Some(served(router, row.case, "DescribeDBInstances", &members).await)
}

/// The state `row`'s instance reports through `report`: the `DBInstanceStatus` of the one
/// `DBInstance` block that names it, asserted PRESENT and non-empty — the member a client
/// polls the lifecycle with is never withheld.
async fn reported_state(
    router: &MultiServiceRouter,
    row: &StateCase,
    report_by: ReportBy,
    arn: &str,
) -> Option<String> {
    let body = report(router, row, report_by, arn).await?;
    let block = instance_block(&body, row.identifier).unwrap_or_else(|| {
        panic!(
            "case {:?}: the report addressed {report_by:?} must carry {:?}, got {body}",
            row.case, row.identifier
        )
    });
    let state = opt_element(&block, "DBInstanceStatus");
    assert!(
        state.as_deref().is_some_and(|value| !value.is_empty()),
        "case {:?}: the report addressed {report_by:?} must carry a non-empty DBInstanceStatus \
         for {:?}, got {state:?} in {block}",
        row.case,
        row.identifier
    );
    state
}

/// Every report of `row`'s instance, each asserted to carry a non-empty state, and each of
/// those states asserted to be one of `expected` — the states the instance can be in at this
/// point of its lifecycle.
async fn every_report_states_one_of(
    router: &MultiServiceRouter,
    row: &StateCase,
    arn: &str,
    expected: &[&str],
) {
    for report_by in REPORTS {
        let Some(state) = reported_state(router, row, *report_by, arn).await else {
            continue;
        };
        assert!(
            expected.contains(&state.as_str()),
            "case {:?}: expected the report addressed {report_by:?} to state one of \
             {expected:?} for {:?}, got {state:?}",
            row.case,
            row.identifier
        );
    }
}

/// Create the DB cluster `row`'s instance joins, when it joins one.
async fn create_cluster(router: &MultiServiceRouter, row: &StateCase) {
    let Some(cluster) = row.cluster.as_ref() else {
        return;
    };
    let mut members: Vec<(&str, &str)> = vec![("DBClusterIdentifier", cluster.identifier)];
    members.extend_from_slice(cluster.members);
    served(router, row.case, "CreateDBCluster", &members).await;
}

/// `CreateDBInstance` for one row, answered with its XML body.
async fn create_instance(router: &MultiServiceRouter, row: &StateCase) -> String {
    let mut members: Vec<(&str, &str)> = vec![
        ("DBInstanceIdentifier", row.identifier),
        ("Engine", row.engine),
        ("DBInstanceClass", row.class),
    ];
    if let Some(cluster) = row.cluster.as_ref() {
        members.push(("DBClusterIdentifier", cluster.identifier));
    }
    members.extend_from_slice(row.extra);
    served(router, row.case, "CreateDBInstance", &members).await
}

#[tokio::test]
async fn every_report_of_a_db_instance_carries_its_current_state() {
    let router = build_router();

    for row in STATE_CASES {
        create_cluster(&router, row).await;

        // The create's own answer carries the transient state the instance is in: the span it
        // is owed is not zero, so this is `creating` and not the terminal state.
        let created = create_instance(&router, row).await;
        let answered = element(&created, "DBInstanceStatus");
        assert_eq!(
            answered, CREATING,
            "case {:?}: expected the create of {:?} to be answered in {CREATING:?}, got \
             {answered:?} in {created}",
            row.case, row.identifier
        );
        // The ARN the create minted, which is the other form a report may address it by.
        let arn = element(&created, "DBInstanceArn");

        // While it provisions, every report carries a state too — the transient one, or the
        // terminal one where the clock has already made it due.
        every_report_states_one_of(&router, row, &arn, &[CREATING, STATUS_AVAILABLE]).await;

        // The wait a client performs before it uses the instance. Once it is settled, every
        // report has to agree on the SAME terminal state.
        await_available_instance(&router, row.case, row.identifier).await;
        every_report_states_one_of(&router, row, &arn, &[STATUS_AVAILABLE]).await;

        // A call that MOVES the state answers with the state it moved the instance to, and
        // every report then carries that transient state or the one the clock owes after it.
        let rebooted = served(
            &router,
            row.case,
            "RebootDBInstance",
            &[("DBInstanceIdentifier", row.identifier)],
        )
        .await;
        let during_outage = element(&rebooted, "DBInstanceStatus");
        assert_eq!(
            during_outage, REBOOTING,
            "case {:?}: expected the reboot of {:?} to be answered in {REBOOTING:?}, got \
             {during_outage:?} in {rebooted}",
            row.case, row.identifier
        );
        every_report_states_one_of(&router, row, &arn, &[REBOOTING, STATUS_AVAILABLE]).await;

        // And the instance comes back up on the clock, with nothing but reports.
        await_available_instance(&router, row.case, row.identifier).await;
        every_report_states_one_of(&router, row, &arn, &[STATUS_AVAILABLE]).await;
    }
}

#[tokio::test]
async fn a_graph_cluster_member_converges_while_only_the_region_report_is_read() {
    // The promotion is owed by the CLOCK, not by a report that names the instance: a client
    // that never addresses the writer at all — reading only the Region's whole report — sees
    // it carry a state throughout and reach the terminal one just the same.
    let row = &STATE_CASES[0];
    let case = "only the Region's whole report is ever read";
    let router = build_router();
    create_cluster(&router, row).await;
    let created = create_instance(&router, row).await;
    let arn = element(&created, "DBInstanceArn");

    let deadline = Instant::now() + DEADLINE;
    loop {
        let state = reported_state(&router, row, ReportBy::Region, &arn)
            .await
            .expect("the Region's report is addressed for every row");
        if state == STATUS_AVAILABLE {
            return;
        }
        assert_eq!(
            state, CREATING,
            "case {case:?}: expected {:?} to be either {CREATING:?} or {STATUS_AVAILABLE:?} \
             while it provisions, got {state:?}",
            row.identifier
        );
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected {:?} to reach {STATUS_AVAILABLE:?} under the Region's \
             report alone, last stated {state:?}",
            row.identifier
        );
        tokio::time::sleep(LOOK).await;
    }
}
