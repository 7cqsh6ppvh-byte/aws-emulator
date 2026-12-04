// SPDX-License-Identifier: CC0-1.0

//! The SPAN a DB cluster created as a READ REPLICA owes the clock, and the promotion flow a
//! client drives with a poll loop on top of it.
//!
//! RULE: a resource this service provisions FROM another resource that is already there
//! becomes ready one span after THAT resource became ready, not one span after the call — one
//! span per DEPENDENCY LEVEL (`crate::state::provisioning_to`). `CreateDBCluster`'s
//! `ReplicationSourceIdentifier` is "the Amazon Resource Name (ARN) of the source DB instance
//! or DB cluster if this DB cluster is created as a read replica", so a cluster created as one
//! is provisioned from that record exactly as a cluster MEMBER is provisioned from the cluster
//! it joins, a custom endpoint from the cluster it is associated with, a snapshot copy from
//! the snapshot it copies and every restore from the record it restores. The create still
//! answers the transient `creating` status, and a replica created back to back with a source
//! that is still coming up is still coming up itself; what it does not do is cost a client
//! that has already polled the source to `available` a whole poll interval of its own.
//!
//! The table spans what the rule generalises over: both kinds of source the member accepts (a
//! DB cluster and a DB instance), two Aurora engines, and the forms a reference to a source
//! may be written in ("this parameter isn't case-sensitive", and the ARN form every member
//! that names one accepts).
//!
//! The flow at the end is the one a client drives end to end — primary cluster, its writer
//! member, a secondary cluster created from the primary, the promotion of that secondary — with
//! every stage waited out by polling a REPORTING operation and nothing else, so only a
//! transition this service's clock owes can end a loop.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper this
//! test target has, as a real awsQuery form POST.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_cluster_subject_operations::{cluster_arn, create_available_cluster};
use crate::db_clusters::describe_one;
use crate::db_instances::{
    call, emulator, expect_error, expect_ok, optional_text, text, texts, wait_for_settle, REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// What a read replica cluster is provisioned FROM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// Another DB cluster of the same region.
    Cluster,
    /// A DB instance of the same region.
    Instance,
}

/// The reference as the request writes it: the identifier itself.
fn as_written(identifier: &str) -> String {
    identifier.to_string()
}

/// The same identifier upper-cased — "this parameter isn't case-sensitive".
fn upper_cased(identifier: &str) -> String {
    identifier.to_ascii_uppercase()
}

/// The source's ARN, the other form every member that names a DB cluster accepts.
fn arn_form(identifier: &str) -> String {
    cluster_arn(identifier)
}

/// One row: the source a replica is provisioned from, and how the request names it.
struct Row {
    case: &'static str,
    source: Source,
    engine: &'static str,
    source_identifier: &'static str,
    replica: &'static str,
    names_source_by: fn(&str) -> String,
}

/// The class the rule generalises over.
const ROWS: &[Row] = &[
    Row {
        case: "a replica of a DB cluster, named by identifier",
        source: Source::Cluster,
        engine: "aurora-mysql",
        source_identifier: "emu-span-cluster-source",
        replica: "emu-span-cluster-replica",
        names_source_by: as_written,
    },
    Row {
        case: "a replica of a DB cluster on another engine, named by the source's ARN",
        source: Source::Cluster,
        engine: "aurora-postgresql",
        source_identifier: "emu-span-pg-source",
        replica: "emu-span-pg-replica",
        names_source_by: arn_form,
    },
    Row {
        case: "a replica of a DB instance, named by an upper-cased identifier",
        source: Source::Instance,
        engine: "aurora-mysql",
        source_identifier: "emu-span-instance-source",
        replica: "emu-span-instance-replica",
        names_source_by: upper_cased,
    },
];

/// `CreateDBCluster` for a read replica of `source`, with no wait of any kind.
async fn create_replica(
    router: &MultiServiceRouter,
    identifier: &str,
    engine: &str,
    source: &str,
) -> (u16, String) {
    call(
        router,
        "CreateDBCluster",
        &[
            ("DBClusterIdentifier", identifier),
            ("Engine", engine),
            ("ReplicationSourceIdentifier", source),
        ],
    )
    .await
}

