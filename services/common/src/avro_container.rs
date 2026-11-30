// SPDX-License-Identifier: CC0-1.0

//! The ONE reading of whether an Apache Avro OBJECT CONTAINER a caller supplied can be
//! read under a bound, for every service that reads one.
//!
//! An Avro container is bytes a CALLER controls, and the size of what reading it holds is
//! not bounded by the size of the container: two shapes of it expand without reference to
//! the bytes they were stored as, and both are decided by the container's own HEADER, which
//! is why they are answered before its first entry is built.
//!
//! * A COMPRESSED block is decompressed whole, by the format's own reader, before one entry
//!   of it is handed back, and what it expands to is not bounded by the bytes it was stored
//!   as.
//! * A COLLECTION — an Avro `array` or `map` — is encoded as a declared COUNT followed by
//!   its items, and an item of some types is encoded in no bytes at all, so a container of a
//!   few hundred bytes can declare a very large number of values to build.
//! * A TYPE THE DOCUMENT DECLARES ITSELF and references again is read by the format as the
//!   same type, so a record one of whose fields is the record decodes to a value as deep as
//!   the entry's own union tags go — which is the container's choice and not the reader's.
//!
//! A container that is either is refused by [`bounded_read`] rather than read. What is left
//! expands by no more than the constant factor a decoded value costs over its own encoding,
//! so the bytes a caller sent bound what reading them holds — which is the bound a
//! caller-supplied container has.
//!
//! The header is read with the format's OWN decoder, against the schema the Avro
//! specification declares for it, and the schema the header carries is read as the JSON
//! document it is written as: nothing here takes a container apart by hand. The REFUSAL is
//! handed back as what was wrong ([`UnboundedContainer`]) rather than as a sentence, so each
//! service words it in its own vocabulary.

use serde_json::Value;

/// The Avro object-container HEADER, as the Avro specification declares its schema: the
/// magic bytes, the metadata map every container carries its codec and its schema in, and
/// the sync marker.
const CONTAINER_HEADER_SCHEMA: &str = r#"{
  "type": "record",
  "name": "org.apache.avro.file.Header",
  "fields": [
    { "name": "magic", "type": { "type": "fixed", "name": "Magic", "size": 4 } },
    { "name": "meta", "type": { "type": "map", "values": "bytes" } },
    { "name": "sync", "type": { "type": "fixed", "name": "Sync", "size": 16 } }
  ]
}"#;

/// The header member a container declares the codec its blocks are coded with in.
const CODEC_METADATA: &str = "avro.codec";

/// The header member a container declares the schema of its entries in.
const SCHEMA_METADATA: &str = "avro.schema";

/// The codec of a container whose blocks are stored AS THEY STAND, which is the only one a
/// bounded read admits.
const NULL_CODEC: &str = "null";

/// The type names of the Avro COLLECTIONS: the two whose values a container declares a COUNT
/// of rather than carrying each of them. A schema document writes either as an object naming
/// the type, which is the one place this is read from.
const COLLECTION_TYPES: &[&str] = &["array", "map"];

/// How deep a walk of a caller-supplied schema document goes, and how many nodes it visits,
/// before the document is refused as more involved than this reader reads. CHOSEN: how far a
/// walk of a caller's document goes is this reader's own business and never the document's.
const MAX_SCHEMA_DEPTH: usize = 32;

/// See [`MAX_SCHEMA_DEPTH`].
const MAX_SCHEMA_NODES: usize = 4096;

/// Why a read of a container cannot be bounded. Each variant is a different thing to say to
/// a caller, so the service that asked words its own refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnboundedContainer {
    /// The bytes did not read as an Avro container header at all, with the reason the
    /// format's own decoder gave.
    Unreadable(String),
    /// Its blocks are coded with this codec, whose decompressed size the stored bytes do not
    /// bound.
    Codec(String),
    /// Its entries are declared with this collection type, whose decoded size a declared
    /// count sets rather than the bytes it was encoded from.
    Collection(String),
    /// Its entries are declared with a type the document DECLARES ITSELF and references
    /// again, so how deep the value one entry decodes to nests is the container's to choose
    /// rather than the reader's.
    DocumentsOwnType,
    /// Its declared schema nests deeper, or holds more nodes, than this reader walks.
    TooInvolved,
}

