// SPDX-License-Identifier: CC0-1.0

//! How the ELEMENTS of a collection member of an AWS Query (`awsQuery`) request are named,
//! for every service whose front door is that protocol.
//!
//! A collection member of such a request is carried as a run of indexed form fields, and the
//! segment between the member and the index names the collection's ELEMENT. Smithy gives that
//! segment a default spelling — `member` for a list's element, `key` and `value` for a map
//! entry's two halves — and a model may rename it with `@xmlName` on the collection's own
//! member, which is what the RDS-style Query APIs do (`AvailabilityZones.AvailabilityZone.1`,
//! `Tags.Tag.1.Key`). AWS reads BOTH spellings: a request that names the element by the
//! protocol default is served exactly as one that names it the way the model does, so the
//! modelled name is what a client MAY send rather than the only thing it may send.
//!
//! The framework's own form reader takes the modelled name alone, so a request spelling an
//! element the default way reads as a collection with no elements at all: the member's keys
//! are silently passed over, and the operation is then refused for a list it was in fact
//! given. [`form_body_with_modelled_element_names`] is the reading that closes that gap —
//! the request's own keys with each default element name replaced by the name the model gives
//! it, which the framework's reader then reads unchanged.
//!
//! This is a fact of the PROTOCOL rather than of any operation or any one service: every
//! collection member of every operation of such a front door is named the same way, and the
//! renaming happens while the request is read, ahead of the handler. So the rule lives here,
//! in the crate the services share, and a front door takes it by serving
//! [`crate::query_boolean_values::QueryBooleanValues`] from `Service::override_protocol`,
//! which reads a request's form body through it — a service that serves the framework's
//! protocol unchanged keeps the framework's reading until it does.
//!
//! ## What the walk can resolve
//!
//! An element name is only known from the SCHEMA, so a key is renamed only as far as the
//! schemas a request's input carries reach: the operation input's own members, and for a
//! collection among them the element name on that member. A generated member schema does not
//! carry the members of the shape it targets, so a collection nested inside another shape
//! keeps the spelling the request used — and the segments after an element name are carried
//! across untouched, which is what leaves a list of structures (`Tags.Tag.1.Key`) addressed
//! as the request addressed it.

use std::collections::BTreeSet;

use aws_smithy_schema::{Schema, ShapeType};
use aws_smithy_schema_server::parse_form_urlencoded;

/// Smithy's default name for a LIST's element, the segment a wrapped list interposes between
/// the member and the index.
pub const DEFAULT_LIST_ELEMENT_NAME: &str = "member";

/// Smithy's default name for the KEY half of a map entry.
pub const DEFAULT_MAP_KEY_NAME: &str = "key";

/// Smithy's default name for the VALUE half of a map entry.
pub const DEFAULT_MAP_VALUE_NAME: &str = "value";

/// The segment a wrapped MAP interposes between the member and the index. The query codec
/// takes it verbatim — no `@xmlName` renames it — so it is a segment this walk steps over
/// rather than one it can rewrite.
const MAP_ENTRY_SEGMENT: &str = "entry";

/// The characters a renamed key is written with: the ones an identifier of a Smithy model is
/// spelled in, plus the dot that separates the path's segments. A rename is only applied when
/// the whole key is made of them, so the rewritten field needs no percent-encoding and cannot
/// change which bytes the reader sees for any other key.
fn is_plain_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')
}

/// The name a COLLECTION's element carries: the `@xmlName` the model puts on the collection's
/// inner member, else the Smithy default for that slot.
fn modelled_element_name(inner: Option<&Schema>, default: &'static str) -> String {
    inner
        .and_then(|member| member.xml_name())
        .map(|name| name.value().to_string())
        .unwrap_or_else(|| default.to_string())
}

