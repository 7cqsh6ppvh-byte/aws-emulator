// SPDX-License-Identifier: CC0-1.0

//! Validating a metadata record's `properties` against the columns of the dataset it is
//! being put into.
//!
//! `Item$properties` / `User$properties` / `Action$properties` are each "a string map of
//! <entity>-specific metadata" whose "keys use camel case names that match the fields in
//! the schema for the <...> dataset" (`smithy_query(query="doc", shape="User",
//! member="properties")`), so a record's properties are the dataset's own COLUMNS written
//! in another spelling — which is what makes them checkable at all: the dataset's schema
//! says which columns exist, which of them a record must carry and what each one holds.
//! A record that does not fit those columns is not a record of this dataset, and Amazon
//! Personalize refuses the batch as the input fault it is (`InvalidInputException`, 400)
//! rather than admitting a row no import would ever have admitted.
//!
//! The schema is the Avro record document the control plane holds for the dataset
//! ([`super::Dataset::schema`]); this service never mints one. Two rules are read off it,
//! both stated per column and both reported with the same sentence class
//! ([`SCHEMA_VALIDATION_PREFIX`]):
//!
//! * a column whose declared type does not admit `null` must have a value in every
//!   record — a column declared as a union with `"null"` is the optional one;
//! * a value a record does carry must be of a JSON type the column's declared Avro type
//!   holds.
//!
//! Two kinds of column are exempt from the first rule, because no `properties` map
//! carries them: the identifier a metadata record is addressed by ([`RECORD_ID_MEMBERS`])
//! and the interaction keywords Amazon Personalize fills from an event's own members
//! ([`super::RESERVED_PROPERTY_KEYS`], which a `properties` map may not even name). A
//! column of one of those names is filled by the service from the record itself, so
//! leaving it out of a properties map is not leaving it unset.
//!
//! A column whose declared type this module cannot judge is not judged: the point is to
//! refuse what certainly does not fit, never to invent a constraint the document does not
//! state.

use serde_json::Value;

use super::{field_characters, names_same_field, RESERVED_PROPERTY_KEYS};

/// The member each metadata record carries its own identifier in — `Item$itemId`,
/// `User$userId` and `Action$actionId` — in the camel case a `properties` key would spell
/// the matching schema field with.
///
/// Amazon Personalize fills the matching column from that member rather than from the
/// record's `properties`, so a schema declaring one of these columns does not make it a
/// property every record must send. All three are listed whatever kind of record is being
/// put: the names are the ones the service fills, not a per-operation set.
pub const RECORD_ID_MEMBERS: [&str; 3] = ["itemId", "userId", "actionId"];

/// How Amazon Personalize opens the sentence it refuses a record that does not fit its
/// dataset's schema with. The whole class reads
/// `Schema validation failed with <column>: <what is wrong with it>`, where `<column>` is
/// the field's name in the one normal form both of its spellings fold to
/// ([`column_in_message`]) — so the sentence states the column and never a value from the
/// record (every `properties` member is `@sensitive`).
pub const SCHEMA_VALIDATION_PREFIX: &str = "Schema validation failed with ";

/// What a record missing a value for a column its schema requires is refused with.
pub fn missing_required_attribute_message(column: &str) -> String {
    format!(
        "{SCHEMA_VALIDATION_PREFIX}{}: missing required attribute",
        column_in_message(column)
    )
}

/// What a value whose JSON type the column's declared type does not hold is refused with.
pub fn property_type_mismatch_message(column: &str) -> String {
    format!(
        "{SCHEMA_VALIDATION_PREFIX}{}: type mismatch",
        column_in_message(column)
    )
}

/// A column's name as a refusal states it: the one normal form the schema's spelling
/// (`MEMBER_SINCE`) and the properties key's (`memberSince`) both fold to
/// ([`field_characters`]), lower-cased and without the word separators. The two spellings
/// are two renderings of one name, so the refusal states that name once instead of
/// echoing whichever rendering the request happened to use.
pub fn column_in_message(column: &str) -> String {
    field_characters(column).collect()
}

/// One column of a dataset schema: the field's name as the document declares it, and the
/// Avro type names it admits (a union is flattened, so `["null","string"]` is two).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaColumn {
    pub name: String,
    pub types: Vec<String>,
}

impl SchemaColumn {
    /// Whether the column admits no value — an Avro union that includes `"null"`, which is
    /// how a Personalize schema declares a column a record need not carry.
    pub fn admits_null(&self) -> bool {
        self.types.iter().any(|declared| declared == "null")
    }

