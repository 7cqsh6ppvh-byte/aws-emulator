// SPDX-License-Identifier: CC0-1.0

//! What a model's SCHEMA has to be for this service to store it: the content type whose
//! schema language it is read as, and the dialect of that language the document has to be a
//! schema OF.
//!
//! A module of its own under [`crate::state`], because the question belongs to the model's
//! schema rather than to any one operation that writes it: `CreateModel` and `UpdateModel`
//! both store a schema, and a document one accepted has to be one the other accepts and
//! every reader of the model can treat as a schema.
//!
//! "For application/json models, this should be JSON schema draft 4 model"
//! (`CreateModel$Schema`), so for a model of that content-type family the document is read as
//! JSON Schema and held to that dialect: API Gateway VALIDATES the model when a caller writes
//! it and answers the result of that validation, whose one error for a document that is not a
//! schema is [`INVALID_MODEL_SCHEMA_MESSAGE`]. Whether a document IS a schema of the dialect
//! is decided by the maintained validator this crate already compiles a model's schema with
//! for the data plane (`crate::service::websocket::request_model`) — a schema is itself a JSON
//! document that must satisfy its dialect's own meta-schema, which is exactly what compiling
//! it answers — so the schemas this service STORES are the schemas it can later apply, rather
//! than two readings of the same document disagreeing.

/// Does `content_type` name a media type whose schema language is JSON Schema?
///
/// A JSON media type is one whose subtype is `json` or ends in `+json`
/// (RFC 6839's `+json` structured syntax suffix), with any parameters
/// (`; charset=utf-8`) ignored. A model that names NO content type is a JSON model
/// too: `application/json` is the content type the service's own documentation gives
/// for a model (`Model$ContentType`: "for example, \"application/json\"").
pub fn is_json_media_type(content_type: Option<&str>) -> bool {
    let Some(content_type) = content_type else {
        return true;
    };
    let media_type = content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let subtype = media_type.split('/').nth(1).unwrap_or_default();
    subtype == "json" || subtype.ends_with("+json")
}

/// Refuse a `Schema` that is not a schema document of the model's content type.
///
/// For a JSON model (see [`is_json_media_type`]) the schema is a JSON Schema document:
/// "For application/json models, this should be JSON schema draft 4 model"
/// (`CreateModel$Schema`), and "A JSON Schema is a JSON document, and that document
/// MUST be an object" (JSON Schema draft-04, section 3.2). A schema that does not
/// parse as JSON, or parses as a value that is not an object, is therefore no JSON
/// Schema at all and nothing reading the model could treat it as one.
///
/// Nor is a document the dialect's own META-SCHEMA does not admit
/// ([`schema_is_of_its_dialect`]): every keyword JSON Schema defines constrains the value it
/// may carry — `type` names one of the data types the dialect defines, `required` lists
/// property names, `properties` maps a name to a further schema — and a document breaking one
/// of them states no constraint any payload could be validated against.
///
/// A model of any OTHER content type carries a schema in that content type's own
/// language, which this service has no reader for, so its schema is stored verbatim
/// rather than refused for not being JSON.
///
/// What this does NOT do is decide anything about the references a document carries: a `$ref`
/// is resolved where the schema is APPLIED, and a reference this emulator resolves nothing for
/// leaves a stored schema that checks nothing rather than a write that is refused.
///
/// `Ok(())` or the message for the operation's `BadRequestException`, which is the one
/// sentence the whole class is refused with (see [`INVALID_MODEL_SCHEMA_MESSAGE`]).
pub fn validate_model_schema(content_type: Option<&str>, schema: &str) -> Result<(), String> {
    if !is_json_media_type(content_type) {
        return Ok(());
    }
    let document = ::serde_json::from_str::<::serde_json::Value>(schema).ok();
    let Some(document) = document.filter(::serde_json::Value::is_object) else {
        return Err(INVALID_MODEL_SCHEMA_MESSAGE.to_string());
    };
    if !schema_is_of_its_dialect(&document) {
        return Err(INVALID_MODEL_SCHEMA_MESSAGE.to_string());
    }
    Ok(())
}