/// `Ok(())` when a read of the container `body` can be bounded: its blocks stored as they
/// stand, and its entries declared by a schema naming no collection.
///
/// Ask this BEFORE opening the container, and bound what the format itself allocates while
/// decoding one value beside it (`apache_avro::max_allocation_bytes`): together they are what
/// keeps the work of reading a caller-supplied container within a constant factor of the
/// bytes the caller sent.
pub fn bounded_read(body: &[u8]) -> Result<(), UnboundedContainer> {
    use ::apache_avro::types::Value as AvroValue;

    let unreadable =
        |reason: ::apache_avro::Error| UnboundedContainer::Unreadable(reason.to_string());
    let schema = ::apache_avro::Schema::parse_str(CONTAINER_HEADER_SCHEMA).map_err(unreadable)?;
    let mut reading = body;
    let header =
        ::apache_avro::from_avro_datum(&schema, &mut reading, None).map_err(unreadable)?;
    let AvroValue::Record(members) = header else {
        return Err(UnboundedContainer::Unreadable(
            "the bytes declare no container header".to_string(),
        ));
    };
    let metadata = members
        .iter()
        .find(|(member, _)| member == "meta")
        .and_then(|(_, value)| match value {
            AvroValue::Map(metadata) => Some(metadata),
            _ => None,
        });
    let declared = |name: &str| {
        metadata
            .and_then(|metadata| metadata.get(name))
            .and_then(|value| match value {
                AvroValue::Bytes(text) => Some(String::from_utf8_lossy(text).to_string()),
                _ => None,
            })
    };
    // A container declaring NO codec is one stored as it stands, which is what the format
    // reads a header carrying no such member as.
    match declared(CODEC_METADATA) {
        None => {}
        Some(codec) if codec.trim() == NULL_CODEC => {}
        Some(codec) => return Err(UnboundedContainer::Codec(codec)),
    }
    // A container declaring no schema at all is one the format's own reader refuses, which it
    // reports when the container is opened.
    let Some(entries) = declared(SCHEMA_METADATA) else {
        return Ok(());
    };
    let entries: Value = ::serde_json::from_str(&entries)
        .map_err(|reason| UnboundedContainer::Unreadable(reason.to_string()))?;
    collection_free(&entries)
}

/// Whether the schema document `declared` names no collection and no type of its OWN, and
/// nests no deeper and holds no more nodes than this reader walks.
///
/// A document may DECLARE a named type and then reference that name again, which the format
/// reads as the same type: a record one of whose fields is typed by the record itself is three
/// lines long and decodes to a value as deep as the entry's own bytes carry union tags for, so
/// how far the format's decoder recurses over ONE entry would be the container's to choose
/// rather than the reader's. So such a reference is refused with the collections, before the
/// decoder is handed the container at all.
///
/// Iterative, with a node budget and a depth bound, for the reason [`MAX_SCHEMA_DEPTH`]
/// states.
fn collection_free(declared: &Value) -> Result<(), UnboundedContainer> {
    let nodes = schema_nodes(declared)?;
    // What the document declares a NAME for, which is what tells a reference to a type of its
    // own from a reference to one of the format's own types. A declaration's name is matched
    // by the LAST part of it ([`simple_name`]): the format resolves a reference by the type's
    // full name, which carries the namespace the declaration states or inherits, so a
    // reference written either way reaches the same type and either way is refused.
    let mut names: ::std::collections::HashSet<&str> = ::std::collections::HashSet::new();
    for node in &nodes {
        let Some(members) = node.as_object() else {
            continue;
        };
        let Some(kind) = members.get("type").and_then(Value::as_str) else {
            continue;
        };
        if COLLECTION_TYPES.contains(&kind) {
            return Err(UnboundedContainer::Collection(kind.to_string()));
        }
        if NAMED_TYPES.contains(&kind) {
            if let Some(name) = members.get("name").and_then(Value::as_str) {
                names.insert(simple_name(name));
            }
        }
    }
    // A TYPE REFERENCE is a string: the `type` of a declaration, or one branch of a union,
    // which is the array a schema document writes a union as.
    let references = |named: &str| names.contains(simple_name(named));
    for node in &nodes {
        let referenced = match node {
            Value::Object(members) => members.get("type").and_then(Value::as_str),
            Value::Array(branches) => branches
                .iter()
                .find_map(|branch| branch.as_str().filter(|named| references(named))),
            _ => None,
        };
        if referenced.is_some_and(references) {
            return Err(UnboundedContainer::DocumentsOwnType);
        }
    }
    Ok(())
}