/// The key segment a STRUCTURE member occupies on this wire: its `@xmlName` else its member
/// name, taken verbatim — the resolution `awsQuery` prescribes.
fn member_key(member: &Schema) -> &str {
    member
        .xml_name()
        .map(|name| name.value())
        .or_else(|| member.member_name())
        .unwrap_or_default()
}

/// Step over a LIST's element segment, appending to `out` the name the model gives it.
///
/// Answers whether the segment was RENAMED: the request named the element the default way and
/// the model names it another. A flattened list carries the index here instead, which is no
/// element name and so is carried across as it stands.
fn push_list_element_name<'a>(
    segments: &mut impl Iterator<Item = &'a str>,
    member: &Schema,
    out: &mut String,
) -> bool {
    let Some(segment) = segments.next() else {
        return false;
    };
    let element = modelled_element_name(member.member(), DEFAULT_LIST_ELEMENT_NAME);
    out.push('.');
    if segment == DEFAULT_LIST_ELEMENT_NAME && element != DEFAULT_LIST_ELEMENT_NAME {
        out.push_str(&element);
        return true;
    }
    out.push_str(segment);
    false
}

/// Step over a MAP entry's segments, appending to `out` the names the model gives its key and
/// value, and answer whether either was renamed.
///
/// The entry segment itself ([`MAP_ENTRY_SEGMENT`]) and the index are carried across as they
/// stand; a flattened map carries the index where the entry segment would be.
fn push_map_element_name<'a>(
    segments: &mut impl Iterator<Item = &'a str>,
    member: &Schema,
    out: &mut String,
) -> bool {
    let Some(segment) = segments.next() else {
        return false;
    };
    out.push('.');
    out.push_str(segment);
    if segment == MAP_ENTRY_SEGMENT {
        let Some(index) = segments.next() else {
            return false;
        };
        out.push('.');
        out.push_str(index);
    }
    let Some(segment) = segments.next() else {
        return false;
    };
    let key_name = modelled_element_name(member.key(), DEFAULT_MAP_KEY_NAME);
    let value_name = modelled_element_name(member.member(), DEFAULT_MAP_VALUE_NAME);
    out.push('.');
    if segment == DEFAULT_MAP_KEY_NAME && key_name != segment {
        out.push_str(&key_name);
        return true;
    }
    if segment == DEFAULT_MAP_VALUE_NAME && value_name != segment {
        out.push_str(&value_name);
        return true;
    }
    out.push_str(segment);
    false
}

/// `key`, with the collection element name the request spelled the default way replaced by the
/// name `input` gives it — or `None` when the key already names it as the model does, names no
/// member of the input, or addresses no collection at all.
fn key_with_modelled_element_names(key: &str, input: &Schema) -> Option<String> {
    let mut segments = key.split('.');
    let member_segment = segments.next()?;
    let member = input
        .members()
        .iter()
        .copied()
        .find(|member| member_key(member) == member_segment)?;
    let mut out = String::with_capacity(key.len());
    out.push_str(member_segment);
    let renamed = match member.shape_type() {
        ShapeType::List => push_list_element_name(&mut segments, member, &mut out),
        ShapeType::Map => push_map_element_name(&mut segments, member, &mut out),
        _ => false,
    };
    // Everything the walk did not resolve stays exactly as the request spelled it.
    for segment in segments {
        out.push('.');
        out.push_str(segment);
    }
    renamed.then_some(out)
}

/// One `name=value` field of the form body with its name renamed, as `(the renamed name, the
/// whole field)`, or `None` when the field stands as the request sent it.
///
/// The VALUE's bytes are carried across untouched — only the name is rewritten — so nothing
/// about how the request encoded its values is re-decided here, and a value in no text encoding
/// at all reaches the reader exactly as it arrived. A rename that would collide with a key the
/// request ALREADY carries is declined: the request named that collection both ways, and merging
/// the two spellings would make one list out of two runs of indices.
fn renamed_field(
    field: &[u8],
    input: &Schema,
    carried: &BTreeSet<String>,
) -> Option<(String, Vec<u8>)> {
    let (name, _) = parse_form_urlencoded(field).into_iter().next()?;
    let renamed = key_with_modelled_element_names(&name, input)?;
    if carried.contains(&renamed) || !renamed.bytes().all(is_plain_key_byte) {
        return None;
    }
    let mut out: Vec<u8> = renamed.clone().into_bytes();
    if let Some(at) = field.iter().position(|byte| *byte == b'=') {
        out.push(b'=');
        out.extend_from_slice(&field[at + 1..]);
    }
    Some((renamed, out))
}

