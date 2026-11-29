// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the ORDER a generated mapping template describes a model's payload
//! in, for the REST gateway.
//!
//! The rule these cases assert: **the template `GetModelTemplate` generates lists an
//! object's properties in the order the model's own JSON Schema DOCUMENT declares them —
//! never a re-ordering of it — and a flattened read, which inlines the models a schema
//! references, changes the references and not that order.** The operation's output is the
//! template text alone (`smithy_query(query="operation", operation="GetModelTemplate")`:
//! output member `value`, target `String`), so the order is the whole of what a caller
//! reads it for; the sibling gateway's suite
//! (`service-com-amazonaws-apigatewayv2-apigatewayv2/tests/all/model_template_declaration_order.rs`)
//! holds the same rule from the recorded step that filed it, and both generate through the
//! one reading of that schema language.
//!
//! The rows span what the rule generalises over: how the declared order relates to a sorted
//! one (reversed, interleaved, more properties than a sort could coincide with), where the
//! object sits (at the root, nested, inside an array's elements, behind a reference to
//! another model of the API), and whether the document is read as stored or flattened.
//!
//! Every schema here is sent as the TEXT a caller submits (`CreateModel$schema` is a
//! string), because the declared order is a property of that text: a schema built through a
//! sorted map would carry no order to assert.

use serde_json::json;

use crate::models::{created_model, get_model};
use crate::rest_api_lifecycle::{create_api, Gateway};

/// The line a generated template opens with.
const PREAMBLE: &str = "#set($inputRoot = $input.path('$'))";

/// Create the model `name` of `api` with `schema` as its text, and answer the template
/// `GetModelTemplate` generates from it.
async fn generated(gateway: &Gateway, api: &str, case: &str, name: &str, schema: &str) -> String {
    created_model(
        gateway,
        api,
        case,
        json!({ "name": name, "contentType": "application/json", "schema": schema }),
    )
    .await;
    let answer = gateway
        .call(
            "GET",
            &format!("/restapis/{api}/models/{name}/default_template"),
            None,
        )
        .await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from GetModelTemplate, got {} with {:?}",
        answer.status, answer.body
    );
    let value = answer.body["value"].as_str().unwrap_or_default().to_string();
    assert!(
        value.starts_with(PREAMBLE),
        "case {case:?}: expected the template to open with {PREAMBLE:?}, got {value:?}"
    );
    value
}

/// The names `template` writes, in the order it writes them, restricted to `declared` — so
/// a sample value that happens to be a string is no name.
fn named_in_order<'text>(template: &'text str, declared: &[&str]) -> Vec<&'text str> {
    template
        .match_indices('"')
        .map(|(at, _)| at)
        .collect::<Vec<usize>>()
        .chunks(2)
        .filter_map(|quotes| match quotes {
            [open, close] => template.get(open + 1..*close),
            _ => None,
        })
        .filter(|read| declared.contains(read))
        .collect()
}