/// The LAST part of a type name the format resolves by its full name: the name itself where it
/// states no namespace, and the name inside the namespace where it does.
///
/// A declaration states its namespace beside its name or inherits one from the declaration
/// enclosing it, and a reference may be written as either the full name or, inside that same
/// namespace, the name alone — so what two of them have in common, whichever way each is
/// written, is this last part. Comparing it refuses a reference a namespace would otherwise
/// hide, and never admits one.
fn simple_name(named: &str) -> &str {
    named.rsplit('.').next().unwrap_or(named)
}

/// The type names a schema document DECLARES rather than references: the three the Avro
/// specification gives a name of their own.
const NAMED_TYPES: &[&str] = &["record", "enum", "fixed"];

/// Every node of the schema document `declared`, or the refusal for one that nests deeper or
/// holds more nodes than this reader walks.
///
/// ONE bounded walk, so every reading of the document below it is over at most
/// [`MAX_SCHEMA_NODES`] nodes however many the document states.
fn schema_nodes(declared: &Value) -> Result<Vec<&Value>, UnboundedContainer> {
    let mut held: Vec<&Value> = Vec::new();
    let mut walking: Vec<(&Value, usize)> = vec![(declared, 0)];
    while let Some((node, depth)) = walking.pop() {
        if held.len() >= MAX_SCHEMA_NODES || depth > MAX_SCHEMA_DEPTH {
            return Err(UnboundedContainer::TooInvolved);
        }
        held.push(node);
        let deeper = depth.saturating_add(1);
        match node {
            Value::Object(members) => {
                for (_, value) in members {
                    walking.push((value, deeper));
                }
            }
            // A JSON array in a schema document is a UNION of the schemas it holds.
            Value::Array(branches) => {
                for value in branches {
                    walking.push((value, deeper));
                }
            }
            _ => {}
        }
    }
    Ok(held)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A container of `rows` records of one string column, written by the format's own
    /// writer with the codec the argument names.
    fn container(codec: Option<::apache_avro::Codec>, rows: usize) -> Vec<u8> {
        use ::apache_avro::types::Value as AvroValue;

        let schema = ::apache_avro::Schema::parse_str(
            r#"{"type":"record","name":"row","fields":[{"name":"text","type":"string"}]}"#,
        )
        .expect("the writer schema parses");
        let mut writer = match codec {
            None => ::apache_avro::Writer::new(&schema, Vec::new()),
            Some(codec) => ::apache_avro::Writer::with_codec(&schema, Vec::new(), codec),
        };
        for index in 0..rows {
            writer
                .append(AvroValue::Record(vec![(
                    "text".to_string(),
                    AvroValue::String(format!("row-{index}")),
                )]))
                .expect("the writer takes a row of its own schema");
        }
        writer.into_inner().expect("the container is written")
    }

    /// A container whose entries are declared with a collection, so one entry's decoded size
    /// is set by a count it declares rather than by the bytes it was stored as.
    fn collection_container(values: usize) -> Vec<u8> {
        use ::apache_avro::types::Value as AvroValue;

        let schema = ::apache_avro::Schema::parse_str(
            r#"{"type":"record","name":"row","fields":[
                 {"name":"held","type":{"type":"array","items":"long"}}]}"#,
        )
        .expect("the writer schema parses");
        let mut writer = ::apache_avro::Writer::new(&schema, Vec::new());
        writer
            .append(AvroValue::Record(vec![(
                "held".to_string(),
                AvroValue::Array(vec![AvroValue::Long(0); values]),
            )]))
            .expect("the writer takes a row of its own schema");
        writer.into_inner().expect("the container is written")
    }

    /// The Avro schema of a container whose entries are declared with a type the document
    /// DECLARES ITSELF: a record one of whose fields the record is again, so the value one
    /// entry decodes to nests as deep as that entry's own union tags go.
    const RECURSIVE_SCHEMA: &str = r#"{
      "type": "record",
      "name": "entry",
      "fields": [{ "name": "next", "type": ["null", "entry"], "default": null }]
    }"#;

    /// The same document with the declaration inside a NAMESPACE and the reference written as
    /// the type's full name, which the format resolves to that same type.
    const NAMESPACED_RECURSIVE_SCHEMA: &str = r#"{
      "type": "record",
      "namespace": "ns",
      "name": "entry",
      "fields": [{ "name": "next", "type": ["null", "ns.entry"], "default": null }]
    }"#;

    /// One container whose single entry is one level of the type `declared` declares, written
    /// by the format's own writer: each level is one union tag, so the container stays small
    /// however deep the value it holds.
    fn recursive_container(declared: &str) -> Vec<u8> {
        use ::apache_avro::types::Value as AvroValue;

        let schema = ::apache_avro::Schema::parse_str(declared).expect("the schema parses");
        let innermost = AvroValue::Record(vec![(
            "next".to_string(),
            AvroValue::Union(0, Box::new(AvroValue::Null)),
        )]);
        let entry = AvroValue::Record(vec![(
            "next".to_string(),
            AvroValue::Union(1, Box::new(innermost)),
        )]);
        let mut writer = ::apache_avro::Writer::new(&schema, Vec::new());
        writer
            .append(entry)
            .expect("the writer takes a row of its own schema");
        writer.into_inner().expect("the container is written")
    }

    /// RULE: a container a read can be bounded of is one whose blocks are stored as they
    /// stand and whose entries name no collection; every other shape is refused for WHAT is
    /// unbounded about it, whatever its own size.
    #[test]
    fn a_container_whose_decoded_size_its_bytes_do_not_bound_is_refused() {
        // (case, the container, what must be answered about it)
        let rows: Vec<(&str, Vec<u8>, Result<(), UnboundedContainer>)> = vec![
            ("an empty container", container(None, 0), Ok(())),
            ("one entry, stored as it stands", container(None, 1), Ok(())),
            ("many entries, stored as they stand", container(None, 500), Ok(())),
            (
                "entries compressed with deflate",
                container(Some(::apache_avro::Codec::Deflate), 500),
                Err(UnboundedContainer::Codec("deflate".to_string())),
            ),
            (
                "entries declared with a collection",
                collection_container(4),
                Err(UnboundedContainer::Collection("array".to_string())),
            ),
            (
                "a collection of many values in few bytes",
                collection_container(100_000),
                Err(UnboundedContainer::Collection("array".to_string())),
            ),
            (
                "entries declared with a type the document declares itself",
                recursive_container(RECURSIVE_SCHEMA),
                Err(UnboundedContainer::DocumentsOwnType),
            ),
            (
                "that type declared in a namespace and referenced by its full name",
                recursive_container(NAMESPACED_RECURSIVE_SCHEMA),
                Err(UnboundedContainer::DocumentsOwnType),
            ),
            (
                "bytes that are no container at all",
                b"not-a-container".to_vec(),
                Err(UnboundedContainer::Unreadable(String::new())),
            ),
            (
                "no bytes at all",
                Vec::new(),
                Err(UnboundedContainer::Unreadable(String::new())),
            ),
        ];
        for (case, body, expected) in rows {
            let answered = bounded_read(&body);
            // An unreadable container carries the format's own reason, which is its
            // library's wording and not this module's, so only the CLASS is compared.
            let comparable = match answered.clone() {
                Err(UnboundedContainer::Unreadable(_)) => {
                    Err(UnboundedContainer::Unreadable(String::new()))
                }
                other => other,
            };
            assert_eq!(
                comparable, expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }

    /// RULE: a schema document that nests deeper than this reader walks is refused rather
    /// than walked, whatever it declares further down.
    #[test]
    fn a_schema_document_deeper_than_this_reader_walks_is_refused() {
        let mut declared = Value::String("long".to_string());
        for _ in 0..(MAX_SCHEMA_DEPTH + 2) {
            declared = ::serde_json::json!({ "items": declared });
        }
        let answered = collection_free(&declared);
        assert_eq!(
            answered,
            Err(UnboundedContainer::TooInvolved),
            "case \"a document nesting past the bound\": expected it to be refused, got \
             {answered:?}"
        );
    }
}
