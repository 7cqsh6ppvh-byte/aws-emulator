// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the JSON SCHEMA reading of a `JSON` `SchemaDefinition`: whether a
//! definition that IS JSON describes a schema document of that format.
//!
//! The rules under test:
//!
//! 1. A `JSON` definition is a schema document exactly when the META-SCHEMA of the JSON
//!    Schema dialect it declares accepts it as an instance — being JSON is not enough, since
//!    a schema document's keywords are themselves constrained (`type` names one of the seven
//!    instance types or a list of them, `properties` maps names to schemas, `required` lists
//!    distinct names, a bound carries a non-negative integer). A definition the meta-schema
//!    accepts is reported `Valid` true with no `Error`, and one it does not is reported
//!    `Valid` false — on HTTP 200, because this operation carries the outcome in
//!    `Valid`/`Error` rather than in an error
//!    (`smithy_query operation=CheckSchemaVersionValidity`).
//! 2. The `Error` is the validator's finding list as the registry states it: the whole list
//!    bracketed and comma-separated, each entry the JSON PATH of the offending keyword in the
//!    SUBMITTED definition followed by what the meta-schema wanted there — so the paths track
//!    the definition rather than being fixed text, and the definition itself is never echoed.
//! 3. It is the SAME reading a registry WRITE applies to the definition it stores: a
//!    `CreateSchema` or `RegisterSchemaVersion` carrying a definition this check reports
//!    invalid is refused with HTTP 400 `InvalidInputException` whose `Message` states that
//!    same reading inside the registry's refusal frame, and one it reports valid is stored
//!    and reads back.
//!
//! Suite 1 is a TABLE whose rows differ along what the rules generalise over: which keyword
//! of the vocabulary the document breaks, where in the document that keyword sits (the
//! document itself, a property, two levels down, an element of a list), how a path names the
//! step to it, and which dialect the document declares. Every call goes over the wire through
//! the shared [`crate::wire`] harness.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::schema_definition_parse_refusal::refusal;
use crate::wire::{call, emulator, error_code, error_message, ok};

/// What the validator states about a keyword that has to name one of the instance types and
/// carries something else: the dialect's own list of those types.
///
/// Source: the `simpleTypes` definition of the JSON Schema meta-schema — the seven instance
/// types, in the order the document lists them — which every dialect the registry documents
/// for this format declares `type` through.
const ENUMERATION: &str = "does not have a value in the enumeration [array, boolean, \
                           integer, null, number, object, string]";

/// What the validator states about the alternative `type` is declared through when neither
/// branch of it holds.
const ANY_OF: &str = "should be valid to any of the schemas array";

/// One row: what a failing assertion calls it, the definition, and the whole `Error` the
/// check reports for it — `None` for a definition that IS a schema document.
type Row = (&'static str, &'static str, Option<String>);

/// One finding, as a report states it: where the offending keyword sits, then what the
/// meta-schema wanted there.
fn at(path: &str, wanted: &str) -> String {
    format!("{path}: {wanted}")
}

/// The whole `Error` a report of `entries` carries: the list bracketed and comma-separated.
fn reported(entries: &[String]) -> Option<String> {
    Some(format!("[{}]", entries.join(", ")))
}

/// The two findings a `type` keyword at `path` earns by naming no instance type: the
/// enumeration it is outside, then the alternative it is declared through.
fn unknown_type(path: &str) -> Option<String> {
    reported(&[at(path, ENUMERATION), at(path, ANY_OF)])
}

