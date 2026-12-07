// SPDX-License-Identifier: CC0-1.0

//! The graph data plane's statistics endpoints follow the DB instance class the CONTROL PLANE
//! gave the cluster's writer.
//!
//! RULE: Amazon Neptune's DFE generates statistics only on hardware that can sustain the
//! work — a cluster whose writer runs a burstable performance DB instance class (the `db.t*`
//! families, whose vCPUs run at a baseline rate and spend CPU credits above it) generates none
//! at all — so every statistics route of such a cluster is refused with HTTP 400
//! `BadRequestException` and the message "Statistics is disabled: " followed by that route,
//! while the cluster goes on serving graph queries. A cluster whose writer runs any other
//! ordered class answers those routes as usual: a read with no generation run behind it is the
//! modelled `StatisticsNotAvailableException`, and a management call is served.
//!
//! The data plane settles no hardware: the class comes from the member a client CREATED. So
//! each row below creates a cluster and its writer through the control plane and then drives
//! the statistics routes at the published endpoint, which is the only way to see the hand-off.
//! A client that reads `StatisticsNotAvailableException` triggers a refresh and retries, while
//! one that reads the disabled refusal stops asking — so a data plane that answered the first
//! for a cluster that will never serve statistics puts that client in a loop.
//!
//! This suite needs the WHOLE router: the control plane that provisions the cluster and its
//! member (the `rds` front door, which an AWS SDK Amazon Neptune client reaches because that
//! model gives it no other signing name) and the data plane that answers for it (neptunedata)
//! are two services.
//!
//! The rows span what the rule generalises over: both burstable families Amazon Neptune
//! publishes, at more than one size, the ordered classes that are not burstable, and a cluster
//! with no member at all; and for each row, every statistics route — both families, and a read
//! as well as a management call.

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::element;
use crate::rds_cluster_lifecycle_calls::{authorization, build_router, served};

/// The engine whose data plane is the graph API. `CreateDBCluster$Engine`: "Valid values: …
/// neptune".
const GRAPH_ENGINE: &str = "neptune";

/// The SigV4 signing name of the graph API, which is what routes a data-plane request to the
/// neptunedata service.
const GRAPH_API_SIGNING_NAME: &str = "neptune-db";

/// The route the property-graph statistics operations are bound to.
const PROPERTYGRAPH_STATISTICS: &str = "/propertygraph/statistics";

/// The route the RDF (SPARQL) statistics operations are bound to.
const SPARQL_STATISTICS: &str = "/sparql/statistics";

/// The fixed text a disabled statistics route is refused with, the route following it.
const DISABLED_PREFIX: &str = "Statistics is disabled: ";

/// The generation mode a management call asks a run for.
/// Source: smithy_query(query="shape", shape="StatisticsAutoGenerationMode").
const REFRESH: &str = "refresh";

/// One cluster the control plane provisions, and whether its writer's class leaves the DFE
/// generating no statistics.
struct Row {
    case: &'static str,
    /// The class the writer is ordered in, or `None` for a cluster no member joins.
    ///
    /// Each class is one the graph engine's own list publishes (the "DB instance classes"
    /// section of the Amazon Neptune User Guide, reported by
    /// `DescribeOrderableDBInstanceOptions` for this engine).
    writer_class: Option<&'static str>,
    disabled: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a writer on the Graviton burstable class",
        writer_class: Some("db.t4g.medium"),
        disabled: true,
    },
    Row {
        case: "a writer on the Intel burstable class",
        writer_class: Some("db.t3.medium"),
        disabled: true,
    },
    Row {
        case: "a writer on a larger burstable size",
        writer_class: Some("db.t4g.large"),
        disabled: true,
    },
    Row {
        case: "a writer on a memory-optimized class",
        writer_class: Some("db.r5.large"),
        disabled: false,
    },
    Row {
        case: "a writer on a Graviton memory-optimized class",
        writer_class: Some("db.r6g.large"),
        disabled: false,
    },
    Row {
        case: "a cluster no member has joined",
        writer_class: None,
        disabled: false,
    },
];