/// The same decision, made OFF the worker serving the request and inside a wall-clock budget:
/// what a handler asks before it reaches the store.
///
/// Reading a document as a schema is synchronous CPU work with no yield point, so it is handed
/// to the blocking pool and awaited with a deadline — the arrangement the data plane's own
/// check of a message against a model takes (`crate::service::websocket::request_model`). A
/// check that does not finish inside the budget, or whose task could not be joined, refuses
/// NOTHING: the write is applied exactly as it would have been before this reading existed,
/// and the reason stays in this emulator's own log. The work itself is bounded before it
/// starts — the member is `StringWithLengthBetween0And32K`, which the boundary validator holds
/// the request to before a handler runs, and [`MAX_SCHEMA_NODES`]/[`MAX_SCHEMA_DEPTH`] bound
/// the document that is read at all — so reaching the deadline is not something a caller can
/// drive by sending a bigger document.
///
/// Called with no store lock held, so one caller's document cannot stall another caller's
/// request.
pub async fn validated_model_schema(
    content_type: Option<String>,
    schema: String,
) -> Result<(), String> {
    if !is_json_media_type(content_type.as_deref()) {
        return Ok(());
    }
    let read = ::tokio::task::spawn_blocking(move || {
        validate_model_schema(content_type.as_deref(), &schema)
    });
    match ::tokio::time::timeout(SCHEMA_READ_DEADLINE, read).await {
        Ok(Ok(verdict)) => verdict,
        Ok(Err(joined)) => {
            ::tracing::warn!(
                error = %joined,
                "reading this model's schema did not complete, so the document it was about is \
                 stored unread"
            );
            Ok(())
        }
        Err(_elapsed) => {
            ::tracing::warn!(
                deadline_ms = SCHEMA_READ_DEADLINE.as_millis(),
                "reading this model's schema did not answer within its deadline, so the \
                 document it was about is stored unread"
            );
            Ok(())
        }
    }
}

/// How long one reading of a written schema may take before the write is applied unread.
const SCHEMA_READ_DEADLINE: ::std::time::Duration = ::std::time::Duration::from_secs(5);

/// How many NODES of a written document are read as a schema, and how deeply the reading
/// descends.
///
/// Neither bound is reachable by a request this service accepts: `CreateModel$Schema` and
/// `UpdateModel$Schema` target `StringWithLengthBetween0And32K`, which the boundary validator
/// holds every request to before a handler runs, and a node costs at least two characters of
/// that window. They are here so the work ONE write can drive is stated rather than inferred:
/// a document past either is stored unread, exactly as one whose reading ran out of budget is.
const MAX_SCHEMA_NODES: usize = 16_384;
const MAX_SCHEMA_DEPTH: usize = 128;

/// The sentence API Gateway refuses a `Schema` that is no schema document with.
///
/// The service answers the RESULT of validating the model, and a document it could not
/// read as a schema yields that result's one error and no warnings. It is one sentence
/// for the whole class: it names nothing from the request, so neither the schema nor any
/// reader's diagnostic (a parser's position, the JSON type the document turned out to
/// be) is echoed back, and the refusal a caller sees does not vary with either.
pub const INVALID_MODEL_SCHEMA_MESSAGE: &str = "Invalid model specified: Validation \
    Result: warnings : [], errors : [Invalid model schema specified]";

/// Is `document` a schema OF the JSON Schema dialect it is read under?
///
/// A JSON Schema is a JSON document that satisfies its dialect's own meta-schema, so the
/// question is answered by COMPILING the document as a schema: the validator reports a
/// document that does not satisfy that meta-schema, and that — a `type` naming no data type
/// the dialect defines, a keyword carrying a value of a kind it does not take — is what makes
/// a document no schema.
///
/// The dialect is draft 4 for a document that declares none of its own ("For
/// application/json models, this should be JSON schema draft 4 model",
/// `CreateModel$Schema`); one that declares a `$schema` of its own is read under that, exactly
/// as the data plane reads a stored schema.
///
/// Every OTHER way a compile can fail is NOT this question: a reference naming a schema
/// resource this emulator resolves nothing for ([`NoSchemaBeyondTheDocument`]), a pointer into
/// the document that addresses nothing, an unsupported vocabulary. None of them says the
/// document is not a schema — they say what it refers to cannot be reached from here — so such
/// a document is STORED, and what it checks when it is applied is the data plane's own
/// question.
fn schema_is_of_its_dialect(document: &::serde_json::Value) -> bool {
    if !inside_the_read_bounds(document) {
        // Past the bound the document is not read at all, so it is stored as it was before
        // this reading existed rather than refused on a bound AWS does not publish.
        return true;
    }
    let mut compiler = ::boon::Compiler::new();
    // The one schema resource is the document itself: a model's schema is written by any
    // caller, so replacing the compiler's own loader is what keeps a reference in it from
    // reaching the host's filesystem or network — the same loader the data plane compiles a
    // stored schema with.
    compiler.use_loader(Box::new(NoSchemaBeyondTheDocument));
    compiler.set_default_draft(::boon::Draft::V4);
    if compiler
        .add_resource(WRITTEN_MODEL_SCHEMA_RESOURCE, document.clone())
        .is_err()
    {
        return true;
    }
    let mut schemas = ::boon::Schemas::new();
    match compiler.compile(WRITTEN_MODEL_SCHEMA_RESOURCE, &mut schemas) {
        Ok(_) => true,
        Err(::boon::CompileError::ValidationError { .. }) => false,
        Err(_) => true,
    }
}