/// The rows of rules 1 and 2, spanning the keywords a meta-schema constrains a schema
/// document with and the places in a document they sit.
fn definitions() -> Vec<Row> {
    vec![
        (
            "a draft-07 document whose property's type names no instance type",
            r#"{"$schema":"http://json-schema.org/draft-07/schema#","type":"object","properties":{"id":{"type":"notarealtype"}}}"#,
            unknown_type("$.properties.id.type"),
        ),
        (
            "the same fault at the document's own type keyword",
            r#"{"type":"notarealtype"}"#,
            unknown_type("$.type"),
        ),
        (
            "the same fault two levels down",
            r#"{"type":"object","properties":{"user":{"type":"object","properties":{"id":{"type":"notarealtype"}}}}}"#,
            unknown_type("$.properties.user.properties.id.type"),
        ),
        (
            "a property whose name a path quotes",
            r#"{"type":"object","properties":{"my field":{"type":"notarealtype"}}}"#,
            unknown_type("$.properties['my field'].type"),
        ),
        (
            "an Avro record document submitted as JSON",
            r#"{"type":"record","name":"User","fields":[{"name":"id","type":"string"}]}"#,
            unknown_type("$.type"),
        ),
        (
            "a type keyword listing a word that names no instance type",
            r#"{"type":["object","notarealtype"]}"#,
            reported(&[
                at("$.type", ENUMERATION),
                at("$.type[1]", ENUMERATION),
                at("$.type", ANY_OF),
            ]),
        ),
        (
            "properties carrying something that is no map of schemas",
            r#"{"type":"object","properties":"id"}"#,
            reported(&[at("$.properties", "string found, object expected")]),
        ),
        (
            "a required list carrying something that is no property name",
            r#"{"type":"object","required":["id",7]}"#,
            reported(&[at("$.required[1]", "integer found, string expected")]),
        ),
        (
            "a required list naming the same property twice",
            r#"{"type":"object","required":["id","id"]}"#,
            reported(&[at("$.required", "the items in the array must be unique")]),
        ),
        (
            "a length bound below the smallest one the vocabulary admits",
            r#"{"type":"string","minLength":-1}"#,
            reported(&[at("$.minLength", "must have a minimum value of 0")]),
        ),
        // The dialect is the document's own: the same fault is read against whichever of the
        // dialects the registry documents the definition declares.
        (
            "the same unknown type in a draft-06 document",
            r#"{"$schema":"http://json-schema.org/draft-06/schema#","type":"notarealtype"}"#,
            unknown_type("$.type"),
        ),
        (
            "the same unknown type in a draft-04 document",
            r#"{"$schema":"http://json-schema.org/draft-04/schema#","type":"notarealtype"}"#,
            unknown_type("$.type"),
        ),
        // Documents that ARE schema documents: the reading accepts the vocabulary, not just
        // one shape of document.
        (
            "a draft-07 document declaring a closed object",
            r#"{"$schema":"http://json-schema.org/draft-07/schema#","type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}"#,
            None,
        ),
        (
            "a document declaring no dialect",
            r#"{"type":"object","properties":{"id":{"type":"string"}}}"#,
            None,
        ),
        (
            "a document whose type keyword lists two instance types",
            r#"{"type":["object","null"]}"#,
            None,
        ),
        (
            "a document composing subschemas",
            r#"{"anyOf":[{"type":"object"},{"type":"null"}]}"#,
            None,
        ),
        ("the schema that admits every instance", "true", None),
    ]
}

/// Ask `CheckSchemaVersionValidity` about one `JSON` definition and return the whole answer.
async fn check(router: &MultiServiceRouter, definition: &str) -> Value {
    ok(
        router,
        "CheckSchemaVersionValidity",
        &json!({ "DataFormat": "JSON", "SchemaDefinition": definition }),
    )
    .await
}

/// Rules 1 and 2: the verdict follows the meta-schema of the document's dialect, and an
/// invalid document carries the validator's whole finding list in `Error`.
#[tokio::test]
async fn a_json_definition_is_judged_against_the_meta_schema_of_its_dialect() {
    let router = emulator();

    for (case, definition, expected) in definitions() {
        let answer = check(&router, definition).await;
        let valid = answer.get("Valid").and_then(Value::as_bool).unwrap_or(false);
        assert_eq!(
            valid,
            expected.is_none(),
            "case {case:?}: expected Valid {}, got {answer}",
            expected.is_none()
        );
        let error = answer
            .get("Error")
            .and_then(Value::as_str)
            .map(str::to_string);
        assert_eq!(
            error.as_deref(),
            expected.as_deref(),
            "case {case:?}: expected Error {expected:?}, got {error:?}"
        );
        if let Some(reading) = error {
            // The definition is never echoed into the reading: the path says where to look.
            assert!(
                !reading.contains(definition),
                "case {case:?}: the reading must withhold the definition, got {reading:?}"
            );
            // The modelled `SchemaValidationError` admits 1..5000 characters
            // (`smithy_query shape=SchemaValidationError`).
            assert!(
                (1..=5000).contains(&reading.chars().count()),
                "case {case:?}: the Error must fit the modelled length, got {} characters",
                reading.chars().count()
            );
        }
    }
}

