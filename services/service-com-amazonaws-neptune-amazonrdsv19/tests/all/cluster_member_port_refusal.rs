// SPDX-License-Identifier: CC0-1.0

//! What `CreateDBInstance` answers a request that configures an endpoint PORT on an instance
//! that will be a MEMBER of a DB cluster.
//!
//! The rule under test: the endpoint port of this engine belongs to the DB CLUSTER and not to
//! the instances in it — `CreateDBClusterMessage$Port` is "the port number on which the
//! instances in the DB cluster accept connections", while `CreateDBInstanceMessage$Port` is
//! "Not applicable. The port is managed by the DB cluster" — and every DB instance of this
//! engine is a member of one, because its create requires a `DBClusterIdentifier`. So a
//! create that also carries `Port` configures a setting it does not own and is REFUSED, with
//! HTTP 400 and the Query API's `InvalidParameterCombination`, before anything is stored. The
//! refusal is about OWNERSHIP, not about disagreement: it holds whatever the port value is,
//! the port the cluster is already on and the engine's published default included.
//!
//! The rows span what the rule generalises over: the port the member's create asks for (a
//! port the cluster is not on, the port it IS on, the engine's published default, and each
//! bound of the range the model publishes for an endpoint port) and whether the cluster's own
//! create configured a port at all. Each row also pins that the refusal is ATOMIC — a later
//! `DescribeDBInstances` for the identifier answers `DBInstanceNotFound`, so no member was
//! left behind — and that the SAME create without the member it does not own is served and
//! reports the port its cluster publishes.
//!
//! Every call goes over the awsQuery wire through the harness this test target shares
//! (`crate::db_cluster_lifecycle`).

use service_com_amazonaws_neptune_amazonrdsv19::state::CLUSTER_MEMBER_ENDPOINT_PORT_MESSAGE;

use crate::db_cluster_lifecycle::Neptune;

/// The instance class a member of such a cluster is created with.
const MEMBER_CLASS: &str = "db.t4g.medium";

/// The Query API error code AWS answers members that cannot stand together with.
const REFUSAL_CODE: &str = "InvalidParameterCombination";

/// The awsQuery code a read of a DB instance that does not exist answers with, which is what
/// an atomic refusal leaves behind. Source: `DBInstanceNotFoundFault`'s `awsQueryError` code.
const NOT_FOUND_CODE: &str = "DBInstanceNotFound";

/// One row of the refused-member table: the port the CLUSTER's create configures (`None` when
/// it names none) and the port the MEMBER's create carries, which it does not own.
struct MemberPortCase {
    case: &'static str,
    cluster_port: Option<&'static str>,
    member_port: &'static str,
}

/// The rows span the port the member asks for and the port its cluster is on.
///
/// The bounds are the ones the model publishes for an endpoint port at all
/// (`ModifyDBClusterMessage$Port` — "Value must be 1150-65535"); the default is the one
/// `CreateDBClusterMessage$Port` publishes ("Default: 8182").
const MEMBER_PORT_CASES: &[MemberPortCase] = &[
    MemberPortCase {
        case: "a port the cluster is not on",
        cluster_port: Some("8184"),
        member_port: "8190",
    },
    MemberPortCase {
        case: "the very port the cluster is already on",
        cluster_port: Some("8184"),
        member_port: "8184",
    },
    MemberPortCase {
        case: "the engine's published default, asked for explicitly",
        cluster_port: None,
        member_port: "8182",
    },
    MemberPortCase {
        case: "the lowest port the published range admits",
        cluster_port: Some("9999"),
        member_port: "1150",
    },
    MemberPortCase {
        case: "the highest port the published range admits",
        cluster_port: None,
        member_port: "65535",
    },
];

/// The members a `CreateDBInstance` joining `cluster` carries, plus `port` when the caller
/// names one.
fn member_params<'a>(
    identifier: &'a str,
    cluster: &'a str,
    port: Option<&'a str>,
) -> Vec<(&'a str, &'a str)> {
    let mut params: Vec<(&str, &str)> = vec![
        ("DBInstanceIdentifier", identifier),
        ("DBInstanceClass", MEMBER_CLASS),
        ("Engine", "neptune"),
        ("DBClusterIdentifier", cluster),
    ];
    if let Some(port) = port {
        params.push(("Port", port));
    }
    params
}

#[tokio::test]
async fn a_cluster_member_may_not_configure_an_endpoint_port_of_its_own() {
    for (index, row) in MEMBER_PORT_CASES.iter().enumerate() {
        let neptune = Neptune::new();
        let case = row.case;
        let cluster = format!("member-port-refused-{index}");
        let member = format!("{cluster}-1");

        let mut params: Vec<(&str, &str)> = vec![
            ("DBClusterIdentifier", cluster.as_str()),
            ("Engine", "neptune"),
        ];
        if let Some(port) = row.cluster_port {
            params.push(("Port", port));
        }
        let created_cluster = neptune.call("CreateDBCluster", &params).await;
        assert_eq!(
            created_cluster.status, 200,
            "case {case:?}: CreateDBCluster must succeed, got {} with body {}",
            created_cluster.status, created_cluster.body
        );
        // The port the cluster PUBLISHES is the one its members are reached at, whatever
        // either create asked for, so the served create below is held to this value.
        let cluster_port =
            created_cluster.field(&["CreateDBClusterResult", "DBCluster", "Port"]);

        let refused = neptune
            .call(
                "CreateDBInstance",
                &member_params(&member, &cluster, Some(row.member_port)),
            )
            .await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: expected HTTP 400 for a member naming port {}, got {} with body {}",
            row.member_port, refused.status, refused.body
        );
        assert_eq!(
            refused.error_code(),
            REFUSAL_CODE,
            "case {case:?}: expected error code {REFUSAL_CODE:?}, got {:?} in {}",
            refused.error_code(),
            refused.body
        );
        assert_eq!(
            refused.error_message(),
            CLUSTER_MEMBER_ENDPOINT_PORT_MESSAGE,
            "case {case:?}: expected the refusal {CLUSTER_MEMBER_ENDPOINT_PORT_MESSAGE:?}, got \
             {:?}",
            refused.error_message()
        );
        // The sentence is fixed text: nothing of the request is interpolated into it.
        for named in [cluster.as_str(), member.as_str(), row.member_port] {
            assert!(
                !refused.error_message().contains(named),
                "case {case:?}: the refusal must not carry {named:?}, got {:?}",
                refused.error_message()
            );
        }

        // ATOMIC: the refusal stored nothing, so the identifier resolves to no instance.
        let read = neptune
            .call(
                "DescribeDBInstances",
                &[("DBInstanceIdentifier", member.as_str())],
            )
            .await;
        assert_eq!(
            (read.status, read.error_code().as_str()),
            (404, NOT_FOUND_CODE),
            "case {case:?}: expected 404 {NOT_FOUND_CODE} for the instance the refusal did not \
             create, got {} with body {}",
            read.status,
            read.body
        );

        // The same create WITHOUT the member it does not own is served, and the member is
        // reached at the port its cluster publishes.
        let created = neptune
            .call("CreateDBInstance", &member_params(&member, &cluster, None))
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: a member naming no port must be created, got {} with body {}",
            created.status, created.body
        );
        let announced =
            created.field(&["CreateDBInstanceResult", "DBInstance", "Endpoint", "Port"]);
        assert_eq!(
            announced, cluster_port,
            "case {case:?}: expected the member's Endpoint.Port to be its cluster's \
             {cluster_port:?}, got {announced:?}"
        );
    }
}
