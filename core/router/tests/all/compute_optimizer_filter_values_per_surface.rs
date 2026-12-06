// SPDX-License-Identifier: CC0-1.0

//! The `Filters` of Compute Optimizer's EC2 instance and Auto Scaling group surface admit the
//! values the model declares FOR THE SURFACE BEING FILTERED, and no others — driven over the
//! wire of the assembled emulator.
//!
//! RULE: `Filter$values` states its valid values per filter name AND per resource type filtered,
//! which is narrower than the whole enum each name selects on — a `Finding` filter admits the
//! findings the analysis of the filtered resource type reaches, and a `RecommendationSourceType`
//! filter admits the two resource types this filter shape filters the recommendations of. A
//! value outside those sets is not a value of the parameter at all, so every reader and every
//! export of the surface refuses it with the modelled `InvalidParameterValueException` instead of
//! answering 200 with a selection of nothing.
//!
//! A cross-service suite is what can drive the readers and the exports by one table: an
//! `Export*Recommendations` writes to "an existing Amazon Simple Storage Service (Amazon S3)
//! bucket that you specify" — "Compute Optimizer does not create the S3 bucket for you" — so both
//! services are mounted on ONE engine, exactly as `core/router/src/lib.rs` mounts them, and the
//! destination is created over S3's own wire before any job names it.
//!
//! The rows span what the rule generalises over: both filtered surfaces, the WHOLE of each enum
//! the model narrows (every `Finding`, every `RecommendationSourceType`), filters carrying one
//! value and several, and the reader beside the export of the same recommendations.

use std::sync::Arc;

use aws_smithy_types::DateTime;
use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_computeoptimizer_computeoptimizerservice::state as compute_optimizer;

/// The Region every request below is signed for: the SigV4 credential scope is what routes a
/// request and names the regional endpoint it addressed.
const REGION: &str = "us-east-1";

/// The endpoint the Amazon S3 request below is addressed to (its `Host`), which is what makes it
/// a PATH-STYLE request: `PUT /<bucket>`.
const OBJECT_ENDPOINT_HOST: &str = "127.0.0.1:9297";

/// The destination bucket the export jobs below are created against.
const BUCKET: &str = "filter-value-vocabulary";

/// The modelled error a value outside an input parameter's declared set is refused with: "The
/// value supplied for the input parameter is out of range or not valid."
const REFUSAL: &str = "InvalidParameterValueException";

/// The `FilterName` whose values are the findings of the filtered resource type.
const FINDING: &str = "Finding";

/// The `FilterName` whose values are the resource types this filter shape filters.
const SOURCE_TYPE: &str = "RecommendationSourceType";

/// The whole `Finding` enum (`smithy_query(query="shape",shape="Finding")`), which on either
/// surface is wider than what `Filter$values` admits for the `Finding` filter name.
const EVERY_FINDING: &[&str] = &[
    "Underprovisioned",
    "Overprovisioned",
    "Optimized",
    "NotOptimized",
];

/// The whole `RecommendationSourceType` enum
/// (`smithy_query(query="shape",shape="RecommendationSourceType")`), of which `Filter$values`
/// admits exactly the two named by [`ADMITTED_SOURCE_TYPES`].
const EVERY_SOURCE_TYPE: &[&str] = &[
    "Ec2Instance",
    "AutoScalingGroup",
    "EbsVolume",
    "LambdaFunction",
    "EcsService",
    "License",
    "RdsDBInstance",
    "RdsDBInstanceStorage",
    "AuroraDBClusterStorage",
    "NatGateway",
    "DynamoDBTable",
    "ElastiCacheCluster",
    "MemoryDBCluster",
    "DocumentDBCluster",
    "WorkSpaces",
    "SageMakerEndpoint",
];

/// The `RecommendationSourceType` values this filter name admits, whichever of the two surfaces
/// is being filtered: "Specify `Ec2Instance` or `AutoScalingGroup` if you specify the `name`
/// parameter as `RecommendationSourceType`" (`Filter$values`).
const ADMITTED_SOURCE_TYPES: &[&str] = &["Ec2Instance", "AutoScalingGroup"];

