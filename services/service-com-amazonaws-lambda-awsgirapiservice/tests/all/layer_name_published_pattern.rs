// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the refusal a LAYER NAME outside the layer-name grammar gets.
//!
//! The rule under test: a `@pattern` constraint clause quotes the regular expression the
//! SERVICE publishes for the refused member's shape, which for the layer-name member every
//! layer operation takes (`smithy_query(query="operation", operation="GetLayerVersion")`:
//! `LayerName` targeting `LayerNameOrArn`) is the alternation of a layer ARN and a bare layer
//! name with each branch's run written unbounded and the group around the ARN branch — not the
//! bound-spliced spelling this crate's model snapshot writes for the same language (see
//! `src/service/published_patterns.rs`). One expression, whichever operation refused and
//! whatever value it refused, because the clause is a property of the member's shape.
//!
//! The rows differ along what the rule generalises over: the OPERATION the member was carried
//! to (each layer operation that takes it, in both of its HTTP bindings) and the VALUE refused
//! (a name carrying a character the grammar admits in no position, a name carrying a dot, and
//! an ARN of another service), so the clause is read for every entry point rather than for the
//! one a report cited.
//!
//! Beside the grammar the service publishes a BOUND of 140 characters for the same member, so a
//! name the grammar admits and the bound does not is refused for the bound — pinned here over
//! the same operations, with the bound itself and one character under it served.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{json_call, router_on, Answer};

/// The expression a clause about a layer name quotes, as the service publishes it. Source:
/// `src/service/published_patterns.rs`, whose own unit tests pin that both spellings describe
/// one grammar.
const PUBLISHED_LAYER_NAME_PATTERN: &str = r"(arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+";

/// One request that carries a layer name: what a failing assertion calls it, the method, and
/// the path with the name substituted for `{name}`.
struct Entry {
    operation: &'static str,
    method: &'static str,
    uri: &'static str,
    body: fn() -> Value,
}

/// No body at all, for the operations whose binding carries none.
fn no_body() -> Value {
    Value::Null
}

/// A `PublishLayerVersion` body: `Content` is `@required`, so the request has to carry one for
/// the refusal to be about the layer name.
fn publish_body() -> Value {
    json!({ "Content": { "ZipFile": "" } })
}

/// An `AddLayerVersionPermission` body, whose members are all `@required`.
fn permission_body() -> Value {
    json!({ "StatementId": "grant", "Action": "lambda:GetLayerVersion", "Principal": "*" })
}

/// Every operation of this service that takes a layer name
/// (`smithy_query(query="digest")`: the `/2018-10-31/layers/{LayerName}/…` bindings).
fn entries() -> Vec<Entry> {
    vec![
        Entry {
            operation: "GetLayerVersion",
            method: "GET",
            uri: "/2018-10-31/layers/{name}/versions/1",
            body: no_body,
        },
        Entry {
            operation: "ListLayerVersions",
            method: "GET",
            uri: "/2018-10-31/layers/{name}/versions",
            body: no_body,
        },
        Entry {
            operation: "PublishLayerVersion",
            method: "POST",
            uri: "/2018-10-31/layers/{name}/versions",
            body: publish_body,
        },
        Entry {
            operation: "DeleteLayerVersion",
            method: "DELETE",
            uri: "/2018-10-31/layers/{name}/versions/1",
            body: no_body,
        },
        Entry {
            operation: "GetLayerVersionPolicy",
            method: "GET",
            uri: "/2018-10-31/layers/{name}/versions/1/policy",
            body: no_body,
        },
        Entry {
            operation: "AddLayerVersionPermission",
            method: "POST",
            uri: "/2018-10-31/layers/{name}/versions/1/policy",
            body: permission_body,
        },
        Entry {
            operation: "RemoveLayerVersionPermission",
            method: "DELETE",
            uri: "/2018-10-31/layers/{name}/versions/1/policy/grant",
            body: no_body,
        },
    ]
}

/// One refused value: what a failing assertion calls it, the name as the request CARRIES it in
/// the path, and the name as the clause quotes it back.
struct Refused {
    case: &'static str,
    in_path: &'static str,
    quoted: &'static str,
}