/// The identifier the validator keys the document being written by. It is not an address:
/// nothing is fetched from it, and [`NoSchemaBeyondTheDocument`] is what every other reference
/// resolves through.
const WRITTEN_MODEL_SCHEMA_RESOURCE: &str = "https://apigateway.amazonaws.com/models/written";

/// Is `document` inside the bounds one reading of a written schema is given
/// ([`MAX_SCHEMA_NODES`], [`MAX_SCHEMA_DEPTH`])?
///
/// Counted by a walk that stops as soon as either bound is crossed, so the measuring itself
/// costs no more than the bound allows.
fn inside_the_read_bounds(document: &::serde_json::Value) -> bool {
    let mut budget = MAX_SCHEMA_NODES;
    counted(document, 0, &mut budget)
}

/// One step of [`inside_the_read_bounds`]: `budget` is the nodes left to count and `depth` how
/// many levels are already above this one.
fn counted(value: &::serde_json::Value, depth: usize, budget: &mut usize) -> bool {
    if depth >= MAX_SCHEMA_DEPTH || *budget == 0 {
        return false;
    }
    *budget -= 1;
    match value {
        ::serde_json::Value::Object(members) => members
            .values()
            .all(|member| counted(member, depth + 1, budget)),
        ::serde_json::Value::Array(entries) => entries
            .iter()
            .all(|entry| counted(entry, depth + 1, budget)),
        _ => true,
    }
}

/// The schema resources this compile resolves a `$ref` against: NOTHING but the one document
/// registered above, for the reason the data plane's own loader records.
#[derive(Debug)]
struct NoSchemaBeyondTheDocument;

