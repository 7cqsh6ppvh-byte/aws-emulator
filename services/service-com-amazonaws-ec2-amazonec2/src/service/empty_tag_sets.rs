// SPDX-License-Identifier: CC0-1.0

//! The `tagSet` element a reported EC2 shape does NOT carry when it holds no tags.
//!
//! # The gap this closes
//!
//! A modelled tag list is an optional member, and the framework's XML writer renders a
//! list member as its wrapper element whatever the list holds
//! (`vendor/smithy-schema-server/src/xml.rs`'s `write_list` opens and closes the element
//! before any item is written). So a resource whose stored tag list is PRESENT AND EMPTY
//! — a resource nothing ever tagged, and one whose last tag `DeleteTags` removed — leaves
//! this emulator carrying `<tagSet/>`, where the live wire answers those resources with no
//! `tagSet` element at all. A client that reads the element's PRESENCE to decide whether a
//! resource still carries tags (every SDK that maps an absent element to a null collection
//! and an empty one to an empty collection does) concludes the resource still has a tag
//! collection after its last tag was removed.
//!
//! # Why this is a fact of the reported SHAPE
//!
//! It is not a blanket protocol rule: the live wire DOES answer an empty `tagSet` on some
//! reported shapes — the recorded answers of `DescribeVpcClassicLink`,
//! `GetSecurityGroupsForVpc`, `GetSubnetCidrReservations`, `DescribeManagedPrefixLists` for
//! an AWS-managed list, an instance event window's association target and
//! `GetIpamPoolAllocations` all carry the element present and empty for a record with no
//! tags. The shapes whose recorded answer OMITS it are catalogued here
//! ([`SHAPES_REPORTED_WITHOUT_AN_EMPTY_TAG_SET`]), keyed on the shape rather than on the
//! operation, so the rule reaches every operation that reports one of them — a describe, a
//! create, a modify, a delete — rather than being restated per handler, and reaches it
//! however the resource came to hold no tags.
//!
//! The structural place for this is the XML writer, which a service crate cannot edit
//! (`vendor/` is read-only), so it is done on the SERVICE side at the one seam where this
//! service renders a success body ([`super::Ec2QueryEnvelope::serialize_output`]), the same
//! seam the recorded elements ([`super::recorded_response_members`]) and the decimal
//! rendering of a floating-point member are written at. Nothing else about the walk
//! changes: the element's name, its order and its schema stay the ones the model gave it,
//! a tag list that holds anything is written exactly as before, and every OTHER list member
//! — an empty `ipPermissions`, an empty `cidrBlockAssociationSet` — is left alone.

use ::aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use ::aws_smithy_schema::Schema;
use ::aws_smithy_types::{BigDecimal, BigInteger, DateTime, Document};

use super::recorded_response_members::{declaring_shape, EC2_NAMESPACE};

/// The modelled member names a reported shape's OWN tags sit under in this model: `Tags`
/// for every shape the catalogue below names (`Address$Tags`, `Vpc$Tags`, …, each with
/// `@xmlName` `tagSet`), and `TagSet` for the one shape that spells the member itself that
/// way (`NetworkInterface$TagSet`), so a catalogue entry is read the same whichever
/// spelling its shape uses.
const TAG_LIST_MEMBERS: [&str; 2] = ["Tags", "TagSet"];

/// The reported shapes the live wire answers with NO `tagSet` element when the resource
/// holds no tags.
///
/// Each entry is recorded behaviour of the shape: a replay of the tag plane of an Elastic
/// IP address, a launch template, a security group, a subnet and a VPC — create the
/// resource with a tag, remove that last tag, read the resource back — has the recorded
/// response carrying the resource with no `tagSet` member, where this emulator wrote the
/// empty element. A shape is listed here only on that evidence, because the live wire
/// renders the empty element on other shapes (see this module's header).
const SHAPES_REPORTED_WITHOUT_AN_EMPTY_TAG_SET: [&str; 5] = [
    "Address",
    "LaunchTemplate",
    "SecurityGroup",
    "Subnet",
    "Vpc",
];

