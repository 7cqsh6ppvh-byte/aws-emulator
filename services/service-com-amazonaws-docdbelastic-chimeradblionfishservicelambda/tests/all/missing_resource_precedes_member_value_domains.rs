// SPDX-License-Identifier: CC0-1.0

//! Which refusal a request naming a resource this service does not hold is answered, when the
//! request ALSO carries a member value outside the domain the documentation states for it.
//!
//! THE RULE: the resource a request is ABOUT is resolved against state first, so a request whose
//! identifier names no resource of this service is answered that resource class's not-found
//! refusal — HTTP 404 `ResourceNotFoundException`, the fixed sentence of the class, with the ARN
//! reported in `resourceId` — whatever the request's other members carry. A member's documented
//! value domain (the actions `applyAction` lists, the `applyOn` format, the shard capacities, the
//! snapshot and cluster name forms) is this service's judgement about what an EXISTING resource
//! would be asked to do, so it is reached only once that resource is there; against an existing
//! resource the same value is still refused 400 `ValidationException`.
//!
//! The rows span what the rule generalises over: WHICH operation names the resource (the opt-in,
//! the cluster update, the snapshot copy, the snapshot create and the restore), which resource
//! CLASS the operation looks up (a cluster and a snapshot, each with its own sentence), and WHICH
//! member is out of its documented domain (an action outside the listed set, a date outside the
//! published format, a date the opt-in type requires and the request omits, a shard capacity
//! outside the published values, a key identifier outside the stored form, and a cluster name
//! outside the documented name form) — and, for the opt-in, every `optInType` the operation
//! accepts.
//!
//! Every assertion goes through the real request path, so what it pins is the emulator's HTTP
//! behaviour rather than an internal helper.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::sync::Arc;

// The `@httpLabel` percent-encoder already exists beside this suite, for the same ARNs: this
// suite addresses a resource through that one rather than a second copy of URI encoding.
use crate::error_type_header_form::label;

/// The region the suite signs with.
const REGION: &str = "eu-central-1";

/// The account id every emulated ARN carries.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The sentence a cluster lookup that finds nothing answers (`ResourceKind::Cluster`), spelled out
/// here rather than read off the crate so a change of wording fails this suite.
const CLUSTER_NOT_FOUND: &str = "Unable to find the cluster";

/// The sentence a snapshot lookup that finds nothing answers, spelled out for the same reason.
const SNAPSHOT_NOT_FOUND: &str = "Unable to find the snapshot";

/// The `optInType` values `ApplyPendingMaintenanceAction` accepts.
///
/// Source: `smithy_query(query="shape", shape="OptInType")` — `IMMEDIATE`, `NEXT_MAINTENANCE`,
/// `APPLY_ON` and `UNDO_OPT_IN`.
const OPT_IN_TYPES: [&str; 4] = ["IMMEDIATE", "NEXT_MAINTENANCE", "APPLY_ON", "UNDO_OPT_IN"];

/// A date in the documented `applyOn` form, for the rows that are not testing the date.
///
/// Source: `ApplyPendingMaintenanceActionInput$applyOn` doc — "Format: yyyy/MM/dd
/// HH:mm-yyyy/MM/dd HH:mm".
const APPLY_ON_WINDOW: &str = "2027/03/14 02:00-2027/03/14 03:00";

/// A SigV4 `Authorization` header for this service in [`REGION`].
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY/20260101/{REGION}/docdb-elastic/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One emulator carrying only this service.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_docdbelastic_chimeradblionfishservicelambda::EmulatedService::new(
            engine,
        ),
    );
    router
}

/// Send one request and return its status and parsed JSON body (`Value::Null` when the body is
/// empty).
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://docdb-elastic.{REGION}.amazonaws.com{path}"))
        .header("host", format!("docdb-elastic.{REGION}.amazonaws.com"))
        .header("authorization", authorization())
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The wire error code of an error response (`__type`, bare or namespaced).
fn error_code(body: &Value) -> String {
    let raw = body
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>");
    raw.rsplit('#').next().unwrap_or(raw).to_string()
}