/// The request's form `body` with every collection element name it spelled the Smithy default
/// way replaced by the name `input` gives that element, or `None` when it names every one of
/// them as the model does and there is nothing to rewrite.
///
/// The output is the same body, field for field and value for value, with only those names
/// rewritten — so the framework's own reader reads it exactly as it reads a request that named
/// them the modelled way.
///
/// No rename may land on a key already in the body, whether the request SENT that key or an
/// earlier field of this same pass was rewritten to it: two fields rewritten to one key would
/// put two values under one element, and only one of them could be read. The first of them is
/// renamed and the rest are left as the request spelled them.
pub fn form_body_with_modelled_element_names(body: &[u8], input: &Schema) -> Option<Vec<u8>> {
    let carried: BTreeSet<String> = parse_form_urlencoded(body)
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let mut rewritten: Vec<u8> = Vec::with_capacity(body.len());
    let mut produced: BTreeSet<String> = BTreeSet::new();
    let mut changed = false;
    for (at, field) in body.split(|byte| *byte == b'&').enumerate() {
        if at > 0 {
            rewritten.push(b'&');
        }
        match renamed_field(field, input, &carried) {
            Some((renamed, whole)) if !produced.contains(&renamed) => {
                produced.insert(renamed);
                rewritten.extend_from_slice(&whole);
                changed = true;
            }
            _ => rewritten.extend_from_slice(field),
        }
    }
    changed.then_some(rewritten)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aws_smithy_schema::ShapeId;

    /// A list whose element the model RENAMES (`@xmlName` on the list's member), as the
    /// RDS-style Query models name theirs.
    static ZONE: Schema = Schema::new_member(
        ShapeId::from_static("smithy.example#Input$Zones$member", "smithy.example", "member"),
        ShapeType::String,
        "member",
        0,
    )
    .with_xml_name("AvailabilityZone");

    static ZONES: Schema = Schema::new_member(
        ShapeId::from_static("smithy.example#Input$Zones", "smithy.example", "Zones"),
        ShapeType::List,
        "Zones",
        0,
    )
    .with_list_member(&ZONE);

    /// A list whose element the model leaves at the Smithy default.
    static NAME: Schema = Schema::new_member(
        ShapeId::from_static("smithy.example#Input$Names$member", "smithy.example", "member"),
        ShapeType::String,
        "member",
        0,
    );

    static NAMES: Schema = Schema::new_member(
        ShapeId::from_static("smithy.example#Input$Names", "smithy.example", "Names"),
        ShapeType::List,
        "Names",
        1,
    )
    .with_list_member(&NAME);

    /// A map whose key and value the model renames.
    static TAG_KEY: Schema = Schema::new_member(
        ShapeId::from_static("smithy.example#Input$Tags$key", "smithy.example", "key"),
        ShapeType::String,
        "key",
        0,
    )
    .with_xml_name("TagKey");

    static TAG_VALUE: Schema = Schema::new_member(
        ShapeId::from_static("smithy.example#Input$Tags$value", "smithy.example", "value"),
        ShapeType::String,
        "value",
        1,
    )
    .with_xml_name("TagValue");

    static TAGS: Schema = Schema::new_member(
        ShapeId::from_static("smithy.example#Input$Tags", "smithy.example", "Tags"),
        ShapeType::Map,
        "Tags",
        2,
    )
    .with_map_members(&TAG_KEY, &TAG_VALUE);

    /// A scalar member, which no element name belongs to.
    static ENGINE: Schema = Schema::new_member(
        ShapeId::from_static("smithy.example#Input$Engine", "smithy.example", "Engine"),
        ShapeType::String,
        "Engine",
        3,
    );

    static INPUT: Schema = Schema::new_struct(
        ShapeId::from_static("smithy.example#Input", "smithy.example", "Input"),
        ShapeType::Structure,
        &[&ZONES, &NAMES, &TAGS, &ENGINE],
    );

    /// The body a request of `body` is read from, as a string.
    fn rewritten(body: &str) -> Option<String> {
        form_body_with_modelled_element_names(body.as_bytes(), &INPUT)
            .map(|rewritten| String::from_utf8(rewritten).expect("the rewrite stays UTF-8"))
    }

    /// A default element name is replaced by the one the model gives it, wherever the key
    /// carries one — and nothing else about the body moves.
    #[test]
    fn a_default_element_name_is_read_as_the_modelled_one() {
        for (case, body, expected) in [
            (
                "one element of a renamed list",
                "Engine=postgres&Zones.member.1=us-west-2a",
                Some("Engine=postgres&Zones.AvailabilityZone.1=us-west-2a"),
            ),
            (
                "several elements of a renamed list",
                "Zones.member.1=us-west-2a&Zones.member.2=us-west-2b",
                Some("Zones.AvailabilityZone.1=us-west-2a&Zones.AvailabilityZone.2=us-west-2b"),
            ),
            (
                "an index the request spelled with a leading zero",
                "Zones.member.02=us-west-2b",
                Some("Zones.AvailabilityZone.02=us-west-2b"),
            ),
            (
                "the key half of a renamed map entry",
                "Tags.entry.1.key=owner&Tags.entry.1.value=platform",
                Some("Tags.entry.1.TagKey=owner&Tags.entry.1.TagValue=platform"),
            ),
            (
                "a flattened map entry",
                "Tags.1.key=owner",
                Some("Tags.1.TagKey=owner"),
            ),
            (
                "a value whose text the rewrite must not touch",
                "Zones.member.1=us%2Dwest%2D2a+%26+more",
                Some("Zones.AvailabilityZone.1=us%2Dwest%2D2a+%26+more"),
            ),
            (
                "a list the model does not rename",
                "Names.member.1=first",
                None,
            ),
            (
                "a list already named the modelled way",
                "Zones.AvailabilityZone.1=us-west-2a",
                None,
            ),
            (
                "a flattened list, which carries no element name",
                "Zones.1=us-west-2a",
                None,
            ),
            (
                "a body of scalars only",
                "Action=Create&Engine=postgres",
                None,
            ),
            (
                "a member the input does not declare",
                "Absent.member.1=value",
                None,
            ),
            (
                "a member whose value is no collection",
                "Engine.member.1=postgres",
                None,
            ),
            (
                "a request that names one list BOTH ways",
                "Zones.member.1=us-west-2a&Zones.AvailabilityZone.1=us-west-2b",
                None,
            ),
            (
                "two fields that would be rewritten to one key",
                "Zones.member.1=us-west-2a&Zones.%6Dember.1=us-west-2b",
                Some("Zones.AvailabilityZone.1=us-west-2a&Zones.%6Dember.1=us-west-2b"),
            ),
        ] {
            let read = rewritten(body);
            assert_eq!(
                read.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// The segments AFTER an element name belong to the element's own shape, and are carried
    /// across exactly as the request spelled them.
    #[test]
    fn the_segments_under_an_element_are_carried_across() {
        let read = rewritten("Zones.member.1.Nested.member.1=deep");
        assert_eq!(
            read.as_deref(),
            Some("Zones.AvailabilityZone.1.Nested.member.1=deep"),
            "expected only the input member's own element name to be rewritten, got {read:?}"
        );
    }
}
