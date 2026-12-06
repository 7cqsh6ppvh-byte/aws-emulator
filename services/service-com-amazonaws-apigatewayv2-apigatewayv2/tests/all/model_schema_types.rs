// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the SCHEMA a model may be written with.
//!
//! The rule under test:
//!
//! > **A model typed as JSON carries a JSON Schema draft-04 document ("For application/json
//! > models, this should be JSON schema draft 4 model", `CreateModel$Schema`), so a write
//! > whose schema is not a document of the dialect it is read under — the draft the document
//! > declares, and draft 4 for one declaring none — is refused 400 `BadRequestException` with
//! > the one sentence this service refuses a document that is no schema with, leaving the
//! > api's models exactly as they were. A `type` naming a data type the dialect does not
//! > define, wherever in the document the keyword stands, and a keyword carrying a value of a
//! > kind it does not take, are each such a document.**
//!
//! The rows span what the rule generalises over: each data type the dialect defines (so the
//! accepted set is exercised on names the issue never cited), the union form of the keyword,
//! WHERE in the document the keyword stands (the root, a property, an array's items, a
//! composition, a definition), the dialect the document declares, other keywords' value
//! kinds, the forms that name no type at all, and the content type the document is read as —
//! a model typed as something other than JSON carries a schema in that content type's own
//! language, which this reading says nothing about.
//!
//! Both writes of a schema are driven, because the requirement is a property of the schema
//! rather than of the operation: `CreateModel` and `UpdateModel` have to accept and refuse
//! the same documents, and a refused write must leave the model it addressed untouched.

use serde_json::{json, Value};

use crate::api_lifecycle::{as_str, call, emulator, error_code};

/// The content type whose schema language is JSON Schema, which is the one this service reads
/// (`Model$ContentType`: "for example, \"application/json\"").
const JSON_CONTENT_TYPE: &str = "application/json";

/// The one sentence this service refuses a `Schema` that is no schema document with.
const INVALID_SCHEMA: &str =
    "Invalid model specified: Validation Result: warnings : [], errors : [Invalid model schema \
     specified]";

/// The modelled error a refused write of a model answers under.
const BAD_REQUEST: &str = "BadRequestException";

/// A schema every accepted row starts from, so an update that is refused can be shown to have
/// left the stored document alone.
const STORED_SCHEMA: &str = r#"{"type":"object","properties":{"id":{"type":"string"}}}"#;

/// One row: a schema document and whether a write of it is accepted.
struct Row {
    /// What the row is called in every assertion of it.
    case: &'static str,
    /// The `contentType` the model is created with.
    content_type: &'static str,
    /// The `schema` the write carries, as the text the member takes.
    schema: String,
    /// Whether this service stores it.
    accepted: bool,
}

/// Every data type JSON Schema draft-04 defines, as its section 5.5.2 lists them — the
/// catalogue this service holds a declared type to.
const DEFINED_TYPES: &[&str] = &[
    "array", "boolean", "integer", "null", "number", "object", "string",
];