/// Rule 3: the reading a check reports is the reading a WRITE of the same definition is
/// refused with — stated inside the registry's refusal frame — and a definition the check
/// reports valid is stored by that write and reads back through `GetSchemaVersion`.
#[tokio::test]
async fn a_write_of_such_a_definition_is_refused_with_the_same_reading() {
    let router = emulator();

    for (index, (case, definition, expected)) in definitions().into_iter().enumerate() {
        let schema = format!("json-meta-schema-{index}");
        let (status, body) = call(
            &router,
            "CreateSchema",
            &json!({
                "SchemaName": schema,
                "DataFormat": "JSON",
                "Compatibility": "NONE",
                "SchemaDefinition": definition,
            }),
        )
        .await;

        let Some(reading) = expected else {
            // A definition the check reports valid is stored, and the stored version reads
            // back the definition that was written.
            assert_eq!(
                status, 200,
                "case {case:?}: a definition the check admits must be stored, got {status} \
                 with {body}"
            );
            let version_id = body
                .get("SchemaVersionId")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: the create must report a SchemaVersionId, got {body}")
                })
                .to_string();
            let read = ok(
                &router,
                "GetSchemaVersion",
                &json!({ "SchemaVersionId": version_id }),
            )
            .await;
            assert_eq!(
                read.get("SchemaDefinition").and_then(Value::as_str),
                Some(definition),
                "case {case:?}: the stored version must read back the definition, got {read}"
            );
            continue;
        };

        assert_eq!(
            status, 400,
            "case {case:?}: a write of a definition the check refuses must be refused, got \
             {status} with {body}"
        );
        assert!(
            error_code(&body).contains("InvalidInputException"),
            "case {case:?}: expected InvalidInputException, got {body}"
        );
        let message = error_message(&body);
        let framed = refusal("JSON", &reading);
        assert_eq!(
            message, framed,
            "case {case:?}: expected {framed:?}, got {message:?}"
        );
        // A refused create stores nothing: the name it was refused for holds no schema set.
        let (status, read) = call(
            &router,
            "GetSchema",
            &json!({ "SchemaId": { "SchemaName": schema } }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: a refused create stores no schema set, got {status} with {read}"
        );
    }
}

/// Rule 3 for the other write: `RegisterSchemaVersion` of a definition that describes no
/// schema document is refused with the same reading, and the schema set it was submitted to
/// still holds only the version it held.
#[tokio::test]
async fn a_registration_of_such_a_definition_is_refused_with_the_same_reading() {
    let router = emulator();
    let schema = "json-meta-schema-registration";
    ok(
        &router,
        "CreateSchema",
        &json!({
            "SchemaName": schema,
            "DataFormat": "JSON",
            "Compatibility": "NONE",
            "SchemaDefinition": r#"{"type":"object","properties":{"id":{"type":"string"}}}"#,
        }),
    )
    .await;

    let definition = r#"{"type":"object","properties":{"id":{"type":"notarealtype"}}}"#;
    let answer = check(&router, definition).await;
    let error = answer
        .get("Error")
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("the check must report an Error, got {answer}"))
        .to_string();

    let (status, body) = call(
        &router,
        "RegisterSchemaVersion",
        &json!({
            "SchemaId": { "SchemaName": schema },
            "SchemaDefinition": definition,
        }),
    )
    .await;
    assert_eq!(
        status, 400,
        "a registration of a definition that describes no schema is refused, got {status} \
         with {body}"
    );
    assert!(
        error_code(&body).contains("InvalidInputException"),
        "expected InvalidInputException, got {body}"
    );
    let framed = refusal("JSON", &error);
    let message = error_message(&body);
    assert_eq!(
        message, framed,
        "expected the registration's Message to state the check's Error, {framed:?}, got \
         {message:?}"
    );

    let listed = ok(
        &router,
        "ListSchemaVersions",
        &json!({ "SchemaId": { "SchemaName": schema } }),
    )
    .await;
    let versions = listed
        .get("Schemas")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the listing must report Schemas, got {listed}"))
        .len();
    assert_eq!(
        versions, 1,
        "a refused registration admits no version, got {versions} in {listed}"
    );
}
