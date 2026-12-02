// SPDX-License-Identifier: CC0-1.0

//! The response elements a GENERATED-TEMPLATE report renders that this checkout's Smithy model
//! does not declare: the record's `Arn` and its `Name`.
//!
//! # The gap this closes
//!
//! CloudFormation reports a generated template's identity TWICE in every response about one.
//! `GeneratedTemplateId` is "the Amazon Resource Name (ARN) of the generated template"
//! (`smithy_query(query="shape", shape="TemplateSummary")`) and `GeneratedTemplateName` is its
//! name; the live wire writes the SAME ARN again as `<Arn>` and the same name again as
//! `<Name>`, and the model this crate is generated from declares neither. The generated
//! serializer walks the model's members and only those, so a client reading a generated
//! template's ARN or name off those two elements — the spelling every other CloudFormation
//! response uses for an ARN and a name — reads nothing, and a strict reader of the recorded
//! envelope sees a response missing elements the service emits.
//!
//! # Where it is written, and why not in a handler
//!
//! An element the model does not declare cannot be a field of a generated shape (the derive
//! admits exactly the model's member list, so a field with no member behind it does not
//! compile), so it cannot be written from a handler at all. It is written at the one seam where
//! this service renders a body instead — the serializer its responses are written through
//! ([`super`]) — exactly as Amazon EC2's emulator writes the elements its own live wire renders
//! past its model (`services/service-com-amazonaws-ec2-amazonec2/src/service/recorded_response_members.rs`):
//! a member schema built by hand, written straight after the modelled member it accompanies.
//!
//! The rule is the PROTOCOL's — "the element the live wire renders beside this member is
//! written whichever operation reports the shape" — so it reaches every response that carries
//! the pair rather than being restated per handler: the summary a listing reports, and the
//! outputs of the create, the update and the full read ([`REPORTING_SHAPES`]).
//!
//! # Nothing is invented
//!
//! Each element carries the text of the modelled member it accompanies, which the handler read
//! out of the stored record: the ARN the create minted for the record, and the name that record
//! is held under.

use aws_smithy_schema::serde::{SerdeError, ShapeSerializer};
use aws_smithy_schema::{Schema, ShapeId, ShapeType};

/// This service's own namespace: where the shape id of every member the model DOES declare
/// sits, which is what the members below are matched within.
const MODELLED_NAMESPACE: &str = "com.amazonaws.cloudformation";

/// The namespace the fabricated member schemas sit in: NOT this service's own, so a member the
/// model does not declare cannot claim to be modelled, and cannot collide with a member the
/// model may come to declare under the same name (the doctrine
/// `services/service-com-amazonaws-batch-awsbatchv20160810/src/ops/types/container_properties_wire.rs`
/// states for an unmodelled member's shape id).
const RECORDED_NAMESPACE: &str = "com.amazonaws.cloudformation.recorded";

/// The modelled member that carries a generated template's ARN — "the Amazon Resource Name
/// (ARN) of the generated template".
const MODELLED_ARN_MEMBER: &str = "GeneratedTemplateId";

/// The modelled member that carries a generated template's name.
const MODELLED_NAME_MEMBER: &str = "GeneratedTemplateName";

/// The shapes that REPORT a generated template — every shape of this model that declares
/// either member above as something it reports, which is where the live wire renders the two
/// elements beside them.
///
/// The declaring shape is part of the key, not just the member name: the model declares
/// `GeneratedTemplateName` on the INPUT of every operation that addresses a record by name
/// too, and an input is not a response. A model refresh that reports the pair from another
/// shape adds that shape here.
const REPORTING_SHAPES: [&str; 4] = [
    "TemplateSummary",
    "CreateGeneratedTemplateOutput",
    "UpdateGeneratedTemplateOutput",
    "DescribeGeneratedTemplateOutput",
];

/// `<Arn>` on a reported generated template.
///
/// A member schema rather than a modelled one: no shape of this model declares such a member,
/// so the element has no shape of its own to borrow. The XML codec names an element from the
/// member name, which is what makes this write `<Arn>`. The INDEX a member schema carries is
/// how the deserializer dispatches a read to the field that member belongs to; these elements
/// are written and never read — nothing deserializes a response of this service — so it is the
/// position of the member they accompany, as EC2's own recorded elements are.
static RECORDED_ARN: Schema = Schema::new_member(
    ShapeId::from_static(
        "com.amazonaws.cloudformation.recorded#GeneratedTemplate$Arn",
        RECORDED_NAMESPACE,
        "Arn",
    ),
    ShapeType::String,
    "Arn",
    0,
);

/// `<Name>` on a reported generated template — a member schema for the same reason as
/// [`RECORDED_ARN`].
static RECORDED_NAME: Schema = Schema::new_member(
    ShapeId::from_static(
        "com.amazonaws.cloudformation.recorded#GeneratedTemplate$Name",
        RECORDED_NAMESPACE,
        "Name",
    ),
    ShapeType::String,
    "Name",
    0,
);