#[tokio::test]
async fn a_generated_template_lists_the_properties_in_the_order_the_schema_declares_them() {
    let gateway = Gateway::new();
    let (api, _root) = create_api(&gateway, "model-template-order").await;

    // Twelve properties named so a sort is a DIFFERENT order from the declared one
    // (`p9` sorts after `p10`), which no coincidence of the two can pass.
    let many_declared: Vec<String> = (0..12).map(|index| format!("p{index}")).collect();
    let many = format!(
        "{{ \"type\": \"object\", \"properties\": {{ {} }} }}",
        many_declared
            .iter()
            .map(|name| format!("\"{name}\": {{ \"type\": \"string\" }}"))
            .collect::<Vec<String>>()
            .join(", ")
    );
    let many_names: Vec<&str> = many_declared.iter().map(String::as_str).collect();

    let rows: Vec<(&str, String, Vec<&str>)> = vec![
        (
            "properties declared in reverse of sorted order",
            r#"{ "$schema": "http://json-schema.org/draft-04/schema#",
                 "title": "Reversed",
                 "type": "object",
                 "properties": {
                   "zone": { "type": "string" },
                   "mode": { "type": "integer" },
                   "alias": { "type": "boolean" }
                 } }"#
                .to_string(),
            vec!["zone", "mode", "alias"],
        ),
        (
            "properties declared in an order that is neither sorted nor its reverse",
            r#"{ "type": "object",
                 "properties": {
                   "n": { "type": "integer" },
                   "b": { "type": "boolean" },
                   "tags": { "type": "array", "items": { "type": "string" } },
                   "inner": { "type": "object", "properties": { "s": { "type": "string" } } }
                 } }"#
                .to_string(),
            vec!["n", "b", "tags", "inner"],
        ),
        (
            "a nested object's own properties",
            r#"{ "type": "object", "properties": {
                   "outer": { "type": "object", "properties": {
                     "third": { "type": "string" },
                     "second": { "type": "string" },
                     "first": { "type": "string" }
                   } }
                 } }"#
            .to_string(),
            vec!["outer", "third", "second", "first"],
        ),
        (
            "the object an array declares its elements by",
            r#"{ "type": "array", "items": { "type": "object", "properties": {
                   "zone": { "type": "string" },
                   "alias": { "type": "string" }
                 } } }"#
                .to_string(),
            vec!["zone", "alias"],
        ),
        (
            "more properties than a sort could coincide with",
            many,
            many_names,
        ),
    ];

    for (index, (case, schema, declared)) in rows.into_iter().enumerate() {
        let template = generated(&gateway, &api, case, &format!("Ordered{index}"), &schema).await;
        let named = named_in_order(&template, &declared);
        assert_eq!(
            named, declared,
            "case {case:?}: expected the declared order {declared:?}, got {named:?} in \
             {template:?}"
        );
    }
}

/// A schema that REFERENCES another model of the API is generated from with that model's
/// schema inlined, and the referenced document's own declared order is what the sample
/// carries — the inlining resolves references, it does not re-order members.
#[tokio::test]
async fn an_inlined_model_reference_keeps_the_referenced_documents_order() {
    let gateway = Gateway::new();
    let (api, _root) = create_api(&gateway, "model-template-order-references").await;

    // The reference form API Gateway addresses another model of the same API by: the
    // model's own URL under the API that holds it.
    let reference = format!("https://apigateway.amazonaws.com/restapis/{api}/models/Leg");

    created_model(
        &gateway,
        &api,
        "the referenced model",
        json!({
            "name": "Leg",
            "contentType": "application/json",
            "schema": r#"{ "type": "object", "properties": {
                "zone": { "type": "string" },
                "mode": { "type": "integer" },
                "alias": { "type": "boolean" }
            } }"#,
        }),
    )
    .await;

    let declared = ["front", "zone", "mode", "alias"];
    let template = generated(
        &gateway,
        &api,
        "a referenced property",
        "Referencing",
        &format!(
            "{{ \"type\": \"object\", \"properties\": {{ \"front\": {{ \"$ref\": \"{reference}\" }} }} }}"
        ),
    )
    .await;
    let named = named_in_order(&template, &declared);
    assert_eq!(
        named,
        declared,
        "case \"a referenced property\": expected the declared order {declared:?}, got \
         {named:?} in {template:?}"
    );

    // The same inlining a FLATTENED read reports: the references are resolved, every
    // object's members stay where the documents declared them.
    let read = get_model(&gateway, &api, "Referencing", true).await;
    assert_eq!(
        read.status, 200,
        "case \"a flattened read\": expected 200 from GetModel, got {} with {:?}",
        read.status, read.body
    );
    let flattened = read.body["schema"].as_str().unwrap_or_default();
    // Read as the POSITIONS of the member names in the reported document: the referenced
    // model's three properties are inlined under `front`, in its own declared order.
    let places: Vec<Option<usize>> = ["front", "zone", "mode", "alias"]
        .iter()
        .map(|name| flattened.find(&format!("\"{name}\"")))
        .collect();
    assert!(
        places.windows(2).all(|pair| match pair {
            [Some(first), Some(next)] => first < next,
            _ => false,
        }),
        "case \"a flattened read\": expected front, zone, mode, alias in that order, got \
         places {places:?} in {flattened:?}"
    );
}
