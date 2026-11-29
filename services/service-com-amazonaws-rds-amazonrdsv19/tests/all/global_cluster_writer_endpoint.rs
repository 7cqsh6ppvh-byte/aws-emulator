// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the writer endpoint an Aurora GLOBAL database publishes.
//!
//! Every call goes over the wire through `db_instances::emulator`, the one mounting helper
//! this test target has, as a real awsQuery form POST carrying the SigV4 credential scope
//! the router keys on. The assertions read the XML the emulator answers with, so a handler
//! that computed nothing could not pass them.
//!
//! The rule under test: an endpoint member a client dials names a host this emulator
//! ANSWERS on. `GlobalCluster$Endpoint` is "the writer endpoint for the new global database
//! cluster. This endpoint always points to the writer DB instance in the current primary
//! cluster", so a global database publishes the address its CURRENT primary member cluster
//! publishes for its own writer — and, while it holds no primary cluster to lead a client
//! to, the address this emulator itself was reached at, since the global database is a
//! resource of this process. Never a `*.global.rds.amazonaws.com` name, which resolves to
//! nothing here. It holds for every operation that answers with a `GlobalCluster`: the
//! create, the read, the modify, a promotion that moves the primary, and a detach that takes
//! it away.
//!
//! The rows below span what the rule generalises over: both engines a global database runs
//! on, both create paths (created empty and joined by its members, and created AROUND the
//! cluster it adopts as its primary), the member count (none, one, two), the Region a member
//! sits in, which member is the primary, and the address the client is talking to (an address
//! of this emulator's own, reached by loopback name, and this service's own AWS host, where
//! this emulator has no address of its own to publish).
//!
//! Every member cluster this emulator serves a plane for is reached at the one host it binds
//! its listeners on, so the assertions read the address out of the PRIMARY's own
//! `DescribeDBClusters` record and compare the global database's endpoint with it, rather
//! than expecting two members' addresses to be different strings.

use smithy_server_runtime::MultiServiceRouter;

use crate::db_instances::{
    call, call_addressed_to, emulator, expect_ok, optional_text, text, texts, AWS_ENDPOINT,
    REGION,
};
use crate::lifecycle_poll_loops::poll_until;

/// A second region, so a global database's members can sit in different Regions — "a single
/// database that spans multiple Amazon Web Services Regions" — and the endpoint rule is
/// exercised across one.
const OTHER_REGION: &str = "eu-west-1";

/// The canonical account id every generated emulator presents.
const ACCOUNT: &str = "000000000000";

/// The ARN of the DB cluster `identifier` in `region`, which is how a promotion and a detach
/// name a member that lives in another Region than the call was signed for.
fn cluster_arn(region: &str, identifier: &str) -> String {
    format!("arn:aws:rds:{region}:{ACCOUNT}:cluster:{identifier}")
}

/// One row of the endpoint table.
struct EndpointCase {
    case: &'static str,
    engine: &'static str,
    /// The endpoint the client is configured with, which is the address this emulator was
    /// reached at.
    endpoint: &'static str,
    /// What a global database created through that endpoint publishes while it holds no
    /// primary cluster: the host of [`EndpointCase::endpoint`], and `None` where that
    /// address is no address of this emulator's own.
    endpoint_with_no_primary: Option<&'static str>,
    /// The `GlobalClusterIdentifier` the row creates.
    global: &'static str,
    /// The primary member cluster's identifier.
    primary: &'static str,
    /// The secondary member cluster's identifier, and the Region it is created in.
    secondary: (&'static str, &'static str),
    /// Whether the global database is created AROUND the primary
    /// (`CreateGlobalCluster$SourceDBClusterIdentifier`) rather than created empty and
    /// joined by the cluster's own `CreateDBCluster$GlobalClusterIdentifier`.
    adopts_primary: bool,
}

/// The global databases the rule is read over.
const ENDPOINT_CASES: &[EndpointCase] = &[
    EndpointCase {
        case: "aurora-mysql, created empty at this emulator's own address and joined by its \
               members",
        engine: "aurora-mysql",
        endpoint: "https://localhost:41509/",
        endpoint_with_no_primary: Some("localhost"),
        global: "emu-gwe-mysql",
        primary: "emu-gwe-mysql-primary",
        secondary: ("emu-gwe-mysql-secondary", OTHER_REGION),
        adopts_primary: false,
    },
    EndpointCase {
        case: "aurora-postgresql, created around the cluster it adopts, through this \
               service's own AWS host",
        engine: "aurora-postgresql",
        endpoint: AWS_ENDPOINT,
        endpoint_with_no_primary: None,
        global: "emu-gwe-pg",
        primary: "emu-gwe-pg-primary",
        secondary: ("emu-gwe-pg-secondary", REGION),
        adopts_primary: true,
    },
];