/// One surface these `Filters` filter: the reader of its recommendations, the export of the same
/// recommendations, the output member the reader reports its selection on, and the `Finding`
/// values the model admits when that surface is what results are filtered for.
struct Surface {
    reader: &'static str,
    export: &'static str,
    items: &'static str,
    findings: &'static [&'static str],
}

/// The two surfaces `Filter` is used with — "use this filter with the
/// `GetAutoScalingGroupRecommendations` and `GetEC2InstanceRecommendations` actions" — each with
/// the `Finding` values `Filter$values` declares for it, spelled out here rather than imported
/// from the implementation so a wrong vocabulary cannot make this suite pass.
const SURFACES: &[Surface] = &[
    Surface {
        reader: "GetEC2InstanceRecommendations",
        export: "ExportEC2InstanceRecommendations",
        items: "instanceRecommendations",
        // "Specify Underprovisioned, Overprovisioned, or Optimized if you specify the name
        // parameter as Finding and you want to filter results for EC2 instances."
        findings: &["Underprovisioned", "Overprovisioned", "Optimized"],
    },
    Surface {
        reader: "GetAutoScalingGroupRecommendations",
        export: "ExportAutoScalingGroupRecommendations",
        items: "autoScalingGroupRecommendations",
        // "Specify Optimized or NotOptimized if you specify the name parameter as Finding and
        // you want to filter results for Auto Scaling groups."
        findings: &["Optimized", "NotOptimized"],
    },
];

/// The values `name` admits when `surface`'s recommendations are what is being filtered.
fn admitted_values(surface: &Surface, name: &str) -> &'static [&'static str] {
    match name {
        FINDING => surface.findings,
        SOURCE_TYPE => ADMITTED_SOURCE_TYPES,
        other => panic!("no such filter name in this table: {other}"),
    }
}

/// A `Finding` filter admits the findings the analysis of the resource type being filtered
/// reaches, and refuses every other `Finding` the enum declares: the whole enum is driven against
/// both surfaces, so each value is asserted admitted on the surface the model declares it for and
/// refused on the other.
#[tokio::test]
async fn the_finding_filter_admits_the_findings_of_the_filtered_resource_type() {
    let router = analysed_emulator().await;
    for surface in SURFACES {
        for &value in EVERY_FINDING {
            let case = format!("{} with Finding={value}", surface.reader);
            assert_reader_admits(&router, &case, surface, FINDING, &[value]).await;
        }
    }
}

/// A `RecommendationSourceType` filter admits the two resource types this filter shape filters
/// the recommendations of — on either surface, so the one that is not the surface's own is well
/// formed and selects nothing — and refuses the other fourteen the enum declares.
#[tokio::test]
async fn the_source_type_filter_admits_only_the_two_resource_types_it_filters() {
    let router = analysed_emulator().await;
    for surface in SURFACES {
        for &value in EVERY_SOURCE_TYPE {
            let case = format!("{} with RecommendationSourceType={value}", surface.reader);
            assert_reader_admits(&router, &case, surface, SOURCE_TYPE, &[value]).await;
        }
    }
}

/// The values of one filter are a set the whole of which must be admitted: a filter carrying a
/// value outside the surface's set is refused however many admitted values it carries beside it,
/// and a filter every one of whose values the surface admits is served.
#[tokio::test]
async fn a_filter_is_refused_when_any_one_of_its_values_is_outside_the_surfaces_set() {
    let router = analysed_emulator().await;
    // (the filter name, the values one filter carries) — rows differing in how many values are
    // carried and where in the list a value outside the surface's set sits.
    let rows: &[(&str, &[&str])] = &[
        (FINDING, &["Optimized"]),
        (FINDING, &["Optimized", "NotOptimized"]),
        (FINDING, &["NotOptimized", "Optimized"]),
        (FINDING, &["Optimized", "Overprovisioned"]),
        (FINDING, &["Underprovisioned", "Overprovisioned", "Optimized"]),
        (SOURCE_TYPE, &["Ec2Instance", "AutoScalingGroup"]),
        (SOURCE_TYPE, &["Ec2Instance", "WorkSpaces"]),
        (SOURCE_TYPE, &["EbsVolume", "AutoScalingGroup"]),
    ];
    for surface in SURFACES {
        for &(name, values) in rows {
            let case = format!("{} with {name}={values:?}", surface.reader);
            assert_reader_admits(&router, &case, surface, name, values).await;
        }
    }
}