/// The rows, each a schema of a different shape, written at a different place in the
/// document, in a different form, under a different content type.
fn rows() -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    // Every type the language defines, declared at the document root: the whole catalogue,
    // not only the ones a recording happened to carry.
    for defined in DEFINED_TYPES {
        rows.push(Row {
            case: defined,
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": defined }).to_string(),
            accepted: true,
        });
    }
    rows.extend([
        Row {
            case: "a schema declaring no type at all, which matches everything",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({}).to_string(),
            accepted: true,
        },
        Row {
            case: "a union of defined types",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": ["string", "null"] }).to_string(),
            accepted: true,
        },
        Row {
            case: "a nested document whose every declared type is defined",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({
                "$schema": "http://json-schema.org/draft-04/schema#",
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } }
                },
                "definitions": { "Count": { "type": "integer" } }
            })
            .to_string(),
            accepted: true,
        },
        Row {
            case: "an object with a property whose own NAME is type",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": "object", "properties": { "type": { "type": "string" } } })
                .to_string(),
            accepted: true,
        },
        Row {
            case: "a document declaring the dialect the member documents",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({
                "$schema": "http://json-schema.org/draft-04/schema#",
                "type": "object"
            })
            .to_string(),
            accepted: true,
        },
        Row {
            case: "a document declaring that dialect and a type it does not define",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({
                "$schema": "http://json-schema.org/draft-04/schema#",
                "type": "uuid"
            })
            .to_string(),
            accepted: false,
        },
        Row {
            case: "a property whose value names a type rather than being a schema",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": "object", "properties": { "id": "string" } }).to_string(),
            accepted: false,
        },
        Row {
            case: "a keyword carrying a value of a kind the dialect does not take",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": "object", "required": "id" }).to_string(),
            accepted: false,
        },
        Row {
            case: "a type the language does not define, at the root",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": "uuid" }).to_string(),
            accepted: false,
        },
        Row {
            case: "a defined name spelled in another case",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": "String" }).to_string(),
            accepted: false,
        },
        Row {
            case: "a type the language does not define, on a property",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({
                "type": "object",
                "properties": { "when": { "type": "timestamp" } }
            })
            .to_string(),
            accepted: false,
        },
        Row {
            case: "a type the language does not define, on an array's items",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": "array", "items": { "type": "decimal" } }).to_string(),
            accepted: false,
        },
        Row {
            case: "a type the language does not define, under a composition",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "allOf": [{ "type": "object" }, { "type": "map" }] }).to_string(),
            accepted: false,
        },
        Row {
            case: "a type the language does not define, in a definition",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "definitions": { "Id": { "type": "guid" } } }).to_string(),
            accepted: false,
        },
        Row {
            case: "a union naming one the language does not define",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": ["null", "any"] }).to_string(),
            accepted: false,
        },
        Row {
            case: "a type keyword carrying no name at all",
            content_type: JSON_CONTENT_TYPE,
            schema: json!({ "type": 7 }).to_string(),
            accepted: false,
        },
        Row {
            case: "a json media type with parameters, naming an undefined type",
            content_type: "application/json; charset=utf-8",
            schema: json!({ "type": "uuid" }).to_string(),
            accepted: false,
        },
        Row {
            case: "a structured json suffix, naming an undefined type",
            content_type: "application/vnd.api+json",
            schema: json!({ "type": "uuid" }).to_string(),
            accepted: false,
        },
        Row {
            case: "a model typed as XML, whose schema is no JSON Schema document",
            content_type: "application/xml",
            schema: "<xs:schema/>".to_string(),
            accepted: true,
        },
        Row {
            case: "a model typed as XML carrying a document naming an undefined JSON type",
            content_type: "application/xml",
            schema: json!({ "type": "uuid" }).to_string(),
            accepted: true,
        },
    ]);
    rows
}