/// One call of a row, ADDRESSED to the endpoint that row's client is configured with and
/// signed for `region`.
async fn call_row(
    router: &MultiServiceRouter,
    row: &EndpointCase,
    region: &str,
    action: &str,
    params: &[(&str, String)],
) -> String {
    expect_ok(
        row.case,
        call_addressed_to(router, row.endpoint, region, action, params).await,
    )
}

/// `CreateDBCluster` in `region`, joining the global database `global` when one is named.
async fn create_cluster(
    router: &MultiServiceRouter,
    row: &EndpointCase,
    region: &str,
    identifier: &str,
    global: Option<&str>,
) -> String {
    let mut params: Vec<(&str, String)> = vec![
        ("DBClusterIdentifier", identifier.to_string()),
        ("Engine", row.engine.to_string()),
    ];
    if let Some(global) = global {
        params.push(("GlobalClusterIdentifier", global.to_string()));
    }
    call_row(router, row, region, "CreateDBCluster", &params).await
}

/// The `Endpoint` a DB cluster of `region` publishes, read back through
/// `DescribeDBClusters`: the address a client dials the cluster's writer at.
async fn cluster_endpoint(
    router: &MultiServiceRouter,
    row: &EndpointCase,
    region: &str,
    identifier: &str,
) -> Option<String> {
    let body = call_row(
        router,
        row,
        region,
        "DescribeDBClusters",
        &[("DBClusterIdentifier", identifier.to_string())],
    )
    .await;
    optional_text(&body, "Endpoint")
}

/// The global database of `row`, read back through `DescribeGlobalClusters`.
async fn described_global(router: &MultiServiceRouter, row: &EndpointCase) -> String {
    call_row(
        router,
        row,
        REGION,
        "DescribeGlobalClusters",
        &[("GlobalClusterIdentifier", row.global.to_string())],
    )
    .await
}

/// `RemoveFromGlobalCluster`, detaching the member `db_cluster` names.
async fn detach(router: &MultiServiceRouter, row: &EndpointCase, db_cluster: &str) -> String {
    call_row(
        router,
        row,
        REGION,
        "RemoveFromGlobalCluster",
        &[
            ("GlobalClusterIdentifier", row.global.to_string()),
            ("DbClusterIdentifier", db_cluster.to_string()),
        ],
    )
    .await
}

/// Assert that the writer endpoint `envelope` publishes is the address of the global
/// database's CURRENT primary member cluster — the first member it reports, the one
/// `GlobalClusterMember$IsWriter` marks — read from that cluster's own `DescribeDBClusters`
/// record, and that a global database reporting no member publishes the address this
/// emulator was reached at instead.
///
/// The whole rule in one reading, so every checkpoint below asserts it against the state the
/// emulator really holds rather than against a name this suite composed.
async fn assert_points_at_its_primary(
    router: &MultiServiceRouter,
    row: &EndpointCase,
    what: &str,
    envelope: &str,
) {
    let case = row.case;
    let endpoint = optional_text(envelope, "Endpoint");
    // The members are read as the two columns the envelope reports them in, in document
    // order: a describe wraps each global cluster in an element of the member name as well,
    // so the subtree of ONE member is not addressable by name here.
    let member_arns = texts(envelope, "DBClusterArn");
    let writers = texts(envelope, "IsWriter");
    let Some(primary) = member_arns.first() else {
        assert_eq!(
            endpoint.as_deref(),
            row.endpoint_with_no_primary,
            "case {case:?}: {what}: a global database with no primary cluster publishes the \
             address this emulator was reached at, got {envelope}"
        );
        return;
    };
    assert_eq!(
        writers.first().map(String::as_str),
        Some("true"),
        "case {case:?}: {what}: the first member a global database reports is its primary, \
         got {envelope}"
    );
    // `arn:aws:rds:<region>:<account>:cluster:<identifier>` — the member is held by ARN
    // because a global database spans Regions, so the cluster is read in its own.
    let fields: Vec<&str> = primary.split(':').collect();
    let region = fields.get(3).copied().unwrap_or_default();
    let identifier = fields.last().copied().unwrap_or_default();
    let published = cluster_endpoint(router, row, region, identifier).await;
    assert!(
        published.is_some(),
        "case {case:?}: {what}: the primary cluster {identifier:?} must publish an address \
         of its own, got none"
    );
    assert_eq!(
        endpoint, published,
        "case {case:?}: {what}: expected the address the primary cluster {identifier:?} \
         publishes, got {envelope}"
    );
}