impl ::boon::UrlLoader for NoSchemaBeyondTheDocument {
    fn load(&self, url: &str) -> Result<::serde_json::Value, Box<dyn ::std::error::Error>> {
        ::tracing::warn!(
            reference = %url,
            "this model's schema references a schema resource outside its own document, which \
             this emulator resolves nothing for"
        );
        Err("this emulator resolves no schema outside the model's own document".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every data type JSON Schema draft-04 defines, as its section 5.5.2 lists them: the
    /// names a `type` keyword may carry.
    const DEFINED_TYPES: &[&str] = &[
        "array", "boolean", "integer", "null", "number", "object", "string",
    ];

    /// What a write of `document` as a JSON model's schema answers.
    fn written(document: &::serde_json::Value) -> Result<(), String> {
        validate_model_schema(Some("application/json"), &document.to_string())
    }

    /// RULE: a JSON model's schema is a document of the JSON Schema dialect it is read under,
    /// so its `type` keyword names one of the data types that dialect defines — wherever in
    /// the document the keyword stands.
    #[test]
    fn a_declared_type_is_one_the_dialect_defines() {
        // The rows span what the rule generalises over: each defined type (so the dialect's
        // own catalogue is exercised on entries this issue did not cite), the union form, the
        // places a subschema sits, and the forms that name no type at all.
        let mut rows: Vec<(String, ::serde_json::Value, bool)> = DEFINED_TYPES
            .iter()
            .map(|defined| {
                (
                    (*defined).to_string(),
                    ::serde_json::json!({ "type": defined }),
                    true,
                )
            })
            .collect();
        rows.extend(
            [
                ("no type at all", ::serde_json::json!({ "title": "Empty" }), true),
                (
                    "a union of defined types",
                    ::serde_json::json!({ "type": ["string", "null"] }),
                    true,
                ),
                (
                    "a property named type, which is a name of the caller's own",
                    ::serde_json::json!({
                        "type": "object",
                        "properties": { "type": { "type": "string" } }
                    }),
                    true,
                ),
                (
                    "a type the dialect does not define, at the root",
                    ::serde_json::json!({ "type": "strings" }),
                    false,
                ),
                (
                    "a type whose case differs from the defined name",
                    ::serde_json::json!({ "type": "String" }),
                    false,
                ),
                (
                    "a type the dialect does not define, on a property",
                    ::serde_json::json!({
                        "type": "object",
                        "properties": { "id": { "type": "uuid" } }
                    }),
                    false,
                ),
                (
                    "a type the dialect does not define, on an array's items",
                    ::serde_json::json!({ "type": "array", "items": { "type": "date" } }),
                    false,
                ),
                (
                    "a type the dialect does not define, inside a tuple of item schemas",
                    ::serde_json::json!({
                        "type": "array",
                        "items": [{ "type": "string" }, { "type": "decimal" }]
                    }),
                    false,
                ),
                (
                    "a type the dialect does not define, under a composition",
                    ::serde_json::json!({ "allOf": [{ "type": "object" }, { "type": "map" }] }),
                    false,
                ),
                (
                    "a type the dialect does not define, in a definition",
                    ::serde_json::json!({ "definitions": { "Id": { "type": "guid" } } }),
                    false,
                ),
                (
                    "a union naming one the dialect does not define",
                    ::serde_json::json!({ "type": ["null", "timestamp"] }),
                    false,
                ),
                (
                    "a type keyword that is not a name at all",
                    ::serde_json::json!({ "type": 7 }),
                    false,
                ),
            ]
            .map(|(case, document, stored)| (case.to_string(), document, stored)),
        );
        for (case, document, stored) in rows {
            let answered = written(&document);
            let expected = if stored {
                Ok(())
            } else {
                Err(INVALID_MODEL_SCHEMA_MESSAGE.to_string())
            };
            assert_eq!(
                answered, expected,
                "case {case:?}: expected the write to answer {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: the same holds of every OTHER keyword the dialect defines — each constrains the
    /// value it may carry, and a document breaking one of them is no schema.
    #[test]
    fn a_keyword_carries_the_kind_of_value_the_dialect_gives_it() {
        let rows: &[(&str, ::serde_json::Value, bool)] = &[
            (
                "required as the list of names the dialect takes",
                ::serde_json::json!({ "type": "object", "required": ["id"] }),
                true,
            ),
            (
                "required as a single name, which the dialect takes a list of",
                ::serde_json::json!({ "type": "object", "required": "id" }),
                false,
            ),
            (
                "a property whose value is a schema",
                ::serde_json::json!({ "properties": { "id": { "type": "string" } } }),
                true,
            ),
            (
                "a property whose value is the NAME of a type rather than a schema",
                ::serde_json::json!({ "properties": { "id": "string" } }),
                false,
            ),
            (
                "a length bound stated as a number",
                ::serde_json::json!({ "type": "string", "maxLength": 8 }),
                true,
            ),
            (
                "a length bound stated as text",
                ::serde_json::json!({ "type": "string", "maxLength": "8" }),
                false,
            ),
            (
                "an enum, which the dialect takes a non-empty list for",
                ::serde_json::json!({ "enum": ["red", "green"] }),
                true,
            ),
            (
                "an enum stated as one value",
                ::serde_json::json!({ "enum": "red" }),
                false,
            ),
            (
                "a keyword the dialect does not define at all, which it leaves alone",
                ::serde_json::json!({ "type": "object", "x-amazon-apigateway-note": 7 }),
                true,
            ),
        ];
        for (case, document, stored) in rows {
            let answered = written(document);
            let expected = if *stored {
                Ok(())
            } else {
                Err(INVALID_MODEL_SCHEMA_MESSAGE.to_string())
            };
            assert_eq!(
                answered, expected,
                "case {case:?}: expected the write to answer {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: the dialect is the one the DOCUMENT declares, and draft 4 — the one
    /// `CreateModel$Schema` documents — for a document declaring none, so the keywords each is
    /// held to are that dialect's.
    #[test]
    fn the_dialect_is_the_documents_own_and_otherwise_the_one_the_member_documents() {
        let rows: &[(&str, ::serde_json::Value, bool)] = &[
            (
                "the dialect the member documents",
                ::serde_json::json!({
                    "$schema": "http://json-schema.org/draft-04/schema#",
                    "type": "object"
                }),
                true,
            ),
            (
                "that dialect, declaring a type it does not define",
                ::serde_json::json!({
                    "$schema": "http://json-schema.org/draft-04/schema#",
                    "type": "uuid"
                }),
                false,
            ),
            (
                "no dialect at all, which is read as the one the member documents",
                ::serde_json::json!({ "type": "object" }),
                true,
            ),
            (
                "a later dialect the document declares itself",
                ::serde_json::json!({
                    "$schema": "http://json-schema.org/draft-07/schema#",
                    "type": "object"
                }),
                true,
            ),
            (
                "a later dialect, declaring a type it does not define either",
                ::serde_json::json!({
                    "$schema": "http://json-schema.org/draft-07/schema#",
                    "type": "uuid"
                }),
                false,
            ),
        ];
        for (case, document, stored) in rows {
            let answered = written(document);
            let expected = if *stored {
                Ok(())
            } else {
                Err(INVALID_MODEL_SCHEMA_MESSAGE.to_string())
            };
            assert_eq!(
                answered, expected,
                "case {case:?}: expected the write to answer {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: the schema language is the model's CONTENT TYPE's, so a model typed as something
    /// other than JSON carries a document this reading says nothing about.
    #[test]
    fn a_schema_of_another_content_type_is_not_read_as_json_schema() {
        let rows: &[(&str, Option<&str>, &str)] = &[
            ("an XML model", Some("application/xml"), "<xs:schema/>"),
            (
                "an XML model whose document declares an undefined JSON type",
                Some("application/xml"),
                r#"{"type":"uuid"}"#,
            ),
            ("a plain-text model", Some("text/plain"), "not a schema"),
        ];
        for (case, content_type, schema) in rows {
            let refused = validate_model_schema(*content_type, schema);
            assert_eq!(
                refused,
                Ok(()),
                "case {case:?}: expected the schema to be stored verbatim, got {refused:?}"
            );
        }
    }

    /// RULE: a JSON model's schema is a JSON document that is an object, so neither
    /// unparseable text nor a JSON value of another type is a schema.
    #[test]
    fn a_json_models_schema_is_a_json_object() {
        let rows: &[(&str, Option<&str>, &str)] = &[
            ("no content type, unparseable", None, "{"),
            ("a json content type, unparseable", Some("application/json"), "oops"),
            ("a json array", Some("application/json"), "[]"),
            ("a json string", Some("application/json"), "\"schema\""),
            (
                "a json media type with parameters, unparseable",
                Some("application/json; charset=utf-8"),
                "nope",
            ),
            (
                "a structured json suffix, unparseable",
                Some("application/vnd.api+json"),
                "nope",
            ),
        ];
        for (case, content_type, schema) in rows {
            let refused = validate_model_schema(*content_type, schema);
            assert_eq!(
                refused,
                Err(INVALID_MODEL_SCHEMA_MESSAGE.to_string()),
                "case {case:?}: expected the one refusal of this class, got {refused:?}"
            );
        }
    }

    /// RULE: a REFERENCE is not this question. A document whose `$ref` names a schema
    /// resource this emulator resolves nothing for is still a schema, so it is stored — what
    /// it then checks is decided where the schema is applied.
    #[test]
    fn a_reference_this_emulator_resolves_nothing_for_is_still_stored() {
        let rows: &[(&str, ::serde_json::Value)] = &[
            (
                "a reference to another model's own URL",
                ::serde_json::json!({
                    "$ref": "https://apigateway.amazonaws.com/restapis/abc/models/Other"
                }),
                ),
            (
                "a fragment reference the document does not hold",
                ::serde_json::json!({
                    "type": "object",
                    "properties": { "pet": { "$ref": "#/definitions/Absent" } }
                }),
            ),
        ];
        for (case, document) in rows {
            let answered = written(document);
            assert_eq!(
                answered,
                Ok(()),
                "case {case:?}: expected the document to be stored, got {answered:?}"
            );
        }
    }
}