    /// Whether `value`'s JSON type is one this column's declared type(s) hold.
    pub fn admits(&self, value: &Value) -> bool {
        self.types
            .iter()
            .any(|declared| type_admits(declared, value))
    }
}

/// Whether the Avro type `declared` holds `value`'s JSON type.
///
/// The Avro primitive names a Personalize schema declares its fields with, each matched to
/// the JSON type the record writes a value of it as: a whole number for the two integer
/// types (`int` additionally within its 32-bit range), any number for the two
/// floating-point ones, a JSON string for `string` and a JSON boolean for `boolean`.
///
/// Any other declared type — a nested record, an Avro type this emulator cannot judge — is
/// left unchecked rather than refused, so no record is rejected for a rule the document
/// does not state.
fn type_admits(declared: &str, value: &Value) -> bool {
    match declared {
        "null" => value.is_null(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "int" => value
            .as_i64()
            .is_some_and(|number| i32::try_from(number).is_ok()),
        "long" => value.is_i64() || value.is_u64(),
        "float" | "double" => value.is_number(),
        _ => true,
    }
}

/// The columns `schema_document` declares, in the order it declares them.
///
/// The document is the Avro record a dataset's schema is written as, parsed with
/// `serde_json` rather than by hand: its `fields` are the dataset's columns, and a field's
/// `type` is either one type name, a union of them, or a nested object naming one. A
/// document that is not such a record declares no columns, so it constrains nothing.
pub fn schema_columns(schema_document: &str) -> Vec<SchemaColumn> {
    let Ok(parsed) = serde_json::from_str::<Value>(schema_document) else {
        return Vec::new();
    };
    let Some(fields) = parsed.get("fields").and_then(Value::as_array) else {
        return Vec::new();
    };
    fields
        .iter()
        .filter_map(|field| {
            let name = field.get("name").and_then(Value::as_str)?;
            Some(SchemaColumn {
                name: name.to_string(),
                types: declared_types(field.get("type")),
            })
        })
        .collect()
}

/// The type names a field's `type` member declares, flattened: one name, the names of a
/// union, or the name a nested type object carries.
fn declared_types(declared: Option<&Value>) -> Vec<String> {
    match declared {
        Some(Value::String(name)) => vec![name.clone()],
        Some(Value::Array(members)) => members
            .iter()
            .flat_map(|member| declared_types(Some(member)))
            .collect(),
        Some(Value::Object(object)) => declared_types(object.get("type")),
        _ => Vec::new(),
    }
}

/// Validate one record's `properties` against `columns`, the columns of the dataset it is
/// being put into ([`schema_columns`]). `Ok(())` when the record fits; otherwise the
/// sentence the caller's `InvalidInputException` carries.
///
/// `properties` is the parsed object the record submitted, or `None` for a record that
/// sent none at all — which is a record carrying no column, not a record exempt from the
/// schema. An empty column list constrains nothing.
///
/// The columns are walked in the order the document declared them, so a record breaking
/// two rules is always reported for the same one: the first column of the dataset it does
/// not fit.
pub fn validate_properties(
    columns: &[SchemaColumn],
    properties: Option<&Value>,
) -> Result<(), String> {
    for column in columns {
        if filled_by_the_service(&column.name) {
            continue;
        }
        match properties.and_then(|properties| property_value(properties, &column.name)) {
            // No value for the column: the explicit JSON `null` says the same as an
            // absent key, and both are a value the column has to admit.
            None | Some(Value::Null) => {
                if !column.admits_null() {
                    return Err(missing_required_attribute_message(&column.name));
                }
            }
            Some(value) => {
                if !column.admits(value) {
                    return Err(property_type_mismatch_message(&column.name));
                }
            }
        }
    }
    Ok(())
}

/// The value `properties` carries for the schema column `column`, whichever of the
/// column's two spellings the key is written in ([`names_same_field`]).
fn property_value<'a>(properties: &'a Value, column: &str) -> Option<&'a Value> {
    properties
        .as_object()?
        .iter()
        .find(|(key, _)| names_same_field(key, column))
        .map(|(_, value)| value)
}

/// Whether the column `name` is one Amazon Personalize fills from a record's or an event's
/// OWN members rather than from its `properties`: the three metadata identifiers
/// ([`RECORD_ID_MEMBERS`]) and the interaction keywords reserved on a properties map
/// ([`super::RESERVED_PROPERTY_KEYS`]).
///
/// Such a column is never required OF a properties map, because no properties map may
/// carry it in the first place.
fn filled_by_the_service(name: &str) -> bool {
    RECORD_ID_MEMBERS
        .iter()
        .chain(RESERVED_PROPERTY_KEYS.iter())
        .any(|filled| names_same_field(filled, name))
}
