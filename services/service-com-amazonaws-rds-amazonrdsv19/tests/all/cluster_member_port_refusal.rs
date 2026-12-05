// SPDX-License-Identifier: CC0-1.0

//! What `CreateDBInstance` answers a request that configures an endpoint PORT on an instance
//! that will be a MEMBER of a DB cluster.
//!
//! The rule under test: the endpoint port of a cluster engine belongs to the DB CLUSTER and
//! not to the instances in it — `CreateDBCluster$Port` is "the port number on which the
//! instances in the DB cluster accept connections", while the instance-level `Port` "doesn't
//! apply" to such a member because "the port number is managed by the cluster" — so a
//! `CreateDBInstance` that names a `DBClusterIdentifier` and also carries `Port` names a
//! setting it does not own and is REFUSED, with HTTP 400 and the Query API's
//! `InvalidParameterCombination`, before anything is stored. The refusal is about OWNERSHIP,
//! not about disagreement: it holds whatever the port value is, including the port the
//! cluster is already on and the engine's own published default.
//!
//! The rows span what the rule generalises over: the port the member's create asks for (a
//! port the cluster is not on, the port it IS on, the graph engine's published default, and
//! each published bound of the range an endpoint port may fall in), the cluster engine (the
//! graph engine and both Aurora engine families this front door serves), and whether the
//! cluster's own create configured a port at all. Each row also pins that the refusal is
//! ATOMIC — a later `DescribeDBInstances` for the identifier answers the not-found fault, so
//! no member was left behind — and that the SAME create without the member it does not own is
//! served and reports the port its cluster publishes.
//!
//! Every call goes over the awsQuery wire through the harness this test target shares
//! (`crate::db_instances`).

use service_com_amazonaws_rds_amazonrdsv19::state::PORT_RANGE;
use smithy_server_runtime::MultiServiceRouter;

use crate::db_clusters::the_cluster;
use crate::db_instance_engine_endpoint::endpoint_of;
use crate::db_instances::{call, emulator, expect_error, expect_ok, text, the_instance};

/// The instance class the orderable-options report offers for a member of such a cluster.
const MEMBER_CLASS: &str = "db.r5.large";

/// The Query API error code AWS answers members that cannot stand together with.
const REFUSAL_CODE: &str = "InvalidParameterCombination";

/// The whole sentence such a request is refused with: fixed text, with nothing of the
/// request or the store in it — neither the cluster, nor the instance, nor the port asked
/// for.
const REFUSAL_MESSAGE: &str = "The requested DB Instance will be a member of a DB Cluster. \
                               Set database endpoint port number for the DB Cluster.";

/// The awsQuery code a read of a DB instance that does not exist answers with, which is what
/// an atomic refusal leaves behind.
const NOT_FOUND_CODE: &str = "DBInstanceNotFound";

/// The port the graph engine's instances accept connections on when no create names one.
/// Source: `com.amazonaws.neptune#CreateDBClusterMessage$Port` — "Default: 8182".
const GRAPH_ENGINE_DEFAULT_PORT: i32 = 8182;

/// One row of the refused-member table.
struct MemberPortCase {
    case: &'static str,
    /// The cluster engine the member joins.
    engine: &'static str,
    /// The `Port` the CLUSTER's own create configures, or `None` when it names none.
    cluster_port: Option<i32>,
    /// The `Port` the MEMBER's create carries, which it does not own.
    member_port: i32,
    /// Whether a member of this cluster is reached at the port the CLUSTER publishes.
    ///
    /// It is for an engine whose data plane this emulator answers as an AWS API at its own
    /// endpoint: the cluster and every member of it are reached at that one address. An
    /// engine whose NATIVE wire this emulator speaks gets a listener of its own opened for
    /// each member, and the member publishes that listener's address instead
    /// (`db_cluster_engine_endpoint.rs` owns that rule), so such a row is held only to
    /// reporting one port across its reads.
    member_takes_the_clusters_port: bool,
}

/// `CreateDBCluster` for one row, answered as its `<DBCluster>` envelope.
async fn create_cluster(
    router: &MultiServiceRouter,
    row: &MemberPortCase,
    identifier: &str,
) -> String {
    let mut params: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", identifier.to_string()),
        ("Engine", row.engine.to_string()),
    ];
    if let Some(port) = row.cluster_port {
        params.push(("Port", port.to_string()));
    }
    let body = expect_ok(row.case, call(router, "CreateDBCluster", &params).await);
    the_cluster(row.case, &body)
}

/// `CreateDBInstance` joining `cluster`, carrying `port` when the caller names one.
async fn create_member(
    router: &MultiServiceRouter,
    row: &MemberPortCase,
    identifier: &str,
    cluster: &str,
    port: Option<i32>,
) -> (u16, String) {
    let mut params: Vec<(&str, String)> = vec![
        ("DBInstanceIdentifier", identifier.to_string()),
        ("Engine", row.engine.to_string()),
        ("DBInstanceClass", MEMBER_CLASS.to_string()),
        ("DBClusterIdentifier", cluster.to_string()),
    ];
    if let Some(port) = port {
        params.push(("Port", port.to_string()));
    }
    call(router, "CreateDBInstance", &params).await
}