/// The name of the shape that DECLARES `schema`, when `schema` is a member schema of this
/// service's own model, or `None` for anything else — a member's shape id is
/// `<namespace>#<Shape>$<member>`, so the shape it belongs to is the part between the two
/// separators.
fn declaring_shape(schema: &Schema) -> Option<String> {
    schema.member_name()?;
    if schema.shape_id().namespace() != MODELLED_NAMESPACE {
        return None;
    }
    let id = schema.shape_id().to_string();
    let (_, qualified) = id.split_once('#')?;
    let (shape, _) = qualified.split_once('$')?;
    Some(shape.to_string())
}

/// The element written beside `schema`, for a member of a reported generated template that has
/// one — `None` for every other member, which is what leaves every other element of every
/// response exactly as the framework wrote it.
///
/// The member NAME is the cheap half of the key and the selective one, so it is matched first:
/// the shape id of every other string member of every response this service writes is then
/// never assembled at all.
fn recorded_element(schema: &Schema) -> Option<&'static Schema> {
    let element = match schema.member_name()? {
        MODELLED_ARN_MEMBER => &RECORDED_ARN,
        MODELLED_NAME_MEMBER => &RECORDED_NAME,
        _ => return None,
    };
    let declaring = declaring_shape(schema)?;
    REPORTING_SHAPES
        .contains(&declaring.as_str())
        .then_some(element)
}

/// Write the element the live wire renders beside the member just written, where that member
/// has one: the same text, under the element's own name, in the same position of the same
/// struct.
///
/// A no-op for every other member, so a response about anything else is written byte for byte
/// as the framework's serializer wrote it.
pub fn write_recorded_element(
    serializer: &mut dyn ShapeSerializer,
    schema: &Schema,
    value: &str,
) -> Result<(), SerdeError> {
    match recorded_element(schema) {
        Some(element) => serializer.write_string(element, value),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        recorded_element, MODELLED_ARN_MEMBER, MODELLED_NAME_MEMBER, MODELLED_NAMESPACE,
        REPORTING_SHAPES,
    };
    use aws_smithy_schema::{Schema, ShapeId, ShapeType};

    /// One member schema of `shape`, as the generated code hands one to the serializer: its
    /// shape id is `<namespace>#<Shape>$<member>`.
    fn member(namespace: &'static str, shape: &'static str, member: &'static str) -> Schema {
        // The shape id is assembled from the same three parts the derive assembles it from;
        // `Box::leak` is what gives the fabricated id the `'static` lifetime a schema takes.
        let id: &'static str = Box::leak(format!("{namespace}#{shape}${member}").into_boxed_str());
        Schema::new_member(
            ShapeId::from_static(id, namespace, member),
            ShapeType::String,
            member,
            0,
        )
    }

    /// Each member of a shape that REPORTS a generated template gains the element the live wire
    /// renders beside it; the same member name on any other shape \u2014 an operation's input among
    /// them \u2014 and every other member of a reporting shape gain nothing, so no other element of
    /// any response changes.
    #[test]
    fn only_a_reported_generated_templates_identity_members_gain_an_element() {
        for shape in REPORTING_SHAPES {
            for (name, expected) in [
                (MODELLED_ARN_MEMBER, Some("Arn")),
                (MODELLED_NAME_MEMBER, Some("Name")),
                ("Status", None),
                ("StatusReason", None),
            ] {
                let written = recorded_element(&member(MODELLED_NAMESPACE, shape, name))
                    .and_then(|element| element.member_name())
                    .map(str::to_string);
                assert_eq!(
                    written.as_deref(),
                    expected,
                    "case {shape}${name}: expected the element {expected:?}, got {written:?}"
                );
            }
        }

        for (shape, name) in [
            // The INPUT that addresses a record by name: the same member name, and not a
            // response at all.
            ("DescribeGeneratedTemplateInput", MODELLED_NAME_MEMBER),
            ("DeleteGeneratedTemplateInput", MODELLED_NAME_MEMBER),
            // A reported shape of another resource that happens to carry a member of one of
            // those names.
            ("Stack", "StackName"),
            ("Stack", MODELLED_ARN_MEMBER),
        ] {
            let written = recorded_element(&member(MODELLED_NAMESPACE, shape, name));
            assert!(
                written.is_none(),
                "case {shape}${name}: expected no element, got {:?}",
                written.and_then(|element| element.member_name())
            );
        }

        // ...and a member of another service's model, which this service's envelope never
        // writes, is not matched on its name either.
        let written = recorded_element(&member(
            "com.amazonaws.elsewhere",
            "TemplateSummary",
            MODELLED_ARN_MEMBER,
        ));
        assert!(
            written.is_none(),
            "case \"another model's member\": expected no element, got {:?}",
            written.and_then(|element| element.member_name())
        );
    }
}
