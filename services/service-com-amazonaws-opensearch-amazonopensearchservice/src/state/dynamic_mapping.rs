// SPDX-License-Identifier: CC0-1.0

//! DYNAMIC MAPPING: the field mappings the WRITE of a document adds to the index it lands
//! in, for the fields that document is the first to carry.
//!
//! "When you index a document, OpenSearch adds fields automatically": a field no mapping and
//! no template covers is mapped BY THE WRITE that introduced it, with the type the value it
//! carried derives ([`derived_mapping`]), and every later read of the index's mappings
//! reports that type. So the mapping an index carries is the one its documents were judged
//! by, and a client that inspects it to decide how to query a field — analyzed text against
//! an exact term — is told what the field really is rather than nothing at all.
//!
//! The derivation is the engine's own documented table: a boolean value maps as `boolean`, a
//! whole number as `long`, a fraction as `float`, an object as an object whose own members
//! are mapped the same way, an array by its first value, a string that passes DATE DETECTION
//! as `date`, and every other string as `text` with the exact-term `keyword` sub-field
//! dynamic mapping adds beside it ([`analysis::DYNAMIC_KEYWORD_FIELD`]).
//!
//! What a level of the mappings says about dynamic mapping decides whether a field is added
//! there at all: `dynamic` left unset or `true` adds it, `false` leaves the field unmapped
//! (the document keeps it in its `_source` and nothing indexes it), `runtime` maps it
//! outside the index's own properties, and `strict` refuses the write before it reaches
//! here ([`super::ingest`]). The field a level does not take stops the walk THERE: an
//! unmapped object's own members are not mapped either.
//!
//! Nothing is rewritten: a mapping the index already carries for a field is left exactly as
//! it was — "you can't change the mapping of an existing field" — so this only ever ADDS
//! what was missing, and it adds nothing at all for a document that introduces no field.
//!
//! The question "does this index already map this field" is asked of the STORED schema
//! itself, member by member, because it is asked of every field of every document written:
//! the mappings an update is built from are materialised only where a field really is new.

use ::aws_smithy_types::Document;
use ::serde_json::{json, Map, Value};

use super::{analysis, date_values, Index, MAPPING_CONTAINERS, MAPPING_TYPE, SCHEMA_MAPPINGS};

/// The member a mapping lists the fields under it in — the first of the containers this
/// crate names ([`MAPPING_CONTAINERS`]), which is also where an index's mappings list their
/// top-level fields.
const MAPPING_PROPERTIES: &str = MAPPING_CONTAINERS[0];

/// The member a mapping lists a field's MULTI-FIELDS under, which is where the `keyword`
/// sub-field of a dynamically mapped string sits.
const MAPPING_MULTI_FIELDS: &str = MAPPING_CONTAINERS[1];

/// The member a level of the mappings states what it does with a field it does not map in.
const MAPPING_DYNAMIC: &str = "dynamic";

/// The `dynamic` value that asks for a newly seen field to be mapped, which is also what the
/// member left unset asks for.
const DYNAMIC_TRUE: &str = "true";

/// The member a `keyword` mapping bounds the length of the values it indexes with.
const IGNORE_ABOVE: &str = "ignore_above";

/// How many fields ONE write may introduce.
///
/// The emulator's OWN bound on what a document can add to the index it lands in: the
/// mappings a write produces are walked, merged and stored, so this is what keeps that work
/// and that growth a constant rather than the shape of the document a caller sent. The
/// schema's own value quota ([`super::INDEX_SCHEMA_QUOTA`]) bounds the mappings an index
/// accumulates over many writes.
const MAX_INTRODUCED_FIELDS: usize = 1_000;

/// How deep the walk descends into a document's objects, which is the depth of the mappings
/// it can add: the same bound a stored schema is held to
/// ([`super::INDEX_SCHEMA_MAX_DEPTH`]) would admit, kept smaller here because every level
/// costs the walk a nested mapping object.
const MAX_INTRODUCED_DEPTH: usize = 20;

/// The mappings the document `source` introduces to the index whose stored schema is
/// `schema`, as the `{"mappings": {"properties": …}}` update a merge takes
/// ([`super::merged_index_schema`]) — or `None` where it introduces none.
///
/// Read BEFORE the document is stored, because it is a question about the mappings the index
/// carried when the write arrived; what it answers is merged onto those mappings
/// ([`record`]) once the write has landed.
#[must_use]
pub fn introduced(schema: &Document, source: &Value) -> Option<Document> {
    let mappings = member(Some(schema), SCHEMA_MAPPINGS);
    let mut introduced = 0_usize;
    let added = added_properties(mappings, source, 0, &mut introduced)?;
    Some(super::document_from_json(
        &json!({ SCHEMA_MAPPINGS: { MAPPING_PROPERTIES: added } }),
    ))
}

