// SPDX-License-Identifier: CC0-1.0

//! The Amazon Ion rendering of the data one table export writes.
//!
//! "The format for the exported data. Valid values for `ExportFormat` are `DYNAMODB_JSON`
//! or `ION`" (`ExportTableToPointInTime$ExportFormat`): the two formats carry the SAME
//! records — one per line, an item (or a change) each — and differ in how one attribute
//! VALUE is written. The DynamoDB JSON form names each value's type
//! ([`attribute_value_json`]); the Ion form writes the value in the Ion type that holds it,
//! because Ion's own data model has a type for each of them — a string, an arbitrary
//! precision decimal, a blob, a bool, a list, a struct — and marks the three SET types,
//! which Ion has no type of its own for, with an annotation on the list that carries their
//! members.
//!
//! The text is produced by Amazon's own implementation of the format (`ion_rs`) rather than
//! spelled out here, so what an export writes is Ion a stock Ion reader accepts.
//!
//! It lives beside [`super`] rather than inside it because it is one concern — the second
//! rendering of the export data — and `super` re-exports it, so every caller still names it
//! `crate::state::…`.

use super::*;

/// The annotation the Ion rendering marks a STRING SET with.
///
/// Ion has no set type, so a set is written as the list of its members with the DynamoDB
/// type that list stands for annotated on it: the annotation is what tells a consumer the
/// `SS` apart from an `L` of strings, which is the same thing the type name does in the
/// DynamoDB JSON rendering.
const ION_STRING_SET_ANNOTATION: &str = "$dynamodb_SS";

/// The annotation the Ion rendering marks a NUMBER SET with ([`ION_STRING_SET_ANNOTATION`]).
const ION_NUMBER_SET_ANNOTATION: &str = "$dynamodb_NS";

/// The annotation the Ion rendering marks a BINARY SET with
/// ([`ION_STRING_SET_ANNOTATION`]).
const ION_BINARY_SET_ANNOTATION: &str = "$dynamodb_BS";

/// The member one exported ITEM is written under, in either rendering: the record is the
/// item under `Item`, which is what an import of the export's own output reads it back from
/// ([`imported_items`]).
const ION_ITEM_MEMBER: &str = "Item";

/// The version marker an Ion TEXT document begins with.
///
/// Each line of the data file is one record and so one document of its own — that is what
/// makes the file readable a line at a time, as the DynamoDB JSON rendering is — so each
/// line states the Ion version it is written in, and a reader handed one line alone reads it
/// as Ion 1.0 because the line says so.
const ION_VERSION_MARKER: &str = "$ion_1_0";

/// One exported item as a line of the Ion data file: the record `{Item: <the item>}`,
/// written as one Ion value.
pub fn ion_item_line(item: &Item) -> String {
    ion_line(ion_struct(&[(ION_ITEM_MEMBER, ion_item(item))]))
}

/// One CHANGE an incremental export writes, as a line of the Ion data file: the same record
/// the DynamoDB JSON rendering writes ([`change_record_json`]) — the item's keys, the images
/// the view type asks for and when the change was written — with every value in its Ion
/// form.
pub fn ion_change_line(change: &ItemChange, old_images: bool) -> String {
    let mut members: Vec<(&str, ::ion_rs::Element)> = vec![
        (
            "Metadata",
            ion_struct(&[(
                "WriteTimestampMicros",
                ::ion_rs::Element::from(write_timestamp_micros(change.at)),
            )]),
        ),
        ("Keys", ion_item(&change.keys)),
    ];
    if let Some(new_image) = &change.new_image {
        members.push(("NewImage", ion_item(new_image)));
    }
    if old_images {
        if let Some(old_image) = &change.old_image {
            members.push(("OldImage", ion_item(old_image)));
        }
    }
    ion_line(ion_struct(&members))
}

/// One Ion value as ONE line of the data file.
///
/// Each record stands on its own — the file is one record per line, as it is in the
/// DynamoDB JSON rendering — so each is encoded as its own Ion document, in the COMPACT text
/// form, which writes one document on one line, and under the version marker such a document
/// states its version in ([`ION_VERSION_MARKER`]).
///
/// A value the encoder cannot write is no line at all rather than a line of something else,
/// and it is REPORTED: nothing in the data model above produces one — every value is in a
/// type Ion has — so reaching it means the rendering lost a record, which is a fault of this
/// emulator rather than of the request and belongs in its log.
fn ion_line(value: ::ion_rs::Element) -> String {
    let text = match value.encode_as(::ion_rs::v1_0::Text.with_format(::ion_rs::TextFormat::Compact))
    {
        Ok(text) => text.trim().to_string(),
        Err(error) => {
            ::tracing::error!(
                %error,
                "an exported record could not be written as Amazon Ion"
            );
            return String::new();
        }
    };
    if text.is_empty() || text.starts_with(ION_VERSION_MARKER) {
        return text;
    }
    format!("{ION_VERSION_MARKER} {text}")
}