#[tokio::test]
async fn a_cluster_member_may_not_configure_an_endpoint_port_of_its_own() {
    let router = emulator();
    // The bounds come from the range an endpoint port may fall in ("Valid Values:
    // 1150-65535", `PORT_RANGE`), so the table cannot drift from the published range.
    let floor = *PORT_RANGE.start();
    let ceiling = *PORT_RANGE.end();
    let rows = [
        MemberPortCase {
            case: "a port the graph cluster is not on",
            engine: "neptune",
            cluster_port: Some(GRAPH_ENGINE_DEFAULT_PORT + 1),
            member_port: GRAPH_ENGINE_DEFAULT_PORT + 8,
            member_takes_the_clusters_port: true,
        },
        MemberPortCase {
            case: "the very port the graph cluster is already on",
            engine: "neptune",
            cluster_port: Some(GRAPH_ENGINE_DEFAULT_PORT + 1),
            member_port: GRAPH_ENGINE_DEFAULT_PORT + 1,
            member_takes_the_clusters_port: true,
        },
        MemberPortCase {
            case: "the graph engine's published default, asked for explicitly",
            engine: "neptune",
            cluster_port: None,
            member_port: GRAPH_ENGINE_DEFAULT_PORT,
            member_takes_the_clusters_port: true,
        },
        MemberPortCase {
            case: "the floor of the published range, on an Aurora MySQL cluster",
            engine: "aurora-mysql",
            cluster_port: None,
            member_port: floor,
            member_takes_the_clusters_port: false,
        },
        MemberPortCase {
            case: "the ceiling of the published range, on an Aurora PostgreSQL cluster",
            engine: "aurora-postgresql",
            cluster_port: Some(floor + 1),
            member_port: ceiling,
            member_takes_the_clusters_port: false,
        },
    ];

    for (index, row) in rows.iter().enumerate() {
        let case = row.case;
        let cluster = format!("emu-member-port-refused-cluster-{index}");
        let member = format!("emu-member-port-refused-{index}");
        let created_cluster = create_cluster(&router, row, &cluster).await;
        // The port the cluster PUBLISHES is the one its members are reached at, whatever
        // either create asked for, so the positive control below reads it off the cluster.
        let cluster_port = text(&created_cluster, "Port");

        let refused = create_member(&router, row, &member, &cluster, Some(row.member_port)).await;
        let body = expect_error(case, refused, 400, REFUSAL_CODE);
        let message = text(&body, "Message");
        assert_eq!(
            message, REFUSAL_MESSAGE,
            "case {case:?}: expected the refusal {REFUSAL_MESSAGE:?}, got {message:?} in {body}"
        );

        // ATOMIC: the refusal stored nothing, so the identifier resolves to no instance.
        expect_error(
            case,
            call(
                &router,
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", member.as_str())],
            )
            .await,
            404,
            NOT_FOUND_CODE,
        );

        // The same create WITHOUT the member it does not own is served, and the member is
        // reached at ONE address: the port its cluster publishes where this emulator answers
        // the whole cluster's plane at its own endpoint, and the port of the listener opened
        // for the member otherwise — the same value on the create and on the read back, since
        // the address is persisted on the record.
        let created = the_instance(
            case,
            &expect_ok(
                case,
                create_member(&router, row, &member, &cluster, None).await,
            ),
        );
        let (address, port) = endpoint_of(&created);
        if row.member_takes_the_clusters_port {
            assert_eq!(
                port.to_string(),
                cluster_port,
                "case {case:?}: expected the member's Endpoint.Port to be its cluster's \
                 {cluster_port:?}, got {port} beside address {address:?}"
            );
        }
        let read_back = the_instance(
            case,
            &expect_ok(
                case,
                call(
                    &router,
                    "DescribeDBInstances",
                    &[("DBInstanceIdentifier", member.as_str())],
                )
                .await,
            ),
        );
        assert_eq!(
            endpoint_of(&read_back),
            (address.clone(), port),
            "case {case:?}: the read must report the endpoint the create published, \
             {address:?}:{port}"
        );
    }
}

#[tokio::test]
async fn an_instance_that_joins_no_cluster_still_takes_a_port_of_its_own() {
    // The other side of the rule: what cannot carry a port is an instance that JOINS a
    // cluster. An instance created on its own owns its endpoint port, so the very member the
    // rows above are refused for is SERVED here — the refusal is about the combination, not
    // about `Port` itself.
    //
    // What such an instance PUBLISHES is not asserted here: this emulator opens a listener of
    // its own for an engine whose native wire it speaks and publishes that listener's address
    // (`db_instance_engine_endpoint.rs` owns that rule). The rows span the engine and the port
    // the create configures, including each published bound of the range one may fall in.
    let router = emulator();
    let cases = [
        ("the engine's own default, asked for explicitly", "mysql", 3306),
        ("a port of the caller's choosing", "postgres", 5544),
        ("the floor of the published range", "postgres", *PORT_RANGE.start()),
        ("the ceiling of the published range", "mysql", *PORT_RANGE.end()),
    ];

    for (index, (case, engine, port)) in cases.into_iter().enumerate() {
        let identifier = format!("emu-standalone-port-{index}");
        let created = the_instance(
            case,
            &expect_ok(
                case,
                call(
                    &router,
                    "CreateDBInstance",
                    &[
                        ("DBInstanceIdentifier", identifier.clone()),
                        ("Engine", engine.to_string()),
                        ("DBInstanceClass", "db.t3.micro".to_string()),
                        ("AllocatedStorage", "20".to_string()),
                        ("Port", port.to_string()),
                    ],
                )
                .await,
            ),
        );
        assert_eq!(
            text(&created, "DBInstanceIdentifier"),
            identifier,
            "case {case:?}: the create must answer with the instance it created"
        );
        // And it belongs to no cluster, which is what makes the port its own.
        let (address, published) = endpoint_of(&created);
        assert!(
            published > 0 && !address.is_empty(),
            "case {case:?}: expected a standalone instance to publish an endpoint, got \
             {address:?}:{published}"
        );
    }
}