/// Whether `schema` is the tag-list member of a shape [`SHAPES_REPORTED_WITHOUT_AN_EMPTY_TAG_SET`]
/// names.
///
/// `schema` is the MEMBER schema the codec was handed for the list, whose shape id is
/// `<namespace>#<Shape>$<member>` — so the member name says it is the shape's tags and
/// the declaring shape says which shape's ([`declaring_shape`]). Asking both is what keeps
/// a member merely NAMED `Tags` on another shape, and a list of tag SPECIFICATIONS a
/// request carried, out of the rule.
fn omits_an_empty_tag_set(schema: &Schema) -> bool {
    if schema.shape_id().namespace() != EC2_NAMESPACE {
        return false;
    }
    if !schema
        .member_name()
        .is_some_and(|member| TAG_LIST_MEMBERS.contains(&member))
    {
        return false;
    }
    declaring_shape(schema)
        .is_some_and(|shape| SHAPES_REPORTED_WITHOUT_AN_EMPTY_TAG_SET.contains(&shape.as_str()))
}

/// How many values `write_elements` writes, counted WITHOUT writing any of them.
///
/// The codec hands a list to its serializer as a closure that writes the elements, not as a
/// collection, so this is how a list's length is known at this seam: the closure is run
/// against a serializer that writes nothing and counts ([`CountingSerializer`]). It only
/// ever walks a list the catalogue names — a resource's own tags — and the closure writes
/// those elements and nothing else, so running it twice renders exactly what running it
/// once would.
fn written_elements(
    write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
) -> Result<usize, SerdeError> {
    let mut counted = CountingSerializer { elements: 0 };
    write_elements(&mut counted)?;
    Ok(counted.elements)
}

/// One output shape, serialized with the empty tag list of a catalogued shape left out.
///
/// Two callers need it, for the reason [`service_common::query_decimal_floats::DecimalFloatsRef`]
/// states for its own wrapper: the seam that renders this service's success body wraps the
/// body here, and a structure NESTED under it is re-wrapped as the walk enters it, because
/// the codec walks a nested structure with its OWN serializer — and the member this rule is
/// about is never the output's own (it sits inside a reported resource, inside a list of
/// them).
pub struct WithoutEmptyTagSets<'a>(pub &'a dyn SerializableStruct);

impl SerializableStruct for WithoutEmptyTagSets<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        self.0.serialize_members(&mut TagSetSerializer { inner: s })
    }
}

/// The serializer the wrapped output is walked with: every call is forwarded to the next
/// serializer out unchanged, except the empty tag list of a catalogued shape, which is not
/// forwarded at all — and a structure or a collection, which is re-entered so the rule
/// reaches every depth.
struct TagSetSerializer<'a> {
    inner: &'a mut dyn ShapeSerializer,
}