/// The export of a surface's recommendations admits exactly the filter values its READER admits:
/// one vocabulary rule for the surface, so a value one of them refuses cannot be written into an
/// export job by the other — and a refused export records no job at all.
#[tokio::test]
async fn the_export_admits_exactly_the_filter_values_its_reader_admits() {
    // (the filter name, one value) — spanning, on each surface, the findings of both surfaces and
    // a resource type inside and outside the pair this filter admits.
    let rows: &[(&str, &str)] = &[
        (FINDING, "Optimized"),
        (FINDING, "Underprovisioned"),
        (FINDING, "NotOptimized"),
        (SOURCE_TYPE, "Ec2Instance"),
        (SOURCE_TYPE, "AutoScalingGroup"),
        (SOURCE_TYPE, "WorkSpaces"),
    ];
    for surface in SURFACES {
        for &(name, value) in rows {
            // A fresh emulator per row: only one export job of a resource type is in progress
            // per Region at a time.
            let router = analysed_emulator().await;
            let case = format!("{} with {name}={value}", surface.export);
            let admitted = admitted_values(surface, name).contains(&value);
            let filters = json!([{"name": name, "values": [value]}]);

            let (read_status, read_body) =
                call(&router, surface.reader, json!({"filters": filters.clone()})).await;
            let (export_status, export_body) = call(
                &router,
                surface.export,
                json!({
                    "s3DestinationConfig": {"bucket": BUCKET},
                    "filters": filters.clone(),
                }),
            )
            .await;

            assert_eq!(
                export_status == 200,
                read_status == 200,
                "case {case:?}: the export answered {export_status} for {filters} while its \
                 reader answered {read_status}: {export_body}"
            );
            assert_eq!(
                export_status,
                if admitted { 200 } else { 400 },
                "case {case:?}: the model {} this value for this surface, got {export_status}: \
                 {export_body}",
                if admitted { "admits" } else { "does not admit" }
            );
            if admitted {
                assert!(
                    export_body["jobId"].is_string(),
                    "case {case:?}: an accepted export answers a job id, got {export_body}"
                );
                continue;
            }
            assert_eq!(
                error_code(&export_body),
                REFUSAL,
                "case {case:?}: expected {REFUSAL}, got {export_body}"
            );
            assert!(
                export_body["jobId"].is_null(),
                "case {case:?}: a refused export mints no job id, got {export_body}"
            );
            let (status, jobs) = call(&router, "DescribeRecommendationExportJobs", json!({})).await;
            assert_eq!(
                status, 200,
                "case {case:?}: reading the export jobs back: got {status}: {jobs}"
            );
            assert_eq!(
                jobs["recommendationExportJobs"],
                json!([]),
                "case {case:?}: a refused export records no job, got {jobs}"
            );
            assert_eq!(
                read_body[surface.items],
                Value::Null,
                "case {case:?}: the reader refused the same filter and reported no selection, \
                 got {read_body}"
            );
        }
    }
}

/// Read `surface` with one filter and assert the reader admits it exactly when the model does: an
/// admitted filter answers the selection, and a filter carrying a value outside the set the model
/// declares for this surface is refused with the modelled 400 naming the parameter, the value it
/// rejected and the set it is checked against.
async fn assert_reader_admits(
    router: &MultiServiceRouter,
    case: &str,
    surface: &Surface,
    name: &str,
    values: &[&str],
) {
    let admitted = values
        .iter()
        .all(|value| admitted_values(surface, name).contains(value));
    let request = json!({"filters": [{"name": name, "values": values}]});
    let (status, body) = call(router, surface.reader, request.clone()).await;
    if admitted {
        assert_eq!(
            status, 200,
            "case {case:?}: {request} carries only values the model admits, got {status}: {body}"
        );
        assert!(
            body[surface.items].is_array(),
            "case {case:?}: an admitted filter answers a selection on {}, got {body}",
            surface.items
        );
        return;
    }
    assert_eq!(
        status, 400,
        "case {case:?}: {request} carries a value the model does not admit for this surface, so \
         it must be refused, got {status}: {body}"
    );
    assert_eq!(
        error_code(&body),
        REFUSAL,
        "case {case:?}: expected {REFUSAL}, got {body}"
    );
    let message = body["message"].as_str().unwrap_or_default().to_string();
    assert!(
        message.contains("filters") && message.contains(name),
        "case {case:?}: the refusal must name the parameter and the filter, got {message:?}"
    );
    if let Some(rejected) = values
        .iter()
        .find(|value| !admitted_values(surface, name).contains(value))
    {
        assert!(
            message.contains(rejected),
            "case {case:?}: the refusal must name the value it rejected ({rejected}), got \
             {message:?}"
        );
    }
    for value in admitted_values(surface, name) {
        assert!(
            message.contains(value),
            "case {case:?}: the refusal must name the set this surface admits ({value} is \
             missing), got {message:?}"
        );
    }
    assert!(
        body[surface.items].is_null(),
        "case {case:?}: a refused read reports no selection, got {body}"
    );
}