/// RULE: a global database's writer endpoint is the address its primary member cluster
/// publishes, and the address this emulator was reached at while it has no primary — on the
/// create, the read, the modify and the detach alike.
#[tokio::test]
async fn the_writer_endpoint_is_the_address_of_the_primary_member_cluster() {
    for row in ENDPOINT_CASES {
        let case = row.case;
        let router = emulator();
        let primary_arn = cluster_arn(REGION, row.primary);
        let (secondary, secondary_region) = row.secondary;

        let primary_endpoint = if row.adopts_primary {
            // The cluster exists first and the global database adopts it as its primary, so
            // the create's own envelope already points at the writer it adopted.
            let created_cluster = create_cluster(&router, row, REGION, row.primary, None).await;
            let endpoint = text(&created_cluster, "Endpoint");
            let created = call_row(
                &router,
                row,
                REGION,
                "CreateGlobalCluster",
                &[
                    ("GlobalClusterIdentifier", row.global.to_string()),
                    ("SourceDBClusterIdentifier", row.primary.to_string()),
                ],
            )
            .await;
            assert_eq!(
                optional_text(&created, "Endpoint").as_deref(),
                Some(endpoint.as_str()),
                "case {case:?}: the create that adopts a primary must publish that \
                 cluster's address, got {created}"
            );
            endpoint
        } else {
            // "You can create a global database that is initially empty": it holds no
            // primary cluster, so what it publishes is the address this emulator itself was
            // reached at.
            let created = call_row(
                &router,
                row,
                REGION,
                "CreateGlobalCluster",
                &[
                    ("GlobalClusterIdentifier", row.global.to_string()),
                    ("Engine", row.engine.to_string()),
                ],
            )
            .await;
            assert_eq!(
                optional_text(&created, "Endpoint").as_deref(),
                row.endpoint_with_no_primary,
                "case {case:?}: a global database with no primary cluster publishes the \
                 address this emulator was reached at, got {created}"
            );
            let read_back = described_global(&router, row).await;
            assert_eq!(
                optional_text(&read_back, "Endpoint").as_deref(),
                row.endpoint_with_no_primary,
                "case {case:?}: the read of an empty global database publishes that same \
                 address, got {read_back}"
            );
            let joined =
                create_cluster(&router, row, REGION, row.primary, Some(row.global)).await;
            text(&joined, "Endpoint")
        };

        // The endpoint is the PRIMARY's own, as that cluster reports it: the global
        // database's writer endpoint leads to the plane the primary is reached at rather
        // than to a name of its own.
        assert_eq!(
            cluster_endpoint(&router, row, REGION, row.primary).await,
            Some(primary_endpoint.clone()),
            "case {case:?}: expected the primary cluster's own endpoint, got \
             {primary_endpoint:?}"
        );
        let read_back = described_global(&router, row).await;
        assert_eq!(
            optional_text(&read_back, "Endpoint").as_deref(),
            Some(primary_endpoint.as_str()),
            "case {case:?}: the read must publish the primary's address, got {read_back}"
        );
        assert_points_at_its_primary(&router, row, "with one member", &read_back).await;
        // The MUTATION envelope agrees with the read: a caller re-reading its endpoint from
        // the modify's answer gets the same address.
        let modified = call_row(
            &router,
            row,
            REGION,
            "ModifyGlobalCluster",
            &[
                ("GlobalClusterIdentifier", row.global.to_string()),
                ("DeletionProtection", "false".to_string()),
            ],
        )
        .await;
        assert_eq!(
            optional_text(&modified, "Endpoint").as_deref(),
            Some(primary_endpoint.as_str()),
            "case {case:?}: the modify envelope must publish the primary's address, got \
             {modified}"
        );

        // A SECONDARY joining changes nothing: the endpoint points at the writer in the
        // current primary cluster, which is still the first member.
        let joined_secondary =
            create_cluster(&router, row, secondary_region, secondary, Some(row.global)).await;
        let secondary_endpoint = text(&joined_secondary, "Endpoint");
        let with_two = described_global(&router, row).await;
        assert_eq!(
            optional_text(&with_two, "Endpoint").as_deref(),
            Some(primary_endpoint.as_str()),
            "case {case:?}: a secondary joining must not move the writer endpoint, got \
             {with_two}"
        );
        assert!(
            !secondary_endpoint.is_empty(),
            "case {case:?}: the secondary must publish an address of its own, got \
             {joined_secondary}"
        );
        assert_points_at_its_primary(&router, row, "with two members", &with_two).await;

        // The secondary detaches, and the primary is still the writer the endpoint names.
        let detached = detach(&router, row, &cluster_arn(secondary_region, secondary)).await;
        assert_eq!(
            optional_text(&detached, "Endpoint").as_deref(),
            Some(primary_endpoint.as_str()),
            "case {case:?}: detaching a secondary must leave the writer endpoint alone, \
             got {detached}"
        );
        assert_points_at_its_primary(&router, row, "after the detach", &detached).await;
        // The PRIMARY detaches too, which leaves the global database with no writer at all:
        // it publishes the address this emulator was reached at again, exactly as it did
        // before any cluster joined.
        let emptied = detach(&router, row, &primary_arn).await;
        assert_eq!(
            optional_text(&emptied, "Endpoint").as_deref(),
            row.endpoint_with_no_primary,
            "case {case:?}: a global database its last member left has no writer to point \
             at, got {emptied}"
        );
        let read_empty = described_global(&router, row).await;
        assert_points_at_its_primary(&router, row, "after the last detach", &read_empty).await;
    }
}