/// Stand up the source of one row and leave it settled for a span, answering the ARN the
/// replica reports for it.
///
/// Both helpers wait out the span the create owes ONCE; the extra wait here is what makes the
/// source's own ready instant a span old, which is the state a client that has polled its
/// source to `available` and then creates the derivative is in.
async fn settled_source(router: &MultiServiceRouter, row: &Row) -> String {
    let arn = match row.source {
        Source::Cluster => {
            create_available_cluster(router, row.source_identifier, row.engine, &[]).await;
            cluster_arn(row.source_identifier)
        }
        Source::Instance => {
            expect_ok(
                row.case,
                call(
                    router,
                    "CreateDBInstance",
                    &[
                        ("DBInstanceIdentifier", row.source_identifier),
                        ("Engine", "mysql"),
                        ("DBInstanceClass", "db.t3.micro"),
                        ("AllocatedStorage", "20"),
                    ],
                )
                .await,
            );
            wait_for_settle();
            format!(
                "arn:aws:rds:{REGION}:{ACCOUNT}:db:{}",
                row.source_identifier
            )
        }
    };
    wait_for_settle();
    arn
}

#[tokio::test]
async fn a_read_replica_cluster_is_ready_one_span_after_its_source_was() {
    let router = emulator();

    for row in ROWS {
        let case = row.case;
        let source_arn = settled_source(&router, row).await;
        let named = (row.names_source_by)(row.source_identifier);

        // The create itself answers the transient status, as every create of this service
        // does: the cluster is accepted and reported `creating`.
        let created = expect_ok(
            case,
            create_replica(&router, row.replica, row.engine, &named).await,
        );
        let status = text(&created, "Status");
        assert_eq!(
            status, "creating",
            "case {case:?}: expected the accepted create to report the transient status, got \
             {status:?} in {created}"
        );

        // And the FIRST read of it — no sleep, no second call — reports it ready: the span it
        // owed ran from the instant its source became ready, which is already a span ago, so
        // the replica charges no span of its own on top of it.
        let replica = describe_one(&router, case, row.replica).await;
        let status = text(&replica, "Status");
        assert_eq!(
            status, "available",
            "case {case:?}: expected the replica of a settled source to be ready at the first \
             read, got {status:?} in {replica}"
        );
        assert_eq!(
            optional_text(&replica, "ReplicationSourceIdentifier").as_deref(),
            Some(source_arn.as_str()),
            "case {case:?}: expected the replica to name the source it replicates from, got \
             {replica}"
        );
    }
}

#[tokio::test]
async fn a_read_replica_of_a_source_that_is_still_coming_up_is_still_coming_up() {
    let router = emulator();
    const CASE: &str = "a replica of a cluster that is still being created";

    // The source is created and NOT waited for, so it is still coming up itself.
    expect_ok(
        CASE,
        call(
            &router,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", "emu-span-coming-source"),
                ("Engine", "aurora-mysql"),
            ],
        )
        .await,
    );
    expect_ok(
        CASE,
        create_replica(
            &router,
            "emu-span-coming-replica",
            "aurora-mysql",
            "emu-span-coming-source",
        )
        .await,
    );

    // A replica is ready one span after its SOURCE is, so a replica of a source that is not
    // ready yet is not ready either: the read inside that span reports the transient status,
    // which is also the state the operations that need a cluster that is up refuse.
    let replica = describe_one(&router, CASE, "emu-span-coming-replica").await;
    let status = text(&replica, "Status");
    assert_eq!(
        status, "creating",
        "case {CASE:?}: expected the replica of a source that is still coming up to be coming \
         up too, got {status:?} in {replica}"
    );

    // And it reaches `available` on its own, with nothing but reads of it.
    poll_until(
        CASE,
        "the replica reaching available",
        || call(&router, "DescribeDBClusters", &[("DBClusterIdentifier", "emu-span-coming-replica")]),
        |status, body| status == 200 && body.contains("<Status>available</Status>"),
    )
    .await;
}

/// The sentence Amazon RDS answers a promotion of a cluster that is no read replica with.
const NOT_A_READ_REPLICA: &str = "You cannot promote a DB cluster that is not a read replica.";