/// Create one WEBSOCKET api — the protocol a model belongs to — and answer its `ApiId`.
async fn websocket_api(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    name: &str,
) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({
            "name": name,
            "protocolType": "WEBSOCKET",
            "routeSelectionExpression": "$request.body.action"
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

/// The models the api holds, keyed by the `Name` each carries.
async fn models_of(
    emulator: &smithy_server_runtime::MultiServiceRouter,
    case: &str,
    api_id: &str,
) -> Vec<Value> {
    let (status, listed) = call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/models"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected 200 from GetModels, got {status} {listed}"
    );
    listed["items"].as_array().cloned().unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_created_models_schema_declares_only_the_types_json_schema_defines() {
    let emulator = emulator();
    let api_id = websocket_api(&emulator, "the schema catalogue", "model-schema-types").await;
    for (position, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let name = format!("Model{position}");
        let (status, answered) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/models"),
            Some(json!({
                "name": name.clone(),
                "contentType": row.content_type,
                "schema": row.schema.clone()
            })),
        )
        .await;
        if row.accepted {
            assert_eq!(
                status, 201,
                "case {case:?}: expected 201 from CreateModel for {}, got {status} {answered}",
                row.schema
            );
            // The schema is stored as the TEXT the write carried, which is what a read
            // answers: the document reached the api rather than being re-rendered.
            let read_back = as_str(&answered, "schema");
            assert_eq!(
                read_back, row.schema,
                "case {case:?}: expected the stored schema {:?}, got {read_back:?}",
                row.schema
            );
            let model_id = as_str(&answered, "modelId");
            let (status, read) = call(
                &emulator,
                "GET",
                &format!("/v2/apis/{api_id}/models/{model_id}"),
                None,
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200 from GetModel for {model_id:?}, got {status} {read}"
            );
            assert_eq!(
                as_str(&read, "schema"),
                row.schema,
                "case {case:?}: expected GetModel to answer the stored schema, got {read}"
            );
            continue;
        }
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from CreateModel for {}, got {status} {answered}",
            row.schema
        );
        assert_eq!(
            error_code(&answered),
            BAD_REQUEST,
            "case {case:?}: expected the modelled {BAD_REQUEST}, got {answered}"
        );
        assert_eq!(
            as_str(&answered, "message"),
            INVALID_SCHEMA,
            "case {case:?}: expected the one refusal of this class, got {answered}"
        );
        // A refused create persists nothing: the api holds no model under the refused name.
        let held = models_of(&emulator, case, &api_id).await;
        assert!(
            !held
                .iter()
                .any(|model| model.get("name").and_then(Value::as_str) == Some(name.as_str())),
            "case {case:?}: expected the refused create to persist nothing, got {held:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_holds_the_schema_to_the_same_types_and_leaves_a_refused_one_stored() {
    let emulator = emulator();
    let api_id = websocket_api(&emulator, "the schema catalogue on a patch", "model-patch-types")
        .await;
    for (position, row) in rows().into_iter().enumerate() {
        let case = row.case;
        // Every row patches a model created with a schema this service stores, so a refused
        // patch is observable as the document it left in place.
        let (status, created) = call(
            &emulator,
            "POST",
            &format!("/v2/apis/{api_id}/models"),
            Some(json!({
                "name": format!("Patched{position}"),
                "contentType": JSON_CONTENT_TYPE,
                "schema": STORED_SCHEMA
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from the CreateModel the patch is made on, got \
             {status} {created}"
        );
        let model_id = as_str(&created, "modelId");
        let (status, answered) = call(
            &emulator,
            "PATCH",
            &format!("/v2/apis/{api_id}/models/{model_id}"),
            Some(json!({ "contentType": row.content_type, "schema": row.schema.clone() })),
        )
        .await;
        let expected_stored = if row.accepted {
            assert_eq!(
                status, 201,
                "case {case:?}: expected 201 from UpdateModel for {}, got {status} {answered}",
                row.schema
            );
            row.schema.clone()
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: expected 400 from UpdateModel for {}, got {status} {answered}",
                row.schema
            );
            assert_eq!(
                error_code(&answered),
                BAD_REQUEST,
                "case {case:?}: expected the modelled {BAD_REQUEST}, got {answered}"
            );
            assert_eq!(
                as_str(&answered, "message"),
                INVALID_SCHEMA,
                "case {case:?}: expected the one refusal of this class, got {answered}"
            );
            STORED_SCHEMA.to_string()
        };
        let (status, read) = call(
            &emulator,
            "GET",
            &format!("/v2/apis/{api_id}/models/{model_id}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetModel for {model_id:?}, got {status} {read}"
        );
        let stored = as_str(&read, "schema");
        assert_eq!(
            stored, expected_stored,
            "case {case:?}: expected the model to carry {expected_stored:?}, got {stored:?}"
        );
    }
}