impl ShapeSerializer for TagSetSerializer<'_> {
    fn write_struct(
        &mut self,
        schema: &Schema,
        value: &dyn SerializableStruct,
    ) -> Result<(), SerdeError> {
        self.inner.write_struct(schema, &WithoutEmptyTagSets(value))
    }

    /// The one omission: a tag list of a catalogued shape holding nothing writes no element.
    fn write_list(
        &mut self,
        schema: &Schema,
        write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        if omits_an_empty_tag_set(schema) && written_elements(write_elements)? == 0 {
            return Ok(());
        }
        self.inner.write_list(schema, &|inner| {
            write_elements(&mut TagSetSerializer { inner })
        })
    }

    fn write_map(
        &mut self,
        schema: &Schema,
        write_entries: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.inner.write_map(schema, &|inner| {
            write_entries(&mut TagSetSerializer { inner })
        })
    }

    fn write_boolean(&mut self, schema: &Schema, value: bool) -> Result<(), SerdeError> {
        self.inner.write_boolean(schema, value)
    }

    fn write_byte(&mut self, schema: &Schema, value: i8) -> Result<(), SerdeError> {
        self.inner.write_byte(schema, value)
    }

    fn write_short(&mut self, schema: &Schema, value: i16) -> Result<(), SerdeError> {
        self.inner.write_short(schema, value)
    }

    fn write_integer(&mut self, schema: &Schema, value: i32) -> Result<(), SerdeError> {
        self.inner.write_integer(schema, value)
    }

    fn write_long(&mut self, schema: &Schema, value: i64) -> Result<(), SerdeError> {
        self.inner.write_long(schema, value)
    }

    fn write_float(&mut self, schema: &Schema, value: f32) -> Result<(), SerdeError> {
        self.inner.write_float(schema, value)
    }

    fn write_double(&mut self, schema: &Schema, value: f64) -> Result<(), SerdeError> {
        self.inner.write_double(schema, value)
    }

    fn write_big_integer(&mut self, schema: &Schema, value: &BigInteger) -> Result<(), SerdeError> {
        self.inner.write_big_integer(schema, value)
    }

    fn write_big_decimal(&mut self, schema: &Schema, value: &BigDecimal) -> Result<(), SerdeError> {
        self.inner.write_big_decimal(schema, value)
    }

    fn write_string(&mut self, schema: &Schema, value: &str) -> Result<(), SerdeError> {
        self.inner.write_string(schema, value)
    }

    fn write_blob(&mut self, schema: &Schema, value: &[u8]) -> Result<(), SerdeError> {
        self.inner.write_blob(schema, value)
    }

    fn write_timestamp(&mut self, schema: &Schema, value: &DateTime) -> Result<(), SerdeError> {
        self.inner.write_timestamp(schema, value)
    }

    fn write_document(&mut self, schema: &Schema, value: &Document) -> Result<(), SerdeError> {
        self.inner.write_document(schema, value)
    }

    fn write_null(&mut self, schema: &Schema) -> Result<(), SerdeError> {
        self.inner.write_null(schema)
    }
}

/// A serializer that writes NOTHING and counts the values written to it, so a list's length
/// is known before the list is written ([`written_elements`]).
///
/// A structure, a nested list and a nested map count as the ONE value they are and are not
/// entered: the count wanted is of the elements of the list being asked about, and entering
/// them would do work for a value this never writes.
struct CountingSerializer {
    /// The values written so far.
    elements: usize,
}

impl ShapeSerializer for CountingSerializer {
    fn write_struct(
        &mut self,
        _schema: &Schema,
        _value: &dyn SerializableStruct,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_list(
        &mut self,
        _schema: &Schema,
        _write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_map(
        &mut self,
        _schema: &Schema,
        _write_entries: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_boolean(&mut self, _schema: &Schema, _value: bool) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_byte(&mut self, _schema: &Schema, _value: i8) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_short(&mut self, _schema: &Schema, _value: i16) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_integer(&mut self, _schema: &Schema, _value: i32) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_long(&mut self, _schema: &Schema, _value: i64) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_float(&mut self, _schema: &Schema, _value: f32) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_double(&mut self, _schema: &Schema, _value: f64) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_big_integer(
        &mut self,
        _schema: &Schema,
        _value: &BigInteger,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_big_decimal(
        &mut self,
        _schema: &Schema,
        _value: &BigDecimal,
    ) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_string(&mut self, _schema: &Schema, _value: &str) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_blob(&mut self, _schema: &Schema, _value: &[u8]) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_timestamp(&mut self, _schema: &Schema, _value: &DateTime) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_document(&mut self, _schema: &Schema, _value: &Document) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }

    fn write_null(&mut self, _schema: &Schema) -> Result<(), SerdeError> {
        self.elements += 1;
        Ok(())
    }
}