/// RULE: "this endpoint always points to the writer DB instance in the CURRENT primary
/// cluster" — so a promotion that makes a secondary the primary moves the endpoint with it.
#[tokio::test]
async fn the_writer_endpoint_moves_with_the_primary_a_switchover_promotes() {
    let row = &EndpointCase {
        case: "a switchover between two members",
        engine: "aurora-mysql",
        endpoint: "https://127.0.0.1:9297/",
        endpoint_with_no_primary: Some("127.0.0.1"),
        global: "emu-gwe-switchover",
        primary: "emu-gwe-switchover-primary",
        secondary: ("emu-gwe-switchover-secondary", REGION),
        adopts_primary: false,
    };
    let router = emulator();
    let secondary = row.secondary.0;

    call_row(
        &router,
        row,
        REGION,
        "CreateGlobalCluster",
        &[
            ("GlobalClusterIdentifier", row.global.to_string()),
            ("Engine", row.engine.to_string()),
        ],
    )
    .await;
    let first = create_cluster(&router, row, REGION, row.primary, Some(row.global)).await;
    let second = create_cluster(&router, row, REGION, secondary, Some(row.global)).await;
    let primary_endpoint = text(&first, "Endpoint");
    let secondary_endpoint = text(&second, "Endpoint");

    // A secondary that is not running yet cannot take over the writes, so the promotion
    // waits for the CONDITION the service owes it: the secondary reporting `available`.
    let probe = [("DBClusterIdentifier", secondary)];
    poll_until(
        row.case,
        "the secondary to become available",
        || call(&router, "DescribeDBClusters", &probe),
        |_, body| text(body, "Status") == "available",
    )
    .await;

    let promoted = call_row(
        &router,
        row,
        REGION,
        "SwitchoverGlobalCluster",
        &[
            ("GlobalClusterIdentifier", row.global.to_string()),
            ("TargetDbClusterIdentifier", cluster_arn(REGION, secondary)),
        ],
    )
    .await;
    assert_eq!(
        texts(&promoted, "DBClusterArn").first().map(String::as_str),
        Some(cluster_arn(REGION, secondary).as_str()),
        "the promoted cluster must be the global database's writer, got {promoted}"
    );
    assert_eq!(
        optional_text(&promoted, "Endpoint").as_deref(),
        Some(secondary_endpoint.as_str()),
        "the promotion's answer must publish the address of the cluster it promoted, got \
         {promoted}"
    );
    // The endpoint is read off the member the promotion made the primary, not off the
    // cluster that joined first.
    assert_points_at_its_primary(&router, row, "the promotion", &promoted).await;
    let read_back = described_global(&router, row).await;
    assert_eq!(
        optional_text(&read_back, "Endpoint").as_deref(),
        Some(secondary_endpoint.as_str()),
        "the read after the promotion must publish the new primary's address, got \
         {read_back}"
    );
    assert_points_at_its_primary(&router, row, "the read", &read_back).await;
    assert!(
        !primary_endpoint.is_empty(),
        "the cluster that joined first must publish an address of its own too"
    );
}
