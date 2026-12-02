// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the VALUES a configuration bundle's component configuration
//! documents carry once they are stored (`CreateConfigurationBundle`,
//! `UpdateConfigurationBundle`, `GetConfigurationBundle`,
//! `GetConfigurationBundleVersion`).
//!
//! RULE under test: **a stored component configuration keeps the document's structure and
//! carries every scalar LEAF as its string rendering — a boolean leaf reads back as `"true"`
//! or `"false"`, a numeric leaf as its own decimal spelling — however deeply the leaf is
//! nested, and every read of the bundle reports what the write stored.**
//!
//! `ComponentConfiguration$configuration` is "the configuration values as a flexible JSON
//! document" (`smithy_query(query="shape", shape="ComponentConfiguration")`) and the model
//! constrains neither its shape nor the types inside it, so what the service does with the
//! document it is handed is recorded behaviour rather than a modelled constraint.
//!
//! Why it matters: a client that round-trips a bundle — reads the components map and writes
//! it back, or compares it against the document it deployed — sees a different document type
//! than the one it will read next time unless the write and the read agree on the form, and
//! a string-typed consumer of the configuration breaks on a JSON scalar.
//!
//! The rows differ along what the rule generalises over: the KIND of leaf (string, boolean,
//! whole number, negative number, fractional number, null), where the leaf sits (directly
//! under the configuration, inside a nested object, inside an array, and as the whole
//! configuration document), and which write stored it (the create and the update that commits
//! a new version over it).

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol::EmulatedService;

/// The region the tests sign for.
const REGION: &str = "us-east-1";

fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::default();
    router.register_service(EmulatedService::new(engine));
    router
}

/// A SigV4 `Authorization` header for this service, which is what the router routes on.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20240101/{REGION}/bedrock-agentcore/aws4_request, \
         SignedHeaders=host, Signature=abc"
    )
}

async fn send(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: Option<&Value>,
) -> (u16, Value) {
    let payload = body.map_or_else(Bytes::new, |value| {
        Bytes::from(serde_json::to_vec(value).expect("the request body serializes"))
    });
    let mut request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization())
        .header("host", "bedrock-agentcore-control.amazonaws.com");
    if body.is_some() {
        request = request.header("content-type", "application/json");
    }
    let request = request.body(payload).expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The components a READ reports for the `components` a write submitted: the same document
