// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the refusal a LAYER NAME outside the layer-name grammar gets.
//!
//! The rule under test: a `@pattern` constraint clause quotes the regular expression the
//! SERVICE publishes for the refused member's shape, and the layer-name member every layer
//! operation takes has TWO readings in this model
//! (`smithy_query(query="shape",shape="LayerName,LayerNameOrArn")`): `LayerName`, a name of at
//! most 140 characters whose alternation writes each branch's run unbounded with the group
//! around the ARN branch, and `LayerNameOrArn`, a name OR a layer ARN of at most 2048
//! characters whose alternation splices the 140-character bound into both branches. WHICH of
//! the two an operation holds the member to is the operation's own, and the recorded answers
//! are what say so: the operations that READ a layer's versions — `GetLayerVersion` and
//! `ListLayerVersions` — answer the first reading, the unbounded spelling with a
//! name past 140 characters refused for that BOUND, while every other layer operation answers
//! the reading its input member TARGETS, quoting the model's own text, where a name past 140
//! characters breaks that text's bounded runs and so earns the grammar clause (see
//! `src/service/published_patterns.rs`).
//!
//! The rows differ along what the rule generalises over: the OPERATION the member was carried
//! to (each layer operation that takes it, in both of its HTTP bindings) and the VALUE refused
//! (a name carrying a character the grammar admits in no position, a name carrying a dot, an
//! ARN of another service, and a name past the 140-character bound), so the clause is read for
//! every entry point rather than for the one a report cited.

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::function_lifecycle::{json_call, router_on, Answer};

/// The expression a clause about a layer name quotes for an operation that holds the member to
/// the 140-character reading. Source: `src/service/published_patterns.rs`, whose own unit tests
/// pin that both spellings describe one grammar.
const PUBLISHED_LAYER_NAME_PATTERN: &str = r"(arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]+)|[a-zA-Z0-9-_]+";

/// The expression a clause quotes for an operation that holds the member to the reading it
/// TARGETS: the model's own text for `LayerNameOrArn`, without the whole-value `^`/`$` pair
/// every clause of this service drops.
const MODEL_LAYER_NAME_PATTERN: &str = r"(arn:(aws[a-zA-Z-]*)?:lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\d{1}:\d{12}:layer:[a-zA-Z0-9-_]{1,140}|[a-zA-Z0-9-_]{1,140})";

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
async fn every_layer_operation_quotes_the_layer_name_expression_it_reads() {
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
                 constraint: Member must satisfy regular expression pattern: {}",
                refused.quoted,
                quoted_for(entry.operation)
            );
            assert_eq!(
                stated, expected,
                "case {case:?}: expected the clause {expected:?}, got {stated:?}"
            );
        }
    }
}

/// The operations whose validator holds the layer-name member to the 140-character reading,
/// which the recorded answers name (`src/service/published_patterns.rs`): the two that READ a
/// layer's versions.
const READ_THE_BOUNDED_LAYER_NAME: [&str; 2] = ["GetLayerVersion", "ListLayerVersions"];

/// Whether `operation` holds the member to that reading.
fn reads_the_bounded_layer_name(operation: &str) -> bool {
    READ_THE_BOUNDED_LAYER_NAME.contains(&operation)
}

/// The expression `operation`'s clause about a layer name quotes.
fn quoted_for(operation: &str) -> &'static str {
    match reads_the_bounded_layer_name(operation) {
        true => PUBLISHED_LAYER_NAME_PATTERN,
        false => MODEL_LAYER_NAME_PATTERN,
    }
}

/// The number of characters the 140-character reading bounds a layer name at. Source: the
/// `LayerName` shape (`smithy_query(query="shape",shape="LayerName")`, "len 1..140").
const LAYER_NAME_LENGTH: usize = 140;

#[tokio::test]
async fn every_layer_operation_states_the_requirement_its_reading_bounds_a_long_name_by() {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let router = router_on(&engine);

    // One character past the bound, and far past it: the reading the operation holds the
    // member to decides WHICH requirement a name past 140 characters broke — that reading's
    // own `@length` where it publishes one, and the bounded runs of the model's grammar
    // otherwise.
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
            let requirement = match reads_the_bounded_layer_name(entry.operation) {
                true => {
                    format!("Member must have length less than or equal to {LAYER_NAME_LENGTH}")
                }
                false => format!(
                    "Member must satisfy regular expression pattern: {MODEL_LAYER_NAME_PATTERN}"
                ),
            };
            let expected = format!(
                "1 validation error detected: Value '{name}' at 'layerName' failed to satisfy \
                 constraint: {requirement}"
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
    // 140-character bound, and a layer ARN of this Region — none of them refused for its FORM,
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