#[tokio::test]
async fn the_promotion_flow_of_a_secondary_cluster_settles_on_the_clock() {
    let router = emulator();
    const CASE: &str = "an aurora-mysql primary, its writer, a secondary and its promotion";
    const PRIMARY: &str = "emu-flow-primary";
    const WRITER: &str = "emu-flow-writer";
    const SECONDARY: &str = "emu-flow-secondary";

    // The primary cluster, provisioned from nothing, polled to `available`.
    expect_ok(
        CASE,
        call(
            &router,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", PRIMARY),
                ("Engine", "aurora-mysql"),
            ],
        )
        .await,
    );
    poll_until(
        CASE,
        "the primary cluster reaching available",
        || call(&router, "DescribeDBClusters", &[("DBClusterIdentifier", PRIMARY)]),
        |status, body| status == 200 && body.contains("<Status>available</Status>"),
    )
    .await;

    // A cluster that replicates nothing is in no state this promotion can be performed in.
    let refused = expect_error(
        CASE,
        call(
            &router,
            "PromoteReadReplicaDBCluster",
            &[("DBClusterIdentifier", PRIMARY)],
        )
        .await,
        400,
        "InvalidDBClusterStateFault",
    );
    let message = text(&refused, "Message");
    assert_eq!(
        message, NOT_A_READ_REPLICA,
        "case {CASE:?}: expected the message {NOT_A_READ_REPLICA:?}, got {message:?}"
    );

    // Its writer member, provisioned from the cluster it joins.
    expect_ok(
        CASE,
        call(
            &router,
            "CreateDBInstance",
            &[
                ("DBInstanceIdentifier", WRITER),
                ("DBClusterIdentifier", PRIMARY),
                ("Engine", "aurora-mysql"),
                ("DBInstanceClass", "db.r5.large"),
            ],
        )
        .await,
    );
    poll_until(
        CASE,
        "the writer member reaching available",
        || call(&router, "DescribeDBInstances", &[("DBInstanceIdentifier", WRITER)]),
        |status, body| status == 200 && body.contains("<DBInstanceStatus>available</DBInstanceStatus>"),
    )
    .await;

    // The secondary cluster, provisioned from the primary by its ARN.
    expect_ok(
        CASE,
        create_replica(&router, SECONDARY, "aurora-mysql", &cluster_arn(PRIMARY)).await,
    );
    poll_until(
        CASE,
        "the secondary cluster reaching available",
        || call(&router, "DescribeDBClusters", &[("DBClusterIdentifier", SECONDARY)]),
        |status, body| status == 200 && body.contains("<Status>available</Status>"),
    )
    .await;
    let secondary = describe_one(&router, CASE, SECONDARY).await;
    assert_eq!(
        optional_text(&secondary, "ReplicationSourceIdentifier").as_deref(),
        Some(cluster_arn(PRIMARY).as_str()),
        "case {CASE:?}: expected the secondary to report the source it replicates, got \
         {secondary}"
    );
    let primary = describe_one(&router, CASE, PRIMARY).await;
    let replicas = texts(&primary, "ReadReplicaIdentifier");
    assert!(
        replicas.iter().any(|named| named == SECONDARY),
        "case {CASE:?}: expected the primary to report its read replica, got {replicas:?}"
    );

    // The promotion ENDS the replication: the cluster reports the transient status at once and
    // reaches `available` as a standalone cluster on the clock.
    let promoted = expect_ok(
        CASE,
        call(
            &router,
            "PromoteReadReplicaDBCluster",
            &[("DBClusterIdentifier", SECONDARY)],
        )
        .await,
    );
    let status = text(&promoted, "Status");
    assert_eq!(
        status, "promoting",
        "case {CASE:?}: expected the accepted promotion to report the transient status, got \
         {status:?} in {promoted}"
    );
    poll_until(
        CASE,
        "the promoted cluster reaching available as a standalone cluster",
        || call(&router, "DescribeDBClusters", &[("DBClusterIdentifier", SECONDARY)]),
        |status, body| {
            status == 200
                && body.contains("<Status>available</Status>")
                && !body.contains("<ReplicationSourceIdentifier>")
        },
    )
    .await;
    let standalone = describe_one(&router, CASE, SECONDARY).await;
    assert_eq!(
        optional_text(&standalone, "ReplicationSourceIdentifier"),
        None,
        "case {CASE:?}: expected the promoted cluster to replicate from nothing, got \
         {standalone}"
    );
    let primary = describe_one(&router, CASE, PRIMARY).await;
    let replicas = texts(&primary, "ReadReplicaIdentifier");
    assert!(
        !replicas.iter().any(|named| named == SECONDARY),
        "case {CASE:?}: expected the primary to stop reporting the promoted cluster, got \
         {replicas:?}"
    );
}