/// Record the mappings `update` adds on `index`, leaving every field it already maps as it
/// was and leaving the index untouched for an update that adds nothing.
///
/// The merge is the one an explicit mapping update goes through
/// ([`super::merged_index_schema`]), and it is held to the same bound on what an index's
/// schema may grow to: past that bound the field stays unmapped rather than growing this
/// process's state without end, exactly as a client's own mapping update past it is refused.
pub fn record(index: &mut Index, update: Option<Document>) {
    let Some(update) = update else {
        return;
    };
    let merged = super::merged_index_schema(&index.schema, &update);
    if super::index_schema_values(&merged) > super::INDEX_SCHEMA_QUOTA
        || super::index_schema_depth(&merged) > super::INDEX_SCHEMA_MAX_DEPTH
    {
        return;
    }
    index.schema = merged;
}

/// The member `name` of the stored schema node `node`, or `None` where that node is not a
/// set of members or carries no such member.
fn member<'d>(node: Option<&'d Document>, name: &str) -> Option<&'d Document> {
    match node? {
        Document::Object(members) => members.get(name),
        _ => None,
    }
}

/// The properties one level of the mappings gains from the members `source` holds at that
/// level, or `None` where it gains none.
///
/// `mappings` is that level of the STORED mappings — the root section, or the mapping of the
/// object field this level sits under — so what it already maps, and what its own `dynamic`
/// says, are both read from it.
fn added_properties(
    mappings: Option<&Document>,
    source: &Value,
    depth: usize,
    introduced: &mut usize,
) -> Option<Value> {
    let members = source.as_object()?;
    if depth > MAX_INTRODUCED_DEPTH || !maps_new_fields(mappings) {
        return None;
    }
    let mapped = member(mappings, MAPPING_PROPERTIES);
    let mut added = Map::new();
    for (name, value) in members {
        match member(mapped, name.as_str()) {
            // A field the mappings already map keeps the mapping it has; an OBJECT field
            // among them is descended into, since a member of it can still be new.
            Some(held) => {
                if let Some(nested) = object_value(value)
                    .and_then(|value| added_properties(Some(held), value, depth + 1, introduced))
                {
                    added.insert(name.clone(), json!({ MAPPING_PROPERTIES: nested }));
                }
            }
            None => {
                if *introduced >= MAX_INTRODUCED_FIELDS {
                    break;
                }
                let Some(mapping) = derived_mapping(value, depth, introduced) else {
                    continue;
                };
                *introduced = introduced.saturating_add(1);
                added.insert(name.clone(), mapping);
            }
        }
    }
    (!added.is_empty()).then_some(Value::Object(added))
}

/// Whether a level of the mappings whose definition is `mappings` maps a field it does not
/// already carry: what its own `dynamic` says, and the member left unset asks for it, which
/// is that parameter's default.
///
/// A mapping parameter is written as a JSON boolean and the engine reads the strings
/// spelling one beside it, so `"false"` turns dynamic mapping off exactly as `false` does.
fn maps_new_fields(mappings: Option<&Document>) -> bool {
    match member(mappings, MAPPING_DYNAMIC) {
        None | Some(Document::Null) => true,
        Some(Document::Bool(dynamic)) => *dynamic,
        Some(Document::String(dynamic)) => dynamic == DYNAMIC_TRUE,
        Some(_) => false,
    }
}

/// The object `value` holds — itself, or the first object of an array of them, since "there
/// is no dedicated array type" and the elements of one are mapped as the field's values.
fn object_value(value: &Value) -> Option<&Value> {
    match value {
        Value::Object(_) => Some(value),
        Value::Array(elements) => elements.iter().find(|element| element.is_object()),
        _ => None,
    }
}