/// One statistics request made at the cluster's own endpoint: the HTTP status and the JSON
/// body.
async fn statistics(
    router: &MultiServiceRouter,
    authority: &str,
    method: &str,
    route: &str,
    mode: Option<&str>,
) -> (u16, Value) {
    let payload = mode
        .map(|mode| json!({ "mode": mode }).to_string())
        .unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(format!("https://{authority}{route}"))
        .header("host", authority)
        .header("authorization", authorization(GRAPH_API_SIGNING_NAME));
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("a well-formed data-plane request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let answered = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, answered)
}

/// The wire error code (`__type`) of an answer, without its shape namespace.
fn error_code(body: &Value) -> &str {
    body["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
}

/// The `detailedMessage` of an answer, or the empty string.
fn detailed_message(body: &Value) -> &str {
    body["detailedMessage"].as_str().unwrap_or_default()
}

#[tokio::test]
async fn the_graph_statistics_follow_the_class_the_control_plane_gave_the_writer() {
    for (index, row) in ROWS.iter().enumerate() {
        let case = row.case;
        // One emulator per row, so what the statistics routes answer follows from this row's
        // own cluster rather than from the statistics a previous row's refresh generated.
        let router = build_router();
        let cluster = format!("emu-graph-statistics-{index}");
        let created = served(
            &router,
            case,
            "CreateDBCluster",
            &[
                ("DBClusterIdentifier", cluster.as_str()),
                ("Engine", GRAPH_ENGINE),
            ],
        )
        .await;
        let authority = format!(
            "{}:{}",
            element(&created, "Endpoint"),
            element(&created, "Port")
        );
        if let Some(writer_class) = row.writer_class {
            served(
                &router,
                case,
                "CreateDBInstance",
                &[
                    ("DBInstanceIdentifier", &format!("{cluster}-0")),
                    ("DBClusterIdentifier", cluster.as_str()),
                    ("DBInstanceClass", writer_class),
                    ("Engine", GRAPH_ENGINE),
                ],
            )
            .await;
        }

        // Every statistics route of this cluster: both families, a read and a management call
        // each. A request on a disabled cluster is refused naming its own route; on a
        // statistics-capable one the read has no run behind it and the management call is
        // served.
        let requests = [
            ("the property-graph read", "GET", PROPERTYGRAPH_STATISTICS, None),
            (
                "the property-graph refresh",
                "POST",
                PROPERTYGRAPH_STATISTICS,
                Some(REFRESH),
            ),
            ("the RDF read", "GET", SPARQL_STATISTICS, None),
            ("the RDF refresh", "POST", SPARQL_STATISTICS, Some(REFRESH)),
        ];
        for (request, method, route, mode) in requests {
            let (status, answered) = statistics(&router, &authority, method, route, mode).await;
            if row.disabled {
                let expected = format!("{DISABLED_PREFIX}{route}");
                assert_eq!(
                    status, 400,
                    "case {case:?} / {request}: expected HTTP 400, got {status} with {answered}"
                );
                assert_eq!(
                    error_code(&answered),
                    "BadRequestException",
                    "case {case:?} / {request}: expected the modelled BadRequestException, got \
                     {answered}"
                );
                assert_eq!(
                    detailed_message(&answered),
                    expected,
                    "case {case:?} / {request}: expected {expected:?}, got {answered}"
                );
            } else if method == "GET" {
                assert_eq!(
                    error_code(&answered),
                    "StatisticsNotAvailableException",
                    "case {case:?} / {request}: a statistics-capable cluster with no run yet \
                     answers the not-available refusal, got {answered}"
                );
            } else {
                assert_eq!(
                    status, 200,
                    "case {case:?} / {request}: a management call must be served, got {status} \
                     with {answered}"
                );
            }
        }

        // The cluster serves its graph whatever its statistics endpoints answer: a disabled
        // DFE is not a dead endpoint.
        let (status, answered) = {
            let request = ::http::Request::builder()
                .method("POST")
                .uri(format!("https://{authority}/opencypher"))
                .header("host", authority.as_str())
                .header("authorization", authorization(GRAPH_API_SIGNING_NAME))
                .header("content-type", "application/json")
                .body(Bytes::from(
                    json!({ "query": "RETURN 7 AS seven" }).to_string(),
                ))
                .expect("a well-formed data-plane request");
            let response = router.dispatch(request).await;
            let status = response.status().as_u16();
            let bytes = response.into_body();
            let body: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            (status, body)
        };
        assert_eq!(
            status, 200,
            "case {case:?}: the cluster must go on answering queries, got {status} with \
             {answered}"
        );
    }
}