/// The `message` member of an error response.
fn message_of(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// An ARN of `segment` kind that this store holds nothing under: well formed, so the refusal can
/// only be about the resource being absent.
fn absent_arn(segment: &str, id: &str) -> String {
    format!("arn:aws:docdb-elastic:{REGION}:{ACCOUNT}:{segment}/{id}")
}

/// Create one cluster and return its `clusterArn`.
async fn create_cluster(router: &MultiServiceRouter, name: &str) -> String {
    let (status, response) = call(
        router,
        "POST",
        "/cluster",
        Some(json!({
            "clusterName": name,
            "authType": "PLAIN_TEXT",
            "adminUserName": "admin",
            "adminUserPassword": "Secret123!",
            "shardCapacity": 2,
            "shardCount": 1,
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {name:?}: CreateCluster must answer 200, got {status} with {response}"
    );
    response["cluster"]["clusterArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: the created cluster must carry its ARN"))
        .to_string()
}

/// Take one snapshot of `cluster_arn` and return its `snapshotArn`.
async fn create_snapshot(router: &MultiServiceRouter, cluster_arn: &str, name: &str) -> String {
    let (status, response) = call(
        router,
        "POST",
        "/cluster-snapshot",
        Some(json!({"clusterArn": cluster_arn, "snapshotName": name})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {name:?}: CreateClusterSnapshot must answer 200, got {status} with {response}"
    );
    response["snapshot"]["snapshotArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {name:?}: the created snapshot must carry its ARN"))
        .to_string()
}

/// One row: the call to make for a given identifier, and what each side of the rule expects.
struct Row {
    /// What this row varies, named in every assertion it makes.
    case: &'static str,
    method: &'static str,
    /// The path the call is addressed through, built from the identifier when it travels there.
    path: fn(&str) -> String,
    /// The body the call carries, built from the identifier when it travels there.
    body: fn(&str) -> Option<Value>,
    /// The not-found sentence the class of the identifier answers.
    sentence: &'static str,
}

/// Every write of this service that names a resource and ALSO judges a member against a domain
/// only the documentation states, each row carrying such a value.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "the opt-in, with an action outside the documented set",
            method: "POST",
            path: |_| "/pending-action".to_string(),
            body: |arn| {
                Some(json!({
                    "resourceArn": arn,
                    // An action another service documents, which this one's list does not carry.
                    "applyAction": "system-update",
                    "optInType": "IMMEDIATE",
                }))
            },
            sentence: CLUSTER_NOT_FOUND,
        },
        Row {
            case: "the opt-in, with a date outside the documented format",
            method: "POST",
            path: |_| "/pending-action".to_string(),
            body: |arn| {
                Some(json!({
                    "resourceArn": arn,
                    "applyAction": "ENGINE_UPDATE",
                    "optInType": "APPLY_ON",
                    "applyOn": "nightly",
                }))
            },
            sentence: CLUSTER_NOT_FOUND,
        },
        Row {
            case: "the opt-in, asking for a date and naming none",
            method: "POST",
            path: |_| "/pending-action".to_string(),
            body: |arn| {
                Some(json!({
                    "resourceArn": arn,
                    "applyAction": "ENGINE_UPDATE",
                    "optInType": "APPLY_ON",
                }))
            },
            sentence: CLUSTER_NOT_FOUND,
        },
        Row {
            case: "the cluster update, with a shard capacity outside the documented values",
            method: "PUT",
            path: |arn| format!("/cluster/{}", label(arn)),
            body: |_| Some(json!({"shardCapacity": 3})),
            sentence: CLUSTER_NOT_FOUND,
        },
        Row {
            case: "the snapshot create, with a well-formed body",
            method: "POST",
            path: |_| "/cluster-snapshot".to_string(),
            body: |arn| Some(json!({"clusterArn": arn, "snapshotName": "never-taken"})),
            sentence: CLUSTER_NOT_FOUND,
        },
        Row {
            case: "the snapshot copy, with a key identifier outside the stored form",
            method: "POST",
            path: |arn| format!("/cluster-snapshot/{}/copy", label(arn)),
            // `kmsKeyId` carries no modelled constraint, and the service stores a key
            // identifier of at least one character, so an empty one is outside its domain.
            body: |_| Some(json!({"targetSnapshotName": "copy-of-nothing", "kmsKeyId": ""})),
            sentence: SNAPSHOT_NOT_FOUND,
        },
        Row {
            case: "the restore, with a cluster name outside the documented form",
            method: "POST",
            path: |arn| format!("/cluster-snapshot/{}/restore", label(arn)),
            // "The first character must be a letter. Cannot end with a hyphen"
            // (`CreateClusterInput$clusterName`) — a form the model does not express.
            body: |_| Some(json!({"clusterName": "9restored-"})),
            sentence: SNAPSHOT_NOT_FOUND,
        },
    ]
}

