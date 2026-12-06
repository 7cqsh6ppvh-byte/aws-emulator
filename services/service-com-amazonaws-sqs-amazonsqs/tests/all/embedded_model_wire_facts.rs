// SPDX-License-Identifier: CC0-1.0

//! What this crate's build puts into the binary for the model readings `service` makes, and
//! that a served refusal still names its class out of it.
//!
//! RULE under test: **a crate that reads a fact off its own Smithy model at run time embeds
//! that model's FACTS — every shape it declares, with its type, its members and its wire
//! traits — and none of the entries nothing in the crate reads: the documentation written
//! for a human reader of the API, its examples, its external links, and the endpoint and
//! smoke test cases a code generator is given.** Those entries are most of a published AWS
//! model's bytes and no served request consults one, so the crate includes the facts-only
//! copy its build script writes rather than the file itself.
//!
//! The two halves are asserted here together, because either alone would pass a build that
//! broke the other:
//! - the COPY is held against the model file this crate ships, which still carries the
//!   prose: every shape of every kind a request is bound by is still there, every dropped
//!   entry is gone, and the copy is smaller for it;
//! - the ANSWER a refusal states still names its class out of that copy, over the wire.
//!   `awsQueryCompatible` makes this service name a class twice — the body's `__type` is the
//!   error shape's id and the `x-amzn-query-error` header reports its LEGACY query code —
//!   and both come from the model, so a copy that lost a trait shows up as a renamed class.
//!   The rows differ in where the code comes from: one class whose `awsQueryError` the model
//!   BINDS to a code that is not the shape's name, and one the model leaves unbound, so the
//!   shape's own name is the code. Every expected value is read out of the shipped model
//!   file here, not written down.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use super::support::{
    call_in_query_mode, create_ok, emulator, error_shape, header_of, QUERY_ERROR_HEADER,
};

/// The copy this crate's build script wrote for `service` to read: the model's wire facts.
const EMBEDDED: &str = include_str!(concat!(
    env!("OUT_DIR"),
    "/com-amazonaws-sqs-amazonsqs.json"
));

/// The model file this crate ships and is generated from, prose and all.
const SHIPPED: &str = include_str!("../../smithy-model/com-amazonaws-sqs-amazonsqs.json");

/// The trait a model binds an error shape's legacy query code with, and the member of it
/// holding the code
/// (`smithy_query(query="shape",shape="QueueDoesNotExist",
/// model_path="services/service-com-amazonaws-sqs-amazonsqs/smithy-model/com-amazonaws-sqs-amazonsqs.json")`).
const QUERY_ERROR_TRAIT: &str = "aws.protocols#awsQueryError";
const QUERY_ERROR_TRAIT_CODE: &str = "code";

/// The fault side this service reports for a refusal the CALLER caused.
const SENDER_FAULT: &str = "Sender";

/// `value` with every entry whose key is one of `keys` removed — the independent reading the
/// embedded copy is held against.
fn removed(value: &Value, keys: &[&str]) -> Value {
    match value {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(name, _)| !keys.contains(&name.as_str()))
                .map(|(name, held)| (name.clone(), removed(held, keys)))
                .collect(),
        ),
        Value::Array(held) => Value::Array(held.iter().map(|one| removed(one, keys)).collect()),
        _ => value.clone(),
    }
}

/// The shape ids `model` declares of `kind`.
fn shapes_of_kind(model: &Value, kind: &str) -> BTreeSet<String> {
    model["shapes"]
        .as_object()
        .expect("a Smithy model declares its shapes")
        .iter()
        .filter(|(_, shape)| shape.get("type").and_then(Value::as_str) == Some(kind))
        .map(|(id, _)| id.clone())
        .collect()
}

/// The shape id the shipped model declares for the error class whose local name is `local`.
fn shape_id_of(local: &str) -> String {
    let model: Value = serde_json::from_str(SHIPPED).expect("the shipped model is a document");
    let suffix = format!("#{local}");
    model["shapes"]
        .as_object()
        .expect("a Smithy model declares its shapes")
        .keys()
        .find(|id| id.ends_with(&suffix))
        .unwrap_or_else(|| panic!("the model declares no shape named {local}"))
        .clone()
}

