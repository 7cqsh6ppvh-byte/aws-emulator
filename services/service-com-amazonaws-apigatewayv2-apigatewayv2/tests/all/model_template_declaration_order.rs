// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the ORDER and the SAMPLE VALUES a generated mapping template
//! describes a model's payload with.
//!
//! The rule these cases assert: **the template `GetModelTemplate` generates lists an
//! object's properties in the order the model's own JSON Schema DOCUMENT declares them —
//! never a re-ordering of it — and fills each property's value slot with the value the
//! schema states for that property (an `enum` entry, a `default`) or, where it states
//! none, the placeholder of the JSON type it declares.** The operation's output is the
//! template text alone (`smithy_query(query="operation", operation="GetModelTemplate")`:
//! output member `Value`, jsonName `value`, target `__string`, documented only as "The
//! template value"), so the order and the sample values are the whole of what a caller
//! reads; the placeholders are the ones the recorded generations show (`foo` for a string,
//! `42` for a number, `true` for a boolean).
//!
//! The rows span what the rule generalises over: how the declared order relates to a
//! sorted one (reversed, interleaved, already sorted, one property, many more properties
//! than a sort could coincide with), where the object sits (at the root, nested inside a
//! property, inside the elements of an array, behind a `$ref`), how the schema states a
//! sample value, and the JSON type each property declares. The recorded step that filed
//! the issue — one model whose schema declares a number, a boolean, an array of strings
//! and a nested object, in that order — is the second row of the first table.
//!
//! Every schema here is sent as the TEXT a caller submits (`CreateModel$Schema` is a
//! string), because the declared order is a property of that text: a schema built through
//! a sorted map would carry no order to assert.

use serde_json::json;

use crate::api_lifecycle::{as_str, call, emulator};

/// The line a generated template opens with.
const PREAMBLE: &str = "#set($inputRoot = $input.path('$'))";

/// Create one WebSocket api — the protocol type whose routes reference models — and answer
/// its `ApiId`.
async fn api(emulator: &smithy_server_runtime::MultiServiceRouter) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({
            "name": "declaration-order-api",
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

/// The template generated for a model of `api_id` created with `schema` as its text.
async fn generated(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    api_id: &str,
    case: &str,
    name: &str,
    schema: &str,
) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/models"),
        Some(json!({ "name": name, "contentType": "application/json", "schema": schema })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateModel, got {status} {created}"
    );
    let model_id = as_str(&created, "modelId");
    let (status, body) = call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/models/{model_id}/template"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetModelTemplate, got {status} {body}"
    );
    let value = as_str(&body, "value");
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
    let emulator = emulator();
    let api_id = api(&emulator).await;

    // Twelve properties named so a sort is a DIFFERENT order from the declared one
    // (`p9` sorts after `p10`), which no coincidence of the two can pass.
    let many_declared: Vec<String> = (0..12).map(|index| format!("p{index}")).collect();
    let many: String = format!(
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
            // The recorded schema's shape: a number, a boolean, an array of strings and a
            // nested object, declared in an order that is neither sorted nor its reverse.
            "a number, a boolean, an array and a nested object",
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
            "properties already in sorted order",
            r#"{ "type": "object",
                 "properties": {
                   "alpha": { "type": "string" },
                   "beta": { "type": "string" }
                 } }"#
                .to_string(),
            vec!["alpha", "beta"],
        ),
        (
            "one property only",
            r#"{ "type": "object", "properties": { "only": { "type": "string" } } }"#.to_string(),
            vec!["only"],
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
            // Draft-04 section 7: the referenced schema is what the instance must satisfy,
            // and its own declared order is the one the sample carries.
            "an object stated by a reference into the document",
            r##"{ "$schema": "http://json-schema.org/draft-04/schema#",
                 "type": "object",
                 "properties": { "pet": { "$ref": "#/definitions/Pet" } },
                 "definitions": { "Pet": { "type": "object", "properties": {
                   "name": { "type": "string" },
                   "age": { "type": "integer" },
                   "Breed": { "type": "string" }
                 } } } }"##
                .to_string(),
            vec!["pet", "name", "age", "Breed"],
        ),
        (
            // Section 5.5.3: an instance satisfying `allOf` satisfies every subschema, so
            // the sample describes all of them — the schema's OWN properties where it
            // declares them, then each subschema's beside them.
            "a schema composed with allOf of a subschema declaring properties",
            r#"{ "type": "object",
                 "properties": { "own": { "type": "string" } },
                 "allOf": [{ "type": "object", "properties": {
                   "also": { "type": "string" },
                   "and": { "type": "integer" }
                 } }] }"#
                .to_string(),
            vec!["own", "also", "and"],
        ),
        (
            "more properties than a sort could coincide with",
            many,
            many_names,
        ),
    ];

    for (index, (case, schema, declared)) in rows.into_iter().enumerate() {
        let template = generated(
            &emulator,
            &api_id,
            case,
            &format!("Ordered{index}"),
            &schema,
        )
        .await;
        let named = named_in_order(&template, &declared);
        assert_eq!(
            named, declared,
            "case {case:?}: expected the declared order {declared:?}, got {named:?} in \
             {template:?}"
        );
    }
}