/// The mapping a field holding `value` is dynamically mapped with, or `None` for a value
/// that maps nothing at all — a null, and an array holding only nulls, since "a null field
/// is simply not indexed" and there is no type to derive from one.
///
/// The engine's own documented derivation, value kind by value kind. An ARRAY is mapped by
/// the first value it holds, because every value of one field has one type; an OBJECT is
/// mapped as the object it is, with its own members mapped the same way.
fn derived_mapping(value: &Value, depth: usize, introduced: &mut usize) -> Option<Value> {
    match value {
        Value::Null => None,
        Value::Bool(_) => Some(json!({ MAPPING_TYPE: "boolean" })),
        Value::Number(number) => Some(json!({
            MAPPING_TYPE: if number.is_f64() { "float" } else { "long" }
        })),
        // DATE DETECTION: a string written in the form the dynamic date formats name is
        // mapped as the instant it states. A count of milliseconds is NOT one of them — that
        // format reads a JSON number — so a string holding digits is text like any other.
        Value::String(text) if date_values::is_iso_instant(text) => {
            Some(json!({ MAPPING_TYPE: "date" }))
        }
        // Every other string is analyzed text WITH the exact-term sub-field dynamic mapping
        // adds beside it, which is what makes one field both searchable as full text and
        // usable as a term, a sort key and a bucket.
        Value::String(_) => Some(json!({
            MAPPING_TYPE: "text",
            MAPPING_MULTI_FIELDS: {
                analysis::DYNAMIC_KEYWORD_FIELD: {
                    MAPPING_TYPE: "keyword",
                    IGNORE_ABOVE: analysis::DYNAMIC_KEYWORD_IGNORE_ABOVE,
                }
            }
        })),
        Value::Array(elements) => elements
            .iter()
            .find_map(|element| derived_mapping(element, depth, introduced)),
        Value::Object(_) => {
            let nested = added_properties(None, value, depth + 1, introduced)?;
            Some(json!({ MAPPING_PROPERTIES: nested }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The stored schema a test starts from.
    fn schema(text: &str) -> Document {
        let parsed: Value = ::serde_json::from_str(text).expect("the schema parses");
        super::super::document_from_json(&parsed)
    }

    /// The mappings a document introduces, as JSON.
    fn added(stored: &str, document: &str) -> Value {
        let source: Value = ::serde_json::from_str(document).expect("the document parses");
        match introduced(&schema(stored), &source) {
            Some(update) => super::super::json_from_document(&update),
            None => Value::Null,
        }
    }

    /// RULE: a field no mapping covers is mapped with the type its value derives, and one
    /// the mappings already carry is left alone.
    #[test]
    fn a_new_field_is_mapped_by_the_value_it_holds() {
        let cases: [(&str, &str, Value); 6] = [
            ("a string", r#"{"title": "zebra"}"#, json!("text")),
            ("a whole number", r#"{"title": 7}"#, json!("long")),
            ("a fraction", r#"{"title": 7.5}"#, json!("float")),
            ("a boolean", r#"{"title": true}"#, json!("boolean")),
            ("an ISO instant", r#"{"title": "2026-01-01"}"#, json!("date")),
            (
                "a count of milliseconds written as text",
                r#"{"title": "1767225600000"}"#,
                json!("text"),
            ),
        ];
        for (case, document, expected) in cases {
            let added = added("{}", document);
            assert_eq!(
                added["mappings"]["properties"]["title"]["type"], expected,
                "case {case:?}: expected the derived type {expected:?}, got {added:?}"
            );
        }
        let mapped = added(
            r#"{"mappings": {"properties": {"title": {"type": "keyword"}}}}"#,
            r#"{"title": "zebra"}"#,
        );
        assert_eq!(
            mapped,
            Value::Null,
            "case \"a field the mappings carry\": expected nothing added, got {mapped:?}"
        );
    }

    /// RULE: a level of the mappings that asks for no dynamic mapping gains no field.
    #[test]
    fn a_level_that_maps_no_new_field_gains_none() {
        for dynamic in ["false", "\"false\"", "\"strict\"", "\"runtime\""] {
            let stored = format!("{{\"mappings\": {{\"dynamic\": {dynamic}}}}}");
            let added = added(&stored, r#"{"title": "zebra"}"#);
            assert_eq!(
                added,
                Value::Null,
                "case {dynamic:?}: expected no field mapped, got {added:?}"
            );
        }
    }

    /// RULE: a member of an object field the mappings already map is mapped on its own,
    /// under the field above it.
    #[test]
    fn a_new_member_of_a_mapped_object_is_mapped_under_it() {
        let added = added(
            r#"{"mappings": {"properties": {"actor": {"properties": {"id": {"type": "keyword"}}}}}}"#,
            r#"{"actor": {"id": "a1", "name": "zebra"}}"#,
        );
        assert_eq!(
            added["mappings"]["properties"]["actor"]["properties"]["name"]["type"],
            json!("text"),
            "case \"a new member of a mapped object\": expected it mapped as text, got {added:?}"
        );
    }
}