/// One attribute map as an Ion struct: each attribute under its own name, in name order, so
/// one item always renders the same way whatever order the stored map iterates in — the rule
/// the DynamoDB JSON rendering follows ([`item_json`]).
fn ion_item(item: &Item) -> ::ion_rs::Element {
    let members: Vec<(::ion_rs::Symbol, ::ion_rs::Element)> = item
        .iter()
        .map(|(name, value)| (::ion_rs::Symbol::from(name.as_str()), ion_value(value)))
        .collect();
    ::ion_rs::Element::from(::ion_rs::Struct::from_iter(members))
}

/// A struct of the named members, for the records above.
fn ion_struct(members: &[(&str, ::ion_rs::Element)]) -> ::ion_rs::Element {
    let fields: Vec<(::ion_rs::Symbol, ::ion_rs::Element)> = members
        .iter()
        .map(|(name, value)| (::ion_rs::Symbol::from(*name), value.clone()))
        .collect();
    ::ion_rs::Element::from(::ion_rs::Struct::from_iter(fields))
}

/// One attribute value in the Ion type that holds it.
///
/// Recursive over the nesting types, which is bounded: a stored attribute is at most
/// [`MAX_ATTRIBUTE_DEPTH`] levels deep, because a write deeper than that is refused before
/// it is stored ([`attribute_depth_exceeds`]).
fn ion_value(value: &AttributeValue) -> ::ion_rs::Element {
    match value {
        AttributeValue::S(text) => ::ion_rs::Element::from(text.clone()),
        AttributeValue::N(number) => ion_number(number),
        AttributeValue::B(bytes) => ion_blob(bytes),
        AttributeValue::Ss(members) => ion_set(
            members
                .iter()
                .map(|text| ::ion_rs::Element::from(text.clone()))
                .collect(),
            ION_STRING_SET_ANNOTATION,
        ),
        AttributeValue::Ns(members) => ion_set(
            members.iter().map(|number| ion_number(number)).collect(),
            ION_NUMBER_SET_ANNOTATION,
        ),
        AttributeValue::Bs(members) => ion_set(
            members.iter().map(|bytes| ion_blob(bytes)).collect(),
            ION_BINARY_SET_ANNOTATION,
        ),
        AttributeValue::M(members) => ion_item(members),
        AttributeValue::L(members) => ::ion_rs::Element::from(::ion_rs::Value::List(
            ::ion_rs::Sequence::new(members.iter().map(ion_value).collect::<Vec<_>>()),
        )),
        // The `NULL` attribute is "an attribute with an unknown or undefined state", which
        // is Ion's own null. The member's value is always `true` — a stored `NULL` carries
        // no other state — so the Ion form holds everything the attribute does.
        AttributeValue::Null(_) => ::ion_rs::Element::null(::ion_rs::IonType::Null),
        AttributeValue::Bool(flag) => ::ion_rs::Element::from(*flag),
    }
}

/// One set's members as the annotated list the Ion rendering writes a set as
/// ([`ION_STRING_SET_ANNOTATION`]).
fn ion_set(members: Vec<::ion_rs::Element>, annotation: &str) -> ::ion_rs::Element {
    ::ion_rs::Element::from(::ion_rs::Value::List(::ion_rs::Sequence::new(members)))
        .with_annotations([annotation])
}

/// One binary attribute's bytes as the Ion blob that holds them — the bytes themselves,
/// where the DynamoDB JSON rendering has to base64 them to carry them in a string.
fn ion_blob(bytes: &[u8]) -> ::ion_rs::Element {
    ::ion_rs::Element::from(::ion_rs::Value::Blob(::ion_rs::Bytes::from(bytes.to_vec())))
}

/// One `N` attribute as the Ion DECIMAL that holds it.
///
/// A DynamoDB number is an exact decimal of up to 38 significant digits, which is what an
/// Ion decimal is — so the stored digits are carried over exactly, rather than through a
/// binary float that cannot hold them. The text is the stored canonical form
/// ([`canonical_number_text`]), read by the Ion implementation's own reader from that
/// number written in Ion's decimal syntax: Ion marks a decimal's exponent with `d` and
/// reads a digit string with no fractional part or exponent as an INTEGER, so a whole
/// number carries the empty fraction that makes it a decimal.
///
/// A text the reader cannot read is written as no number at all rather than as a value of
/// some other type, and it is REPORTED: a stored number is canonical, so reaching it means
/// the rendering lost an attribute's value, which is a fault of this emulator rather than of
/// the request and belongs in its log.
fn ion_number(number: &str) -> ::ion_rs::Element {
    let decimal = match number.find(['e', 'E']) {
        Some(at) => format!("{}d{}", &number[..at], &number[at + 1..]),
        None if number.contains('.') => number.to_string(),
        None => format!("{number}."),
    };
    ::ion_rs::Element::read_one(decimal.as_bytes()).unwrap_or_else(|error| {
        ::tracing::error!(
            %error,
            "an exported number could not be written as an Amazon Ion decimal"
        );
        ::ion_rs::Element::null(::ion_rs::IonType::Decimal)
    })
}