/// The values the grammar admits in no position, each in a different way.
fn refused_values() -> Vec<Refused> {
    vec![
        Refused {
            case: "a name carrying a space and a bang",
            in_path: "bad%20layer%21",
            quoted: "bad layer!",
        },
        Refused {
            case: "a name carrying a dot",
            in_path: "shared.helpers",
            quoted: "shared.helpers",
        },
        Refused {
            case: "an ARN of another service",
            in_path: "arn%3Aaws%3As3%3A%3A%3Alayer%3Ashared",
            quoted: "arn:aws:s3:::layer:shared",
        },
    ]
}

/// The `message` member of a refusal body.
fn message(case: &str, answered: &Answer) -> String {
    answered
        .json()
        .get("message")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: expected a message member, got {}",
                String::from_utf8_lossy(&answered.body)
            )
        })
}

#[tokio::test]
async fn every_layer_operation_quotes_the_published_layer_name_expression() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router: MultiServiceRouter = router_on(&engine);

    for entry in entries() {
        for refused in refused_values() {
            let case = format!("{} with {}", entry.operation, refused.case);
            let uri = entry.uri.replace("{name}", refused.in_path);
            let answered = json_call(&router, entry.method, &uri, &(entry.body)()).await;
            assert_eq!(
                answered.status,
                400,
                "case {case:?}: expected HTTP 400, got {} {}",
                answered.status,
                String::from_utf8_lossy(&answered.body)
            );
            let stated = message(&case, &answered);
            let expected = format!(
                "1 validation error detected: Value '{}' at 'layerName' failed to satisfy \
                 constraint: Member must satisfy regular expression pattern: \
                 {PUBLISHED_LAYER_NAME_PATTERN}",
                refused.quoted
            );
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the clause {expected:?}, got {stated:?}"
            );
        }
    }
}

/// The number of characters the service bounds a layer name at. Source: the `LayerName` entry
/// under `## Input` in `src/ops/get_layer_version.rs` ("len 1..140").
const LAYER_NAME_LENGTH: usize = 140;

#[tokio::test]
async fn every_layer_operation_states_the_published_bound_for_a_name_past_it() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    // One character past the bound, and far past it, in both forms the grammar admits: the
    // bound is a property of the member, so the clause is the same for a bare name and for a
    // layer ARN.
    let long_name = "a".repeat(LAYER_NAME_LENGTH + 1);
    let longer_name = "b".repeat(LAYER_NAME_LENGTH * 3);
    for entry in entries() {
        for (form, name) in [
            ("one character past the bound", long_name.clone()),
            ("far past the bound", longer_name.clone()),
        ] {
            let case = format!("{} with a name {form}", entry.operation);
            let uri = entry.uri.replace("{name}", &name);
            let answered = json_call(&router, entry.method, &uri, &(entry.body)()).await;
            assert_eq!(
                answered.status,
                400,
                "case {case:?}: expected HTTP 400, got {} {}",
                answered.status,
                String::from_utf8_lossy(&answered.body)
            );
            let stated = message(&case, &answered);
            let expected = format!(
                "1 validation error detected: Value '{name}' at 'layerName' failed to satisfy \
                 constraint: Member must have length less than or equal to {LAYER_NAME_LENGTH}"
            );
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the clause {expected:?}, got {stated:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_layer_name_the_grammar_admits_is_not_refused_for_its_form() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    // Every form the alternation admits: a bare name, a one-character name, a name AT the
    // published bound, and a layer ARN of this Region — none of them refused for its FORM,
    // whatever the addressed layer's own state then says.
    for (case, name) in [
        ("a bare layer name", "shared-helpers".to_string()),
        ("a bare name of one character", "a".to_string()),
        ("a name at the published bound", "c".repeat(LAYER_NAME_LENGTH)),
        (
            "a layer ARN of this Region",
            format!(
                "arn:aws:lambda:{}:{}:layer:shared-helpers",
                crate::function_lifecycle::REGION,
                crate::function_lifecycle::ACCOUNT
            ),
        ),
    ] {
        let uri = format!(
            "/2018-10-31/layers/{}/versions",
            name.replace(':', "%3A")
        );
        let answered = json_call(&router, "GET", &uri, &Value::Null).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: expected the listing to be served, got {} {}",
            answered.status,
            String::from_utf8_lossy(&answered.body)
        );
    }
}