#[tokio::test]
async fn every_property_carries_the_sample_its_schema_states_or_its_declared_types() {
    let emulator = emulator();
    let api_id = api(&emulator).await;

    // The rows span how a property's sample is decided: the placeholder of each JSON type
    // the schema declares (string, integer, number, boolean, null), the value an `enum`
    // restricts the instance to (draft-04 section 5.5.1), the `default` it supplies
    // (section 6.2) — including one that is itself a document — and a union naming a type
    // (section 5.5.2).
    let rows: &[(&str, &str, &str)] = &[
        ("a string", r#"{ "type": "string" }"#, "\"foo\""),
        ("an integer", r#"{ "type": "integer" }"#, "42"),
        ("a number", r#"{ "type": "number" }"#, "42.0"),
        ("a boolean", r#"{ "type": "boolean" }"#, "true"),
        ("null", r#"{ "type": "null" }"#, "null"),
        (
            "an integer stated by a default",
            r#"{ "type": "integer", "default": 7 }"#,
            "7",
        ),
        (
            "a number stated by a default",
            r#"{ "type": "number", "default": 1.5 }"#,
            "1.5",
        ),
        (
            "a string stated by a default",
            r#"{ "type": "string", "default": "set" }"#,
            "\"set\"",
        ),
        (
            "a boolean stated by a default of false",
            r#"{ "type": "boolean", "default": false }"#,
            "false",
        ),
        (
            "a value an enum restricts to one of a set",
            r#"{ "enum": ["OPEN", "CLOSED"] }"#,
            "\"OPEN\"",
        ),
        (
            "an integer an enum restricts to one of a set",
            r#"{ "enum": [7, 8] }"#,
            "7",
        ),
        (
            "a union naming a type beside null",
            r#"{ "type": ["integer", "null"] }"#,
            "42",
        ),
        (
            "a schema that declares nothing at all",
            r#"{ "description": "anything" }"#,
            "null",
        ),
    ];

    for (index, (case, property, sample)) in rows.iter().enumerate() {
        let template = generated(
            &emulator,
            &api_id,
            case,
            &format!("Sample{index}"),
            &format!("{{ \"type\": \"object\", \"properties\": {{ \"member\": {property} }} }}"),
        )
        .await;
        let expected = format!("{PREAMBLE}\n{{\n  \"member\" : {sample}\n}}");
        assert_eq!(
            template, expected,
            "case {case:?}: expected {expected:?}, got {template:?}"
        );
    }
}

/// The whole template of the recorded shape, asserted byte for byte: the order, the
/// samples and the Velocity skeleton the array is mapped by, in one document.
#[tokio::test]
async fn the_whole_generated_document_is_the_schemas_own_structure() {
    let emulator = emulator();
    let api_id = api(&emulator).await;

    let template = generated(
        &emulator,
        &api_id,
        "a number, a boolean, an array and a nested object",
        "Whole",
        r#"{ "type": "object",
             "properties": {
               "n": { "type": "integer" },
               "b": { "type": "boolean" },
               "tags": { "type": "array", "items": { "type": "string" } },
               "inner": { "type": "object", "properties": { "s": { "type": "string" } } }
             } }"#,
    )
    .await;

    let expected = [
        PREAMBLE,
        "{",
        "  \"n\" : 42,",
        "  \"b\" : true,",
        "  \"tags\" : [",
        "##TODO: Update this foreach loop to reference array from input json",
        "#foreach($elem in $inputRoot.TODO)",
        " \"foo\" ",
        "#if($foreach.hasNext),#end",
        "#end",
        "],",
        "  \"inner\" : {",
        "    \"s\" : \"foo\"",
        "  }",
        "}",
    ]
    .join("\n");
    assert_eq!(
        template, expected,
        "case \"the whole document\": expected {expected:?}, got {template:?}"
    );

    // The generation reads the store and writes nothing, so asking again answers the same
    // document: the order is the stored schema's, not one call's.
    let (status, body) = call(
        &emulator,
        "GET",
        &format!("/v2/apis/{api_id}/models"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"the model survives the generation\": expected 200 from GetModels, got \
         {status} {body}"
    );
    let model_id = as_str(&body["items"][0], "modelId");
    let (status, again) = call(
        &emulator,
        "GET",
        &format!("/v2/apis/{api_id}/models/{model_id}/template"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"a second generation\": expected 200, got {status} {again}"
    );
    assert_eq!(
        as_str(&again, "value"),
        template,
        "case \"a second generation\": expected the same document, got {:?}",
        as_str(&again, "value")
    );
}