/// with every scalar leaf as its string rendering, which is the rule this suite pins.
///
/// Shared with the suites that assert a bundle round-trips what a write sent
/// (`configuration_bundle_lifecycle.rs`, `configuration_bundle_update.rs`,
/// `configuration_bundle_version_read.rs`), so one reading of the rule serves every
/// expectation about a stored configuration.
pub(crate) fn stored_components(components: &Value) -> Value {
    match components {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .map(|(identifier, component)| {
                    let mut stored = component.clone();
                    if let Some(configuration) = component.get("configuration") {
                        stored["configuration"] = stored_configuration(configuration);
                    }
                    (identifier.clone(), stored)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

/// One configuration document with every scalar leaf as its string rendering.
fn stored_configuration(configuration: &Value) -> Value {
    match configuration {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .map(|(name, value)| (name.clone(), stored_configuration(value)))
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(stored_configuration).collect()),
        Value::Bool(value) => json!(value.to_string()),
        Value::Number(value) => json!(value.to_string()),
        other => other.clone(),
    }
}

fn text(body: &Value, member: &str) -> String {
    body.get(member)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// One row: the component map a write submits and the components every read must report.
struct Row {
    case: &'static str,
    bundle_name: &'static str,
    submitted: Value,
    stored: Value,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a boolean and a whole number beside a string",
            bundle_name: "scalarLeaves",
            submitted: json!({
                "sim2real_component": {"configuration": {
                    "enabled": true, "threshold": 7, "model": "a-model"
                }}
            }),
            stored: json!({
                "sim2real_component": {"configuration": {
                    "enabled": "true", "threshold": "7", "model": "a-model"
                }}
            }),
        },
        Row {
            case: "a false boolean, a zero, a negative and a fractional number",
            bundle_name: "numericLeaves",
            submitted: json!({
                "agent": {"configuration": {
                    "enabled": false, "retries": 0, "offset": -3, "temperature": 0.25
                }}
            }),
            stored: json!({
                "agent": {"configuration": {
                    "enabled": "false", "retries": "0", "offset": "-3", "temperature": "0.25"
                }}
            }),
        },
        Row {
            case: "leaves nested in objects and arrays, and a null leaf",
            bundle_name: "nestedLeaves",
            submitted: json!({
                "pipeline": {"configuration": {
                    "limits": {"depth": 2, "strict": true},
                    "flags": [true, false, 1, "two"],
                    "fallback": null
                }}
            }),
            stored: json!({
                "pipeline": {"configuration": {
                    "limits": {"depth": "2", "strict": "true"},
                    "flags": ["true", "false", "1", "two"],
                    "fallback": null
                }}
            }),
        },
        Row {
            case: "a configuration that is itself one scalar, over two components",
            bundle_name: "scalarDocuments",
            submitted: json!({
                "prompt": {"configuration": "answer briefly"},
                "tools/search": {"configuration": 5}
            }),
            stored: json!({
                "prompt": {"configuration": "answer briefly"},
                "tools/search": {"configuration": "5"}
            }),
        },
        Row {
            case: "a configuration with no leaves at all",
            bundle_name: "emptyDocuments",
            submitted: json!({"gateway": {"configuration": {}}, "memory": {"configuration": []}}),
            stored: json!({"gateway": {"configuration": {}}, "memory": {"configuration": []}}),
        },
    ]
}

/// RULE: the components a create stored are what every read of the bundle reports — with each
/// scalar leaf as its string rendering.
#[tokio::test]
async fn a_created_bundles_component_leaves_read_back_as_strings() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let (status, created) = send(
            &router,
            "POST",
            "/configuration-bundles/create",
            Some(&json!({"bundleName": row.bundle_name, "components": row.submitted})),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected HTTP 201 from CreateConfigurationBundle, got {status} \
             ({created})"
        );
        let bundle_id = text(&created, "bundleId");
        let version_id = text(&created, "versionId");

        let (status, read) =
            send(&router, "GET", &format!("/configuration-bundles/{bundle_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetConfigurationBundle, got {status} ({read})"
        );
        assert_eq!(
            read["components"], row.stored,
            "case {case:?}: expected the stored components {}, got {}",
            row.stored, read["components"]
        );

        // The read of the version by its own id reports the same stored document: the
        // normalisation is the WRITE's, so every reader of that version sees it.
        let (status, version) = send(
            &router,
            "GET",
            &format!("/configuration-bundles/{bundle_id}/versions/{version_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetConfigurationBundleVersion, got {status} \
             ({version})"
        );
        assert_eq!(
            version["components"], row.stored,
            "case {case:?}: expected the version read to report {}, got {}",
            row.stored, version["components"]
        );

        // And the reading this suite shares with the round-trip suites agrees with the
        // literals above, so the three of them pin one rule.
        assert_eq!(
            stored_components(&row.submitted),
            row.stored,
            "case {case:?}: expected the shared reading of the rule to answer {}, got {}",
            row.stored,
            stored_components(&row.submitted)
        );
    }
}

/// RULE (the depth the walk may be driven to): a document nested as deeply as the request
/// boundary ADMITS is normalised to its leaves, and one nested deeper than that is refused
/// before any handler runs — so no request can drive the recursive walk past its bound
/// (`crate::state::MAX_COMPONENT_CONFIGURATION_DEPTH`) or past the serving thread's stack.
#[tokio::test]
async fn a_deeply_nested_configuration_is_normalised_or_refused_at_the_boundary() {
    let router = router();

    // The deepest body the protocol walk admits, as its own refusal states it.
    const BOUNDARY_NESTING_LIMIT: usize = 127;

    // Deep, but inside what the boundary admits: the whole document is walked, so the
    // boolean leaf at the bottom is stored as a string exactly as the top-level one is.
    let case = "a configuration nested as deeply as the boundary admits";
    let mut deep = json!(true);
    for _ in 0..100 {
        deep = json!([deep]);
    }
    let (status, created) = send(
        &router,
        "POST",
        "/configuration-bundles/create",
        Some(&json!({
            "bundleName": "deeplyNested",
            "components": {"agent": {"configuration": {"enabled": true, "deep": deep}}}
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected HTTP 201 from CreateConfigurationBundle, got {status} ({created})"
    );
    let bundle_id = text(&created, "bundleId");
    let (status, read) =
        send(&router, "GET", &format!("/configuration-bundles/{bundle_id}"), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetConfigurationBundle, got {status} ({read})"
    );
    assert_eq!(
        read["components"]["agent"]["configuration"]["enabled"],
        json!("true"),
        "case {case:?}: the top-level leaf is stored as a string, got {}",
        read["components"]["agent"]["configuration"]
    );
    let mut reported = &read["components"]["agent"]["configuration"]["deep"];
    let mut levels = 0;
    while let Some(nested) = reported.as_array().and_then(|values| values.first()) {
        reported = nested;
        levels += 1;
    }
    assert_eq!(
        (levels, reported),
        (100, &json!("true")),
        "case {case:?}: expected every level back with the deepest leaf stored as a string, got \
         {levels} levels ending in {reported}"
    );

    // One nesting past what the boundary admits: the request never reaches a handler, so
    // the walk is never asked to descend that far.
    let case = "a configuration nested past the limit the boundary admits";
    let mut past = json!(true);
    for _ in 0..(BOUNDARY_NESTING_LIMIT + 1) {
        past = json!([past]);
    }
    let (status, refused) = send(
        &router,
        "POST",
        "/configuration-bundles/create",
        Some(&json!({
            "bundleName": "nestedPastTheLimit",
            "components": {"agent": {"configuration": past}}
        })),
    )
    .await;
    assert_eq!(
        (status, refused["__type"].as_str()),
        (400, Some("ValidationException")),
        "case {case:?}: expected the boundary's own 400 ValidationException, got {status} \
         ({refused})"
    );
}

/// RULE (the same rule on the other write): an update commits a new version, and the
/// components it submitted are stored and read back leaf by leaf the same way.
#[tokio::test]
async fn an_updated_bundles_component_leaves_read_back_as_strings() {
    for row in rows() {
        let router = router();
        let case = row.case;
        let (status, created) = send(
            &router,
            "POST",
            "/configuration-bundles/create",
            Some(&json!({
                "bundleName": row.bundle_name,
                "components": {"placeholder": {"configuration": {"model": "a-model"}}}
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: setup expected HTTP 201 from CreateConfigurationBundle, got {status} \
             ({created})"
        );
        let bundle_id = text(&created, "bundleId");
        let first_version = text(&created, "versionId");

        let (status, updated) = send(
            &router,
            "PUT",
            &format!("/configuration-bundles/{bundle_id}"),
            Some(&json!({
                "parentVersionIds": [first_version],
                "commitMessage": "store the row's components",
                "components": row.submitted
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from UpdateConfigurationBundle, got {status} \
             ({updated})"
        );
        let committed = text(&updated, "versionId");

        let (status, read) =
            send(&router, "GET", &format!("/configuration-bundles/{bundle_id}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from GetConfigurationBundle, got {status} ({read})"
        );
        assert_eq!(
            read["components"], row.stored,
            "case {case:?}: expected the updated bundle to report {}, got {}",
            row.stored, read["components"]
        );

        // A second update that names no components at all inherits its parent's, which are
        // already stored in that form: nothing re-normalises them and nothing changes.
        let (status, again) = send(
            &router,
            "PUT",
            &format!("/configuration-bundles/{bundle_id}"),
            Some(&json!({
                "parentVersionIds": [committed],
                "commitMessage": "keep the parent's components"
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from the inheriting update, got {status} ({again})"
        );
        let (status, inherited) =
            send(&router, "GET", &format!("/configuration-bundles/{bundle_id}"), None).await;
        assert_eq!(
            (status, &inherited["components"]),
            (200, &row.stored),
            "case {case:?}: expected the inherited components to be unchanged, got {status} \
             ({inherited})"
        );
    }
}