#[tokio::test]
async fn a_request_naming_no_resource_is_the_not_found_of_its_class_whatever_its_members_carry() {
    let router = emulator();
    // A cluster and a snapshot DO exist, so every row below names a resource that is genuinely
    // absent from a store that is not empty.
    let present = create_cluster(&router, "resolvedfirst").await;
    create_snapshot(&router, &present, "resolved-first-snapshot").await;

    for row in rows() {
        // Both resource classes are offered to every row, so the sentence a row asserts is the
        // class of the identifier it NAMES rather than the route it travelled.
        for (which, segment) in [
            ("a cluster id nothing was created under", "cluster"),
            (
                "a snapshot id nothing was created under",
                "cluster-snapshot",
            ),
        ] {
            let absent = absent_arn(segment, "00000000-0000-0000-0000-000000000009");
            let case = format!("{} / {which}", row.case);
            let (status, response) =
                call(&router, row.method, &(row.path)(&absent), (row.body)(&absent)).await;
            assert_eq!(
                status, 404,
                "case {case:?}: a request naming no resource is HTTP 404, got {status} with \
                 {response}"
            );
            assert_eq!(
                error_code(&response),
                "ResourceNotFoundException",
                "case {case:?}: expected a ResourceNotFoundException, got {response}"
            );
            assert_eq!(
                message_of(&response),
                row.sentence,
                "case {case:?}: expected the fixed sentence of the class, got {response}"
            );
            assert_eq!(
                response.get("resourceId").and_then(Value::as_str),
                Some(absent.as_str()),
                "case {case:?}: the refusal must report the identifier it was handed, got \
                 {response}"
            );
        }
    }
}

#[tokio::test]
async fn every_opt_in_type_is_answered_the_not_found_of_a_cluster_that_is_not_there() {
    // The rule does not depend on WHICH opt-in the request asks for: the cluster is resolved
    // before the request's own members are judged, whichever schedule it named.
    let router = emulator();
    let absent = absent_arn("cluster", "11111111-1111-1111-1111-111111111111");

    for opt_in_type in OPT_IN_TYPES {
        // Each opt-in type with an action the documented list does not carry, and with one it
        // does, so the answer is shown to be about the cluster either way.
        for action in ["system-update", "ENGINE_UPDATE"] {
            let case = format!("optInType {opt_in_type} with applyAction {action}");
            let mut body = json!({
                "resourceArn": absent,
                "applyAction": action,
                "optInType": opt_in_type,
            });
            if opt_in_type == "APPLY_ON" {
                body["applyOn"] = json!(APPLY_ON_WINDOW);
            }
            let (status, response) = call(&router, "POST", "/pending-action", Some(body)).await;
            assert_eq!(
                (status, error_code(&response).as_str(), message_of(&response).as_str()),
                (404, "ResourceNotFoundException", CLUSTER_NOT_FOUND),
                "case {case:?}: expected the cluster not-found refusal, got {status} with \
                 {response}"
            );
        }
    }
}

#[tokio::test]
async fn the_same_member_value_is_still_refused_once_the_resource_is_there() {
    // The other side of the rule: the member's documented domain is reached as soon as the
    // resource resolves, so the SAME values the rows above carried are 400 ValidationException
    // against a resource that exists — which is what makes the 404s an answer about the resource
    // and not a value this service stopped judging.
    let router = emulator();
    let cluster_arn = create_cluster(&router, "domainstillholds").await;
    let snapshot_arn = create_snapshot(&router, &cluster_arn, "domain-still-holds").await;

    let cases: Vec<(&str, &str, String, Option<Value>)> = vec![
        (
            "the opt-in, with an action outside the documented set",
            "POST",
            "/pending-action".to_string(),
            Some(json!({
                "resourceArn": cluster_arn,
                "applyAction": "system-update",
                "optInType": "IMMEDIATE",
            })),
        ),
        (
            "the opt-in, with a date outside the documented format",
            "POST",
            "/pending-action".to_string(),
            Some(json!({
                "resourceArn": cluster_arn,
                "applyAction": "ENGINE_UPDATE",
                "optInType": "APPLY_ON",
                "applyOn": "nightly",
            })),
        ),
        (
            "the cluster update, with a shard capacity outside the documented values",
            "PUT",
            format!("/cluster/{}", label(&cluster_arn)),
            Some(json!({"shardCapacity": 3})),
        ),
        (
            "the snapshot copy, with a key identifier outside the stored form",
            "POST",
            format!("/cluster-snapshot/{}/copy", label(&snapshot_arn)),
            Some(json!({"targetSnapshotName": "copy-of-something", "kmsKeyId": ""})),
        ),
        (
            "the restore, with a cluster name outside the documented form",
            "POST",
            format!("/cluster-snapshot/{}/restore", label(&snapshot_arn)),
            Some(json!({"clusterName": "9restored-"})),
        ),
    ];

    for (case, method, path, body) in cases {
        let (status, response) = call(&router, method, &path, body).await;
        assert_eq!(
            (status, error_code(&response).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the member value refused once the resource resolves, got \
             {status} with {response}"
        );
    }
}