/// The LEGACY query code the shipped model states for the error class whose local name is
/// `local`: the `awsQueryError` code the model binds, and the shape's own name where the
/// model leaves that binding unstated.
fn legacy_query_code_of(local: &str) -> String {
    let model: Value = serde_json::from_str(SHIPPED).expect("the shipped model is a document");
    let shape = &model["shapes"][shape_id_of(local)];
    shape["traits"][QUERY_ERROR_TRAIT][QUERY_ERROR_TRAIT_CODE]
        .as_str()
        .unwrap_or(local)
        .to_string()
}

#[test]
fn the_embedded_copy_is_this_services_model_without_the_entries_nothing_here_reads() {
    let keys = smithy_model_embed::dropped_for_wire_facts();
    let shipped: Value = serde_json::from_str(SHIPPED).expect("the shipped model is a document");
    let embedded: Value = serde_json::from_str(EMBEDDED).expect("the embedded copy parses");

    assert!(
        embedded == removed(&shipped, &keys),
        "expected the shipped model without the dropped entries, got a copy that differs"
    );
    for kind in ["operation", "structure", "union", "enum", "list", "map"] {
        assert_eq!(
            shapes_of_kind(&embedded, kind),
            shapes_of_kind(&shipped, kind),
            "case {kind:?}: expected every {kind} the model declares"
        );
    }
    for key in &keys {
        let quoted = format!("\"{key}\":");
        assert!(
            !EMBEDDED.contains(&quoted),
            "case {key:?}: expected no {key} entry in the embedded copy"
        );
    }
    assert!(
        EMBEDDED.len() < SHIPPED.len(),
        "expected a copy smaller than the model's {} bytes, got {}",
        SHIPPED.len(),
        EMBEDDED.len()
    );
    // The trait the error rows below are answered out of survived the drop.
    assert!(
        EMBEDDED.contains(&format!("\"{QUERY_ERROR_TRAIT}\":")),
        "expected the legacy query-code bindings kept in the embedded copy"
    );
}

/// One refused call: where the model takes its legacy query code from, the request, and the
/// error class the answer must name.
struct Row {
    name: &'static str,
    /// Whether the model BINDS this class's `awsQueryError` code or leaves it unbound.
    bound: bool,
    operation: &'static str,
    body: Value,
    /// The local name of the error shape this service's model declares for the refusal.
    class: &'static str,
}

#[tokio::test]
async fn a_refusal_names_the_class_the_embedded_copy_declares() {
    let router = emulator();
    // One queue, so the attribute row is refused by the name it sent and not by resolution.
    let url = create_ok(&router, "embedded-model-facts", &json!({})).await;

    let rows = vec![
        Row {
            name: "a queue nothing created",
            bound: true,
            operation: "GetQueueUrl",
            body: json!({ "QueueName": "embedded-model-facts-absent" }),
            class: "QueueDoesNotExist",
        },
        Row {
            name: "an attribute name the model declares nowhere",
            bound: false,
            operation: "SetQueueAttributes",
            body: json!({ "QueueUrl": url, "Attributes": { "NotAnAttribute": "1" } }),
            class: "InvalidAttributeName",
        },
    ];

    for row in &rows {
        let Row {
            name,
            bound,
            operation,
            body,
            class,
        } = row;
        let shape_id = shape_id_of(class);
        let code = legacy_query_code_of(class);
        assert_eq!(
            code != *class,
            *bound,
            "case {name:?}: expected the model to {} this class's legacy code, got {code:?}",
            if *bound { "bind" } else { "leave unbound" }
        );

        let (status, headers, parsed) = call_in_query_mode(&router, operation, body).await;
        assert_eq!(
            status, 400,
            "case {name:?}: expected 400, got {status} with {parsed}"
        );
        assert_eq!(
            error_shape(&parsed),
            shape_id,
            "case {name:?}: expected the body to name the shape id the model declares, got \
             {parsed}"
        );
        assert_eq!(
            header_of(&headers, QUERY_ERROR_HEADER),
            Some(format!("{code};{SENDER_FAULT}")),
            "case {name:?}: expected the legacy code the model states, got {headers:?}"
        );
    }
}