/// Compute Optimizer and Amazon S3 on ONE engine, with the account enrolled, the analysis its
/// enrollment starts made due, and the export destination created over Amazon S3's own
/// `CreateBucket` — so every call below is admitted or refused on its FILTERS rather than on the
/// enrollment gate or a destination that does not exist.
async fn analysed_emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These callers sign nothing, so they must not be refused for it; the credential scope on
    // each request is what routes it and names its Region.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_computeoptimizer_computeoptimizerservice::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));

    opt_in(&router).await;
    make_analysis_due(&engine);
    create_bucket(&router, BUCKET).await;
    router
}

/// Opt the account in, which every call below requires.
async fn opt_in(router: &MultiServiceRouter) {
    let (status, body) = call(
        router,
        "UpdateEnrollmentStatus",
        json!({"status": "Active", "includeMemberAccounts": false}),
    )
    .await;
    assert_eq!(status, 200, "opting in: expected 200, got {status}: {body}");
}

/// Make the analysis the account's enrollment started DUE, by moving the stored enrollment instant
/// back a span rather than sleeping for one: the condition is then true however fast or loaded the
/// host is, and nothing here depends on elapsed time.
fn make_analysis_due(engine: &Arc<engine::InMemoryEngine>) {
    let state = compute_optimizer::service_state(&**engine)
        .expect("the engine bears Compute Optimizer's state");
    let mut store = state.lock();
    let written = store
        .enrollment
        .last_updated_timestamp
        .as_ref()
        .map(DateTime::as_secs_f64)
        .expect("the account must be opted in before its analysis can be made due");
    store.enrollment.last_updated_timestamp = Some(DateTime::from_secs_f64(
        written - compute_optimizer::ANALYSIS_DELAY.as_secs_f64(),
    ));
}

/// Create the export destination in the one object store this emulator holds, over Amazon S3's
/// own `CreateBucket`: "You must create the destination Amazon S3 bucket for your recommendations
/// export before you create the export job. Compute Optimizer does not create the S3 bucket for
/// you" (`S3DestinationConfig`).
async fn create_bucket(router: &MultiServiceRouter, bucket: &str) {
    let request = ::http::Request::builder()
        .method("PUT")
        .uri(format!("https://{OBJECT_ENDPOINT_HOST}/{bucket}"))
        .header("host", OBJECT_ENDPOINT_HOST)
        .header("authorization", credential_scope("s3"))
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    assert!(
        (200..300).contains(&status),
        "creating bucket {bucket}: expected 2xx, got {status}: {}",
        String::from_utf8_lossy(response.body())
    );
}

/// Call one Compute Optimizer operation, answering the HTTP status and the parsed JSON body.
async fn call(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    let request = ::http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("compute-optimizer.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.0")
        .header("x-amz-target", format!("ComputeOptimizerService.{operation}"))
        .header("authorization", credential_scope("compute-optimizer"))
        .body(Bytes::from(body.to_string()))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, parse(response.body()))
}

/// The SigV4 credential scope that routes a request to `signing_name` at [`REGION`]: the scope is
/// what names the service and the regional endpoint a request addressed.
fn credential_scope(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-target, Signature=not-verified"
    )
}

/// The parsed body of an answer, or `Null` for one that carries none.
fn parse(body: &[u8]) -> Value {
    if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    }
}

/// The wire error code of an error answer, as `__type` carries it.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}
